//! 后台任务按规范路径去重。每次启动返回绑定这一代的句柄，等待不再按路径查找。
//! 锁序：任务表 → 单个任务状态 → 挂载表。构建、等待及旧上下文析构均不持表锁。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use codeidx_protocol::{tools::MountReport, ToolError};

use crate::manager::{MountOutcome, PreparedMount, ProjectManager};
use crate::mount::MountProgress;

#[derive(Default)]
pub(crate) struct MountJobs(Mutex<HashMap<PathBuf, Arc<Job>>>);

struct Job {
    root: PathBuf,
    started: Instant,
    progress: MountProgress,
    state: Mutex<State>,
    changed: Condvar,
}

enum State {
    Running,
    Ready(Box<PreparedMount>),
    // 已领取的结果只保留轻量报告，供同代其它等待者复用。
    Done(Result<Box<MountReport>, ToolError>),
}

/// 一次挂载的等待句柄。丢弃句柄不取消任务，只有 unmount 才显式取消。
pub struct MountTicket<'a> {
    manager: &'a ProjectManager,
    job: Arc<Job>,
}

/// 进行中挂载的进度快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountingInfo {
    /// 规范化后的项目根路径。
    pub path: String,
    /// 自任务启动以来的耗时（毫秒）。
    pub elapsed_ms: u64,
    /// 当前阶段：vector-init / scanning / parsing / indexing / provenance / finishing。
    pub phase: &'static str,
    /// walker 收集到的待索引文件总数。
    pub files_total: u64,
    /// 已解析完成的文件数。
    pub files_parsed: u64,
    /// 已写入索引库的文件数。
    pub files_indexed: u64,
    /// 按当前入库速率外推的剩余时间；样本不足时 None。
    pub estimated_remaining_ms: Option<u64>,
}

impl Job {
    fn snapshot(&self) -> MountingInfo {
        let elapsed_ms = self.started.elapsed().as_millis() as u64;
        let files_total = self.progress.files_total();
        let files_indexed = self.progress.files_indexed();
        let estimated_remaining_ms =
            (files_indexed > 0 && files_total > files_indexed).then(|| {
                let per_file = elapsed_ms as f64 / files_indexed as f64;
                (per_file * (files_total - files_indexed) as f64).round() as u64
            });
        MountingInfo {
            path: self.root.to_string_lossy().into_owned(),
            elapsed_ms,
            phase: self.progress.phase(),
            files_total,
            files_parsed: self.progress.files_parsed(),
            files_indexed,
            estimated_remaining_ms,
        }
    }

    fn complete(&self, built: Result<PreparedMount, ToolError>) {
        let mut state = self.state.lock().unwrap();
        if matches!(*state, State::Running) {
            *state = match built {
                Ok(prepared) => State::Ready(Box::new(prepared)),
                Err(err) => State::Done(Err(err)),
            };
            self.changed.notify_all();
        }
        // 如果已取消，built 在释放状态锁后丢弃，构建线程永不接触任务表。
    }
}

impl ProjectManager {
    /// 服务停止接收请求时唤醒挂载等待者，包括不再轮询的任务。
    pub fn cancel_pending_mounts(&self) {
        let roots: Vec<_> = self.jobs.0.lock().unwrap().keys().cloned().collect();
        for root in roots {
            self.jobs.cancel_and_then(&root, || ());
        }
    }
}

impl MountJobs {
    pub(crate) fn start<'a>(
        &self,
        manager: &'a ProjectManager,
        root: PathBuf,
        build: impl FnOnce(PathBuf, &MountProgress) -> Result<PreparedMount, ToolError> + Send + 'static,
    ) -> MountTicket<'a> {
        let mut jobs = self.0.lock().unwrap();
        if let Some(job) = jobs.get(&root) {
            return MountTicket {
                manager,
                job: Arc::clone(job),
            };
        }
        let job = Arc::new(Job {
            root: root.clone(),
            started: Instant::now(),
            progress: MountProgress::default(),
            state: Mutex::new(State::Running),
            changed: Condvar::new(),
        });
        jobs.insert(root.clone(), Arc::clone(&job));
        drop(jobs);
        let worker = Arc::clone(&job);
        let spawned = std::thread::Builder::new()
            .name("codeidx-mount".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    build(root, &worker.progress)
                }))
                .unwrap_or_else(|_| Err(ToolError::new("mount worker panicked; see stderr")));
                worker.complete(result);
            });
        if let Err(err) = spawned {
            job.complete(Err(ToolError::new(format!(
                "cannot start mount worker: {err}"
            ))));
        }
        MountTicket { manager, job }
    }

    pub(crate) fn progress_line(&self, root: &Path) -> Option<String> {
        let info = self.0.lock().unwrap().get(root)?.snapshot();
        Some(format!(
            "{}, {}/{} files indexed, {} ms elapsed",
            info.phase, info.files_indexed, info.files_total, info.elapsed_ms
        ))
    }

    pub(crate) fn in_progress(&self) -> Vec<MountingInfo> {
        let mut out: Vec<_> = self
            .0
            .lock()
            .unwrap()
            .values()
            .map(|job| job.snapshot())
            .collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    /// 摘除当前代与已上线项目必须在同一临界区内；不能卸掉后来的重挂。
    pub(crate) fn cancel_and_then<T>(&self, root: &Path, remove: impl FnOnce() -> T) -> (bool, T) {
        let mut jobs = self.0.lock().unwrap();
        let abandoned = jobs.remove(root).map(|job| {
            job.progress.cancel();
            let mut state = job.state.lock().unwrap();
            let old = std::mem::replace(
                &mut *state,
                State::Done(Err(ToolError::new(
                    "mount was cancelled by unmount_project",
                ))),
            );
            job.changed.notify_all();
            old
        });
        let removed = remove();
        drop(jobs);
        // 未领取的结果可能持有 watcher 和整库，在表锁之外释放。
        (abandoned.is_some(), removed)
    }
}

impl MountTicket<'_> {
    /// 最多等待 budget；成功只发布一次，取消后即使同一路径重挂也不会转投新任务。
    pub fn wait(self, budget: Duration) -> Result<MountOutcome, ToolError> {
        let job = self.job;
        let state = job.state.lock().unwrap();
        let (state, _) = job
            .changed
            .wait_timeout_while(state, budget, |s| matches!(s, State::Running))
            .unwrap();
        if matches!(*state, State::Running) {
            return Ok(MountOutcome::Mounting(job.snapshot()));
        }
        drop(state);
        let mut jobs = self.manager.jobs.0.lock().unwrap();
        let mut state = job.state.lock().unwrap();
        let mut replaced = None;
        if jobs
            .get(&job.root)
            .is_some_and(|current| Arc::ptr_eq(current, &job))
        {
            jobs.remove(&job.root);
            if matches!(*state, State::Ready(_)) {
                let State::Ready(prepared) = std::mem::replace(&mut *state, State::Running) else {
                    unreachable!()
                };
                let (report, old) = self.manager.publish(*prepared);
                replaced = old;
                *state = State::Done(Ok(Box::new(report)));
            }
        }
        let State::Done(result) = &*state else {
            unreachable!("completed or cancelled job")
        };
        let result = result.clone().map(MountOutcome::Mounted);
        drop(state);
        drop(jobs);
        drop(replaced);
        result
    }
}

#[cfg(test)]
#[path = "mount_jobs_tests.rs"]
mod tests;
