//! ProjectManager：多项目挂载表（DashMap）与生命周期入口。
//!
//! 键为 canonicalize 后的项目根；重复 mount 同一路径 = 卸载旧上下文后
//! 重建（幂等，且新上下文构建成功后才替换，失败不破坏既有索引）。
//!
//! 产物语义硬化：ProjectContext 持久化挂载时的向量降级态
//! （vector_degraded / vector_degraded_reason），list 的 ProjectInfo
//! 与 MountReport 同步可见。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use codeidx_ast::ParsedFile;
use codeidx_protocol::tools::{
    CompareTreesReport, MountProgressInfo, MountReport, MountStatus, ProjectInfo, SyncReport,
    TreeProvenance, UnmountReport,
};
use codeidx_protocol::ToolError;
use codeidx_store::Store;
use dashmap::DashMap;

use crate::mount_jobs::{MountJobs, MountPoll, MountingInfo};
use crate::{compare, mount, provenance, sync, walker, watcher};

/// mount_async 的两种成功结果：完成（已上线）或进行中（后台继续）。
pub enum MountOutcome {
    /// 预算内完成：项目已登记，报告与同步挂载逐字段一致。
    Mounted(Box<MountReport>),
    /// 超出预算：后台构建继续，返回当前进度快照。
    Mounting(MountingInfo),
}

/// 构建完成、尚未登记进挂载表的挂载产物。
pub(crate) struct PreparedMount {
    root: PathBuf,
    context: Arc<RwLock<ProjectContext>>,
    watcher: Option<watcher::ProjectWatcher>,
    report: MountReport,
}

/// 单项目索引上下文：内存库 + 解析缓存 + 文件记录表 + 向量降级态。
pub struct ProjectContext {
    /// 项目根（canonicalize 后的绝对路径）。
    pub root: PathBuf,
    /// 内存索引库（SQLite :memory:，drop 即释放）。
    pub store: Store,
    /// rel_path -> 最新 ParsedFile（repo_map 需要 symbols+refs 全集）。
    pub parsed: HashMap<String, ParsedFile>,
    /// rel_path -> 文件记录（mtime 秒级 + size + blake3 十六进制）。
    pub files: HashMap<String, FileRecord>,
    pub(crate) callflow_skipped: usize,
    /// 挂载时请求向量但实际降级为纯 FTS5（list / search 降级原因来源）。
    pub vector_degraded: bool,
    /// 降级原因（mount.rs resolve_vector 产出）；未降级为空串。
    pub vector_degraded_reason: String,
    /// 溯源缓存（git 身份 + 已索引内容指纹）；mount 时填充，
    /// 每次增量同步（手动 / 自动）后重算，保证指纹不过期。
    pub provenance: TreeProvenance,
}

impl ProjectContext {
    /// 向量检索降级到关键词时的原因。
    pub fn vector_search_degraded_reason(&self) -> &str {
        #[cfg(not(feature = "vector"))]
        {
            codeidx_store::VECTOR_NOT_COMPILED
        }
        #[cfg(feature = "vector")]
        if self.vector_degraded {
            &self.vector_degraded_reason
        } else {
            "vector not enabled for this mount"
        }
    }
}

/// 单文件索引记录（增量 sync 的 mtime+size 快筛依据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    /// mtime（UNIX epoch 秒）。
    pub mtime: u64,
    /// 字节长度。
    pub size: u64,
    /// 内容 blake3 哈希（十六进制）。
    pub hash: String,
}

/// 多项目管理器：并发安全挂载表，全部方法 `&self`。
pub struct ProjectManager {
    projects: DashMap<PathBuf, MountedProject>,
    /// 后台挂载任务表（mount_project 的进行中状态，见 mount_jobs.rs）。
    pub(crate) jobs: MountJobs,
}

struct MountedProject {
    // 先停止监听，再释放上下文。工作线程只持有上下文的弱引用。
    _watcher: Option<watcher::ProjectWatcher>,
    context: Arc<RwLock<ProjectContext>>,
}

