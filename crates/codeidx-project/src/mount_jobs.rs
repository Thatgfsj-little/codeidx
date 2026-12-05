//! 后台挂载任务表：把一次 mount 拆成"启动 → 有界等待 → 进行中状态"。
//!
//! 动机（真实使用者反馈）：大仓库挂载耗时数分钟，Flash 级模型只会等到
//! MCP 工具调用超时报错，然后发现"任务其实做完了"。这里让 mount_project
//! 在后台线程里跑，前端最多等一个预算：预算内完成就返回完整报告（与同步
//! 行为一致，不破坏现有客户端），超预算就返回进行中状态和实时进度，模型
//! 再次调用同一路径即可继续等待，绝不重复启动任务。
//!
//! 并发纪律：任务表用 DashMap，分片锁只在查表瞬间持有，等待结果时不持锁。
//! 构建线程只写进度原子量与结果通道，不碰 ProjectManager 的挂载表；上线
//! 动作回到调用线程完成，因此后台线程永不持有 projects 写锁。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codeidx_protocol::ToolError;
use dashmap::DashMap;

use crate::manager::PreparedMount;
use crate::mount::MountProgress;

/// 单个后台挂载任务。
struct MountJob {
    started: Instant,
    progress: Arc<MountProgress>,
    /// 构建结果只送达一次；Mutex 保证同一任务的多个等待者串行取值。
    result_rx: Mutex<Receiver<Result<PreparedMount, ToolError>>>,
    /// unmount 在挂载进行中到达：置位后结果作废、不上线。
    cancelled: AtomicBool,
}

/// 后台挂载任务表（ProjectManager 持有）。
#[derive(Default)]
pub(crate) struct MountJobs {
    jobs: DashMap<PathBuf, Arc<MountJob>>,
}

/// 一次 mount_project 的轮询结果。
pub(crate) enum MountPoll {
    /// 构建完成：交给调用方登记进挂载表并回报完整 MountReport。
    Ready(Box<PreparedMount>),
    /// 构建失败或被 unmount 作废：错误上抛。
    Failed(ToolError),
    /// 仍在进行中：返回当前进度快照。
    Pending(MountingInfo),
}

/// 进行中挂载的进度快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountingInfo {
    /// 规范化后的项目根路径。
    pub path: String,
    /// 自任务启动以来的耗时（毫秒）。
    pub elapsed_ms: u64,
    /// 当前阶段：scanning / parsing / indexing / provenance / finishing。
    pub phase: &'static str,
    /// walker 收集到的待索引文件总数（scanning 完成后才非 0）。
    pub files_total: u64,
    /// 已解析完成的文件数。
    pub files_parsed: u64,
    /// 已写入索引库的文件数。
    pub files_indexed: u64,
    /// 按当前入库速率外推的剩余时间；样本不足时 None。
    pub estimated_remaining_ms: Option<u64>,
}

impl MountJobs {
    /// 启动或接续该路径的挂载任务，最多等待 `budget`。
    ///
    /// 该路径无任务则新建；已有任务则直接等待同一个任务，不重复构建，
    /// 因此模型在超时后重试是安全且幂等的。
    pub(crate) fn start_or_wait<F>(&self, root: &Path, budget: Duration, spawn: F) -> MountPoll
    where
        F: FnOnce(Arc<MountProgress>) -> Receiver<Result<PreparedMount, ToolError>>,
    {
        let job = {
            let entry = self.jobs.entry(root.to_path_buf()).or_insert_with(|| {
                let progress = Arc::new(MountProgress::default());
                let result_rx = Mutex::new(spawn(Arc::clone(&progress)));
                Arc::new(MountJob {
                    started: Instant::now(),
                    progress,
                    result_rx,
                    cancelled: AtomicBool::new(false),
                })
            });
            Arc::clone(entry.value())
        };

        // 等待期间不持有任何表锁：其他工具（list / unmount）可照常访问。
        let outcome = {
            let rx = job.result_rx.lock().expect("mount result receiver lock");
            rx.recv_timeout(budget)
        };
        match outcome {
            Ok(result) => {
                self.jobs.remove(root);
                if job.cancelled.load(Ordering::SeqCst) {
                    return MountPoll::Failed(ToolError::new(
                        "mount was cancelled by unmount_project while it was still running",
                    ));
                }
                match result {
                    Ok(report) => MountPoll::Ready(Box::new(report)),
                    Err(err) => MountPoll::Failed(err),
                }
            }
            Err(RecvTimeoutError::Timeout) => MountPoll::Pending(snapshot(root, &job)),
            // 构建线程 panic：通道断开且无值。
            Err(RecvTimeoutError::Disconnected) => {
                self.jobs.remove(root);
                MountPoll::Failed(ToolError::new(
                    "mount worker exited without a result; see stderr for the panic",
                ))
            }
        }
    }

    /// 进行中挂载的单行进度描述（查询工具的"仍在挂载"提示复用）。
    pub(crate) fn progress_line(&self, root: &Path) -> Option<String> {
        let job = self.jobs.get(root)?;
        let info = snapshot(root, job.value());
        Some(format!(
            "{}, {}/{} files indexed, {} ms elapsed",
            info.phase, info.files_indexed, info.files_total, info.elapsed_ms
        ))
    }

    /// 全部进行中任务的进度快照（list_mounted_projects 使用），按路径排序。
    pub(crate) fn in_progress(&self) -> Vec<MountingInfo> {
        let mut out: Vec<MountingInfo> = self
            .jobs
            .iter()
            .map(|entry| snapshot(entry.key(), entry.value()))
            .collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    /// 标记进行中的挂载作废（unmount 调用）；返回是否确有任务被取消。
    ///
    /// 不中断已在跑的构建（rayon 任务不可抢占），但结果不会上线，
    /// 等待者收到明确的"已被 unmount 取消"错误。
    pub(crate) fn cancel(&self, root: &Path) -> bool {
        match self.jobs.get(root) {
            Some(job) => {
                job.cancelled.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }
}

/// 读取任务进度，外推 ETA。
fn snapshot(root: &Path, job: &Arc<MountJob>) -> MountingInfo {
    let progress = &job.progress;
    let elapsed_ms = job.started.elapsed().as_millis() as u64;
    let files_total = progress.files_total();
    let files_indexed = progress.files_indexed();
    // 入库阶段才有稳定速率；扫描/解析阶段样本不足，不给误导性 ETA。
    let estimated_remaining_ms = if files_indexed > 0 && files_total > files_indexed {
        let per_file = elapsed_ms as f64 / files_indexed as f64;
        Some((per_file * (files_total - files_indexed) as f64).round() as u64)
    } else {
        None
    };
    MountingInfo {
        path: root.to_string_lossy().into_owned(),
        elapsed_ms,
        phase: progress.phase(),
        files_total,
        files_parsed: progress.files_parsed(),
        files_indexed,
        estimated_remaining_ms,
    }
}
