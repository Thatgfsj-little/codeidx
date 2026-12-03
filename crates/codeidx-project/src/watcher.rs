//! 每个挂载持有独立监听器。事件只决定哪些文件必须复核哈希，
//! 文件是否可索引及新增、删除判断仍以 walker 扫描结果为准。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use codeidx_protocol::ToolError;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::{manager::ProjectContext, sync, walker};

const BATCH_DELAY: Duration = Duration::from_millis(150);
const MAX_PENDING_PATHS: usize = 4096;

#[derive(Default)]
pub(crate) struct Changes {
    all: bool,
    paths: HashSet<PathBuf>,
    /// 本批是否包含 git 元数据目录（gitdir / commondir / refs）的事件。
    git: bool,
}

impl Changes {
    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.all || path.ancestors().any(|p| self.paths.contains(p))
    }

    fn record(&mut self, event: Event) {
        if self.all {
            return;
        }
        if event.need_rescan() || event.paths.is_empty() {
            self.rescan();
            return;
        }
        self.paths.extend(event.paths);
        if self.paths.len() > MAX_PENDING_PATHS {
            self.rescan();
        }
    }

    fn rescan(&mut self) {
        self.all = true;
        self.paths.clear();
    }

    /// 本批是否只有 git 元数据事件、没有任何源码事件。
    fn git_only(&self) -> bool {
        self.git && !self.all && self.paths.is_empty()
    }
}

/// 事件路径是否落在 git 元数据目录内。
fn in_git_dirs(event: &Event, git_dirs: &[PathBuf]) -> bool {
    !event.paths.is_empty()
        && event
            .paths
            .iter()
            .all(|p| git_dirs.iter().any(|d| p.starts_with(d)))
}

/// 先注册监听，挂载扫描期间收到的事件会在上下文就绪后处理。
pub(crate) struct Subscription {
    backend: RecommendedWatcher,
    wake: SyncSender<()>,
    events: mpsc::Receiver<()>,
    pending: Arc<Mutex<Changes>>,
}

impl Subscription {
    pub(crate) fn register(root: &Path) -> Result<Self, ToolError> {
        let (wake, events) = mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(Changes::default()));
        let callback_pending = Arc::clone(&pending);
        let callback_wake = wake.clone();
        let watcher_error = |err| ToolError::new(format!("cannot watch {}: {err}", root.display()));
        // HEAD / refs 变化（提交、切分支、linked worktree）不一定落在工作树里。
        let git_dirs = crate::provenance::git_watch_dirs(root);
        let callback_git_dirs = git_dirs.clone();
        let mut backend = notify::recommended_watcher(move |result: notify::Result<Event>| {
            let mut changes = callback_pending.lock().unwrap();
            match result {
                Ok(event) if !event.need_rescan() && matches!(event.kind, EventKind::Access(_)) => {
                    return; // 读取源码产生的 access 事件不能触发下一轮扫描。
                }
                Ok(event) if !event.need_rescan() && in_git_dirs(&event, &callback_git_dirs) => {
                    // git 元数据事件只要求刷新溯源，不触发源码复核。
                    changes.git = true;
                }
                Ok(event) => changes.record(event),
                Err(error) => {
                    tracing::warn!(%error, "filesystem watcher error; rescanning project");
                    changes.rescan();
                }
            }
            let _ = callback_wake.try_send(());
        })
        .map_err(watcher_error)?;
        backend
            .watch(root, RecursiveMode::Recursive)
            .map_err(watcher_error)?;
        for dir in &git_dirs {
            // 位于工作树内的 .git 已被上面的递归监听覆盖，重复注册无害但多余。
            if dir.starts_with(root) {
                continue;
            }
            let mode = if dir.ends_with("refs") {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive // gitdir/commondir 只关心 HEAD 等顶层文件。
            };
            if let Err(error) = backend.watch(dir, mode) {
                // 监听失败不阻断挂载：退化为仅在源码变化或手动 sync 时刷新 git。
                tracing::warn!(dir = %dir.display(), %error, "cannot watch git metadata dir");
            }
        }
        Ok(Self {
            backend,
            wake,
            events,
            pending,
        })
    }

    pub(crate) fn start(
        self,
        context: Weak<RwLock<ProjectContext>>,
    ) -> Result<ProjectWatcher, ToolError> {
        let Self {
            backend,
            wake,
            events,
            pending,
        } = self;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let thread = thread::Builder::new().name("codeidx-watch".into()).spawn(move || {
            while events.recv().is_ok() && !worker_stop.load(Ordering::Acquire) {
                // 固定窗口合并事件，持续写入时也能按批推进。
                let deadline = Instant::now() + BATCH_DELAY;
                while !worker_stop.load(Ordering::Acquire) && Instant::now() < deadline {
                    if events.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_err() {
                        break;
                    }
                }
                if worker_stop.load(Ordering::Acquire) {
                    break;
                }
                let changes = std::mem::take(&mut *pending.lock().unwrap());
                let Some(ctx) = context.upgrade() else { break };
                let mut ctx = ctx.write().unwrap();
                if worker_stop.load(Ordering::Acquire) || !ctx.root.is_dir() {
                    continue;
                }
                if changes.git_only() {
                    // 只刷新 git 身份；文件表未变，指纹无需重算。
                    ctx.provenance.git = crate::provenance::git_provenance(&ctx.root);
                    continue;
                }
                let started = Instant::now();
                let present = walker::collect_with_counts(&ctx.root);
                ctx.callflow_skipped = present.skipped_oversize as usize;
                // 自动同步由事件点名复核，不额外调用 git status 求脏文件清单：
                // 每轮都跑会把大仓库的同步延迟拉高数百毫秒（见 README 性能说明）。
                let no_force = std::collections::HashSet::new();
                let report = sync::reconcile_changes(
                    &mut ctx,
                    present.files,
                    started,
                    |path| changes.contains(path),
                    &no_force,
                );
                if report.failed > 0 {
                    tracing::warn!(root = %ctx.root.display(), failed = report.failed, "automatic sync incomplete");
                }
            }
        }).map_err(|err| ToolError::new(format!("cannot start automatic sync: {err}")))?;
        Ok(ProjectWatcher {
            backend: Some(backend),
            wake,
            stop,
            thread: Some(thread),
        })
    }
}

pub(crate) struct ProjectWatcher {
    backend: Option<RecommendedWatcher>,
    wake: SyncSender<()>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for ProjectWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
        drop(self.backend.take());
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                tracing::warn!("automatic sync thread panicked");
            }
        }
    }
}