impl Default for ProjectManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ProjectManager {
    /// 新建空挂载表（全局单例由 codeidx-mcp 的 main.rs 持有）。
    pub fn new() -> ProjectManager {
        ProjectManager {
            projects: DashMap::new(),
            jobs: MountJobs::default(),
        }
    }

    /// 未挂载错误文案（F1.11 契约：`project not mounted: <path>`）。
    fn not_mounted(path: &Path) -> ToolError {
        ToolError::new(format!("project not mounted: {}", path.display()))
    }

    /// 查询时项目尚未上线：后台挂载进行中则给出可执行的提示。
    fn unavailable(&self, root: &Path, path: &Path) -> ToolError {
        match self.jobs.progress_line(root) {
            Some(line) => ToolError::new(format!(
                "project is still mounting: {} ({line}); call mount_project again with the same path to wait for it",
                path.display()
            )),
            None => Self::not_mounted(path),
        }
    }

    /// 规范化路径键；路径不存在 → `path not found: <path>`。
    pub(crate) fn canonical_root(path: &Path) -> Result<PathBuf, ToolError> {
        std::fs::canonicalize(path)
            .map_err(|_| ToolError::new(format!("path not found: {}", path.display())))
    }

    /// 挂载：walker 遍历 → rayon 并行解析 → 全量入库。
    /// 重复 mount 同一路径 = 卸载旧上下文后重建（幂等）。
    pub fn mount(&self, path: &Path, enable_vector: bool) -> Result<MountReport, ToolError> {
        self.mount_with_auto_sync(path, enable_vector, true)
    }

    /// 挂载项目，并允许显式关闭自动同步。启动监听失败时保留原挂载。
    pub fn mount_with_auto_sync(
        &self,
        path: &Path,
        enable_vector: bool,
        auto_sync: bool,
    ) -> Result<MountReport, ToolError> {
        let root = Self::canonical_root(path)?;
        self.mount_root(
            &root,
            enable_vector,
            auto_sync,
            &mount::MountProgress::default(),
        )
    }

    /// 已规范化根路径的挂载主体（同步与后台挂载共用）。
    pub(crate) fn mount_root(
        &self,
        root: &Path,
        enable_vector: bool,
        auto_sync: bool,
        progress: &mount::MountProgress,
    ) -> Result<MountReport, ToolError> {
        let prepared =
            Self::build_prepared_inner(root.to_path_buf(), enable_vector, auto_sync, progress)?;
        Ok(self.publish(prepared))
    }

    /// 把构建好的上下文登记进挂载表（只在调用线程执行，后台线程不碰此表）。
    fn publish(&self, prepared: PreparedMount) -> MountReport {
        // 插入直接替换旧挂载。旧监听只关联旧上下文，退出后才返回。
        drop(self.projects.insert(
            prepared.root,
            MountedProject {
                _watcher: prepared.watcher,
                context: prepared.context,
            },
        ));
        prepared.report
    }

    /// mount_project 的后台挂载入口：最多等待 `budget`。
    ///
    /// 预算内完成 → 返回完整报告（与同步挂载逐字段一致）；
    /// 超出预算 → `Err` 之外的第三种结果：进行中快照，构建在后台继续。
    /// 对同一路径重复调用只会接续同一个任务，不会重复构建。
    pub fn mount_async(
        &self,
        path: &Path,
        enable_vector: bool,
        auto_sync: bool,
        budget: Duration,
    ) -> Result<MountOutcome, ToolError> {
        let root = Self::canonical_root(path)?;
        let spawn_root = root.clone();
        let poll = self.jobs.start_or_wait(&root, budget, move |progress| {
            let (tx, rx) = mpsc::sync_channel(1);
            // 独立线程：rayon 并行解析在其内部展开，不占用调用线程。
            std::thread::Builder::new()
                .name("codeidx-mount".into())
                .spawn(move || {
                    let built = ProjectManager::build_prepared_inner(
                        spawn_root,
                        enable_vector,
                        auto_sync,
                        progress.as_ref(),
                    );
                    // 接收端已消失（等待者放弃）时发送失败可忽略。
                    let _ = tx.send(built);
                })
                .expect("spawn mount worker thread");
            rx
        });
        match poll {
            MountPoll::Ready(prepared) => {
                Ok(MountOutcome::Mounted(Box::new(self.publish(*prepared))))
            }
            MountPoll::Failed(err) => Err(err),
            MountPoll::Pending(info) => Ok(MountOutcome::Mounting(info)),
        }
    }

    /// 全部进行中的后台挂载（list_mounted_projects 使用）。
    pub fn mounting(&self) -> Vec<MountingInfo> {
        self.jobs.in_progress()
    }

    /// 构建一棵树的索引上下文与 MountReport，但不登记进挂载表。
    ///
    /// 关联函数而非方法：后台挂载线程只做构建，拿不到 `&self`，
    /// 因此不可能在后台线程里触碰挂载表或持有 projects 写锁。
    fn build_prepared_inner(
        root: PathBuf,
        enable_vector: bool,
        auto_sync: bool,
        progress: &mount::MountProgress,
    ) -> Result<PreparedMount, ToolError> {
        let started = Instant::now();
        let subscription = auto_sync
            .then(|| watcher::Subscription::register(&root))
            .transpose()?;
        // git 子进程（毫秒级）与全量构建并行，不阻塞 rayon 解析。
        let (built, git) = std::thread::scope(|scope| {
            let git = scope.spawn(|| provenance::git_provenance(&root));
            let built = mount::build_context(&root, enable_vector, progress);
            progress.set_phase(mount::PHASE_PROVENANCE);
            let git = git
                .join()
                .unwrap_or_else(|_| provenance::git_unavailable("git provenance thread panicked"));
            (built, git)
        });
        let mut built = built?;
        built.context.provenance = provenance::with_git(git, &built.context.files);
        progress.set_phase(mount::PHASE_FINISHING);
        let provenance = built.context.provenance.clone();
        let files = built.context.files.len() as u64;
        let symbols = built.symbols;
        let context = Arc::new(RwLock::new(built.context));
        let watcher = subscription
            .map(|s| s.start(Arc::downgrade(&context)))
            .transpose()?;
        Ok(PreparedMount {
            root: root.clone(),
            context,
            watcher,
            report: MountReport {
                status: MountStatus::Mounted,
                mounted: true,
                progress: MountProgressInfo::default(),
                path: root.to_string_lossy().into_owned(),
                files,
                symbols,
                elapsed_ms: started.elapsed().as_millis() as u64,
                mem_est_mb: built.mem_est_mb,
                vector: built.vector,
                skipped_binary: built.skipped_binary,
                skipped_oversize: built.skipped_oversize,
                skipped_unsupported: built.skipped_unsupported,
                vector_degraded: built.vector_degraded,
                vector_degraded_reason: built.vector_degraded_reason,
                provenance,
            },
        })
    }

    /// 卸载：移除上下文（store 随之 drop，内存即释放）。
    /// killed_lsps 由 handlers 层 LSP 桥填充（Phase 3，F3.4）。
    pub fn unmount(&self, path: &Path) -> Result<UnmountReport, ToolError> {
        let root = Self::canonical_root(path).map_err(|_| Self::not_mounted(path))?;
        // 进行中的后台挂载：标记作废，完成后不再上线（见 mount_jobs.rs）。
        let cancelled = self.jobs.cancel(&root);
        let Some(removed) = self.projects.remove(&root) else {
            if cancelled {
                return Ok(UnmountReport {
                    unmounted: true,
                    killed_lsps: 0,
                });
            }
            return Err(Self::not_mounted(path));
        };
        // 先销毁上下文（停监听、释放内存库），再请分配器归还空闲页。
        drop(removed);
        release_free_heap();
        Ok(UnmountReport {
            unmounted: true,
            killed_lsps: 0,
        })
    }

    /// 汇总当前已挂载项目（按路径排序，输出确定）。
    pub fn list(&self) -> Vec<ProjectInfo> {
        let mut infos: Vec<ProjectInfo> = self
            .projects
            .iter()
            .map(|entry| {
                let ctx = entry.value().context.read().unwrap();
                let git = &ctx.provenance.git;
                ProjectInfo {
                    path: ctx.root.to_string_lossy().into_owned(),
                    files: ctx.files.len() as u64,
                    symbols: ctx.store.stats().symbols,
                    lsps: Vec::new(), // handlers 层按 LSP 桥活动态填充。
                    vector: ctx.store.is_vector_ready(),
                    vector_degraded: ctx.vector_degraded,
                    vector_degraded_reason: ctx.vector_degraded_reason.clone(),
                    git_detected: git.detected,
                    head: git.head.clone(),
                    branch: git.branch.clone(),
                    dirty_tracked: git.dirty_tracked,
                    untracked: git.untracked,
                    linked_worktree: git.linked_worktree,
                    dirty: git.detected
                        && git.dirty_counts_known
                        && git.dirty_tracked + git.untracked > 0,
                    dirty_counts_known: git.dirty_counts_known,
                    git_reason: git.reason.clone(),
                    content_fingerprint: ctx.provenance.content_fingerprint.clone(),
                    fingerprint_scope: ctx.provenance.fingerprint_scope.clone(),
                }
            })
            .collect();
        infos.sort_by(|a, b| a.path.cmp(&b.path));
        infos
    }

    /// 增量同步：mtime+size 快筛 → 变更候选 blake3 复核 → 单文件事务重建。
    /// 未挂载报错同 with_project。
    pub fn sync(&self, path: &Path) -> Result<SyncReport, ToolError> {
        let started = Instant::now();
        let root = Self::canonical_root(path).map_err(|_| Self::not_mounted(path))?;
        let project = self
            .projects
            .get(&root)
            .ok_or_else(|| Self::not_mounted(path))?;
        // 扫描和入库使用同一项目锁，避免手动和后台同步反序应用扫描快照。
        let mut ctx = project.context.write().unwrap();
        let present = walker::collect_with_counts(&root);
        ctx.callflow_skipped = present.skipped_oversize as usize;
        Ok(sync::reconcile(&mut ctx, present.files, started))
    }

    /// compare_trees：两棵已挂载树的已索引文件对比（逻辑见 compare.rs）。
    /// 任一未挂载 → `project not mounted: <path>`；max_items 缺省 20、clamp 1..=200。
    pub fn compare(
        &self,
        path_a: &Path,
        path_b: &Path,
        max_items: Option<u32>,
    ) -> Result<CompareTreesReport, ToolError> {
        let max_items = compare::clamp_max_items(max_items);
        // 逐个取快照后立刻释放读锁：同一棵树对比自身时也不重复持锁，
        // 也不存在两棵树交叉加锁的死锁。代价是两份快照不在同一时刻，
        // 因此取完 B 后复核 A：A 在此期间被自动同步改过则如实标注。
        let ctx_a = self.callflow_context(path_a)?;
        let a = compare::Snapshot::of(&ctx_a.read().unwrap());
        let b = compare::Snapshot::of(&self.callflow_context(path_b)?.read().unwrap());
        let consistency = {
            let now = ctx_a.read().unwrap();
            let fingerprint_moved = now.provenance.content_fingerprint != a.fingerprint;
            let git_moved = now.provenance.git != a.git;
            if fingerprint_moved || git_moved {
                compare::Consistency {
                    consistent: false,
                    note: "tree A changed (auto-sync) while snapshotting tree B; \
                           result mixes two points in time, retry compare_trees"
                        .into(),
                }
            } else {
                compare::Consistency {
                    consistent: true,
                    note: String::new(),
                }
            }
        };
        Ok(compare::compare(&a, &b, max_items, consistency))
    }

    pub(crate) fn callflow_context(
        &self,
        path: &Path,
    ) -> Result<Arc<RwLock<ProjectContext>>, ToolError> {
        let root = Self::canonical_root(path).map_err(|_| Self::not_mounted(path))?;
        self.projects
            .get(&root)
            .map(|p| Arc::clone(&p.context))
            .ok_or_else(|| self.unavailable(&root, path))
    }

    /// 查询入口：未挂载返回 `project not mounted: <path>`（对齐 F1.11）。
    /// 闭包只读上下文，不得访问 ProjectManager 自身（DashMap 读锁纪律）。
    pub fn with_project<T>(
        &self,
        path: &Path,
        f: impl FnOnce(&ProjectContext) -> Result<T, ToolError>,
    ) -> Result<T, ToolError> {
        let root = Self::canonical_root(path).map_err(|_| Self::not_mounted(path))?;
        let ctx = self
            .projects
            .get(&root)
            .ok_or_else(|| self.unavailable(&root, path))?;
        let ctx = ctx.context.read().unwrap();
        f(&ctx)
    }
}

/// 读取 /proc/self/status 的 VmRSS（KB）；不可用（非 Linux 等）返回 None。
/// 卸载后把空闲堆页还给操作系统（仅 Linux glibc）。
///
/// 索引的内存在 unmount 时已全部释放，但 glibc 的 malloc 会把空闲块留在
/// 进程堆里供后续复用，RSS 因此不会立刻回落。`malloc_trim(0)` 只归还
/// 空闲页、不触碰仍在使用的内存，属于纯优化；其他平台的分配器行为不同，
/// 这里不做处理，RSS 是否回落取决于各自的分配器。
fn release_free_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim 是 glibc 的线程安全函数，仅整理分配器的空闲
    // 列表；参数 0 表示不在堆顶保留额外空间。不读写任何 Rust 管理的内存。
    unsafe {
        malloc_trim(0);
    }
}

// glibc `malloc_trim`（声明方式与 main.rs 的 `mallopt` 一致：只为单个
// 函数引入 libc crate 不划算）。
#[cfg(all(target_os = "linux", target_env = "gnu"))]
extern "C" {
    fn malloc_trim(pad: usize) -> i32;
}

pub(crate) fn vm_rss_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb = rest.trim().trim_end_matches("kB").trim();
            return kb.parse::<u64>().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmount_releases_watcher_and_context() {
        let manager = ProjectManager::new();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        manager.mount(root, false).unwrap();
        let context = {
            let root = root.canonicalize().unwrap();
            let project = manager.projects.get(&root).unwrap();
            assert!(project._watcher.is_some(), "default mount has a watcher");
            Arc::downgrade(&project.context)
        };
        manager.unmount(root).unwrap();
        assert!(
            context.upgrade().is_none(),
            "watcher released the old index"
        );
        assert!(manager.list().is_empty());
    }

    /// 卸载后 RSS 必须明显下降：证明 `release_free_heap` 真的把空闲页
    /// 还给了系统，而不是只销毁了 Rust 侧对象。
    ///
    /// 仅在 Linux glibc 上断言；其他平台分配器行为不同，只验证不 panic。
    #[test]
    fn unmount_returns_free_pages_to_the_os() {
        let manager = ProjectManager::new();
        // 用整个 workspace 作为输入，确保索引规模足以让 RSS 变化可测。
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");
        let before = vm_rss_kb();
        manager.mount(root, false).expect("mount");
        let mounted = vm_rss_kb();
        manager.unmount(root).expect("unmount");
        let after = vm_rss_kb();
        let (Some(before), Some(mounted), Some(after)) = (before, mounted, after) else {
            eprintln!("skip: /proc/self/status unavailable");
            return;
        };
        let growth = mounted.saturating_sub(before);
        if growth < 8 * 1024 {
            eprintln!("skip: 挂载增量仅 {growth} kB，不足以测量回落");
            return;
        }
        let reclaimed = mounted.saturating_sub(after);
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        assert!(
            reclaimed * 4 >= growth,
            "卸载应归还至少四分之一的挂载增量：增量 {growth} kB，回落 {reclaimed} kB"
        );
    }
}
