//! mount 引擎：walker 遍历 → rayon 并行解析 → 全量入库。
//!
//! 单文件失败（读取 / NUL / 超 512KB / 入库）一律 tracing 警告后跳过，
//! 不中断整库挂载（ARCHITECTURE §5.5）。
//!
//! 产物语义硬化：walker 三类跳过计数与向量降级原因随 BuiltContext 透传
//! 至 MountReport 固定字段；降级原因生成本模块单测覆盖（模型初始化以
//! 闭包注入，无需真实模型）。

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
#[cfg(feature = "vector")]
use std::sync::Arc;

use rayon::prelude::*;

use crate::manager::{vm_rss_kb, FileRecord, ProjectContext};
use crate::walker;
use codeidx_ast::ParsedFile;
use codeidx_protocol::ToolError;
use codeidx_store::Store;
#[cfg(feature = "vector")]
use codeidx_store::{Embedder, FastembedEmbedder};

/// 挂载进度（后台挂载时供 mount_project / list 实时读取）。
///
/// 全部字段为原子量：构建线程写、查询线程读，互不加锁。计数单调不减，
/// 阶段只前进，读者看到的是某一瞬间的近似快照，不保证跨字段一致。
#[derive(Debug, Default)]
pub struct MountProgress {
    cancelled: AtomicBool,
    phase: AtomicU8,
    files_total: AtomicU64,
    files_parsed: AtomicU64,
    files_indexed: AtomicU64,
}

/// 挂载阶段（按执行顺序；数值即序号）。
///
/// `vector-init` 排在最前：启用向量时首次挂载要懒加载 embedding 模型，
/// 这一步可能占掉十几秒且没有文件级进度，必须让调用方看见原因。
const PHASES: [&str; 6] = [
    "vector-init",
    "scanning",
    "parsing",
    "indexing",
    "provenance",
    "finishing",
];

impl MountProgress {
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub(crate) fn check_cancelled(&self) -> Result<(), ToolError> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(ToolError::new("mount was cancelled by unmount_project"));
        }
        Ok(())
    }

    pub(crate) fn set_phase(&self, phase: usize) {
        self.phase
            .store(phase.min(PHASES.len() - 1) as u8, Ordering::Relaxed);
    }

    /// 当前阶段名。
    pub fn phase(&self) -> &'static str {
        PHASES[usize::from(self.phase.load(Ordering::Relaxed)).min(PHASES.len() - 1)]
    }

    /// walker 收集到的待索引源文件数（scanning 结束前为 0）。
    pub fn files_total(&self) -> u64 {
        self.files_total.load(Ordering::Relaxed)
    }

    /// 已完成读取与解析的文件数。
    pub fn files_parsed(&self) -> u64 {
        self.files_parsed.load(Ordering::Relaxed)
    }

    /// 已写入索引库的文件数。
    pub fn files_indexed(&self) -> u64 {
        self.files_indexed.load(Ordering::Relaxed)
    }
}

pub(crate) const PHASE_VECTOR_INIT: usize = 0;
pub(crate) const PHASE_SCANNING: usize = 1;
pub(crate) const PHASE_PARSING: usize = 2;
pub(crate) const PHASE_INDEXING: usize = 3;
pub(crate) const PHASE_PROVENANCE: usize = 4;
pub(crate) const PHASE_FINISHING: usize = 5;

/// build_context 的构建产物。
pub(crate) struct BuiltContext {
    pub context: ProjectContext,
    /// store.stats().symbols（MountReport 的符号数）。
    pub symbols: u64,
    /// 挂载前后 /proc/self/status VmRSS 差值（MB）；读取失败为 0.0。
    pub mem_est_mb: f64,
    /// 真实生效的向量开关（降级后为 false，MountReport.vector 数据源）。
    pub vector: bool,
    /// walker 三类跳过计数（MountReport 固定字段）。
    pub skipped_binary: u64,
    pub skipped_oversize: u64,
    pub skipped_unsupported: u64,
    /// 请求向量但实际降级为纯 FTS5 时 true（MountReport / ProjectInfo）。
    pub vector_degraded: bool,
    /// 降级原因；未降级为空串。
    pub vector_degraded_reason: String,
}

/// CODEIDX_DISABLE_VECTOR 语义下的降级原因（协议契约文案）。
#[cfg(feature = "vector")]
const REASON_ENV_DISABLED: &str = "CODEIDX_DISABLE_VECTOR=1";

/// CODEIDX_DISABLE_VECTOR 的 truthy 判定（ARCHITECTURE §5.8）。
#[cfg(feature = "vector")]
fn is_truthy(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// mount 的真实向量开关与嵌入器注入（F2.1 / F2.5）：
/// - 请求 enable_vector=false → 纯 FTS5，不碰模型，不属降级；
/// - CODEIDX_DISABLE_VECTOR truthy → 降级，原因 "CODEIDX_DISABLE_VECTOR=1"；
/// - 模型初始化失败 → 降级，原因 "model init failed: ..."。
#[cfg(feature = "vector")]
fn resolve_vector(enable_vector: bool) -> (bool, Option<Arc<dyn Embedder>>, String) {
    resolve_vector_with(enable_vector, || {
        FastembedEmbedder::global().map(|e| e as Arc<dyn Embedder>)
    })
}

/// 可测形态：模型初始化以闭包注入（单测覆盖全部降级分支与正常分支，
/// 不依赖真实模型缓存）。
#[cfg(feature = "vector")]
fn resolve_vector_with(
    enable_vector: bool,
    model_init: impl FnOnce() -> Result<Arc<dyn Embedder>, String>,
) -> (bool, Option<Arc<dyn Embedder>>, String) {
    if !enable_vector {
        return (false, None, String::new());
    }
    if let Ok(v) = std::env::var("CODEIDX_DISABLE_VECTOR") {
        if is_truthy(&v) {
            tracing::warn!(
                value = %v,
                "CODEIDX_DISABLE_VECTOR set; vector disabled (F2.5)"
            );
            return (false, None, REASON_ENV_DISABLED.to_string());
        }
    }
    match model_init() {
        Ok(embedder) => (true, Some(embedder), String::new()),
        Err(err) => {
            let reason = format!("model init failed: {err}");
            tracing::warn!(
                reason = %reason,
                "fastembed init failed; mounting with vector disabled (F2.1)"
            );
            (false, None, reason)
        }
    }
}

/// 全量构建一个项目的索引上下文。
///
/// 流程：向量裁决（编译特性 + 开关 + 环境变量 + 模型单例）→ VmRSS 采样 → walker
/// 收集（含三类跳过计数）→ rayon 并行加载（binary 计数在此收敛）→
/// Store 批量写入（单文件失败跳过）→ 统一解边并提交 → 汇总。
pub(crate) fn build_context(
    root: &Path,
    enable_vector: bool,
    progress: &MountProgress,
) -> Result<BuiltContext, ToolError> {
    progress.check_cancelled()?;
    progress.set_phase(PHASE_VECTOR_INIT);
    #[cfg(feature = "vector")]
    let (vector_requested, embedder, mut degraded_reason) = resolve_vector(enable_vector);
    #[cfg(not(feature = "vector"))]
    let (vector_requested, degraded_reason) = (
        false,
        if enable_vector {
            codeidx_store::VECTOR_NOT_COMPILED.into()
        } else {
            String::new()
        },
    );
    let rss_before = vm_rss_kb();
    progress.check_cancelled()?;
    progress.set_phase(PHASE_SCANNING);
    let outcome = walker::collect_with_counts(root);
    let sources = outcome.files;
    progress
        .files_total
        .store(sources.len() as u64, Ordering::Relaxed);
    progress.set_phase(PHASE_PARSING);
    // 并行阶段：纯 CPU / IO 工作（读文件 + blake3 + tree-sitter）；
    // 跳过原因保留到计数收敛（binary / oversize）。
    let loaded = sources
        .par_iter()
        .map(|source| {
            progress.check_cancelled()?;
            let loaded = walker::load_file(source);
            progress.files_parsed.fetch_add(1, Ordering::Relaxed);
            Ok(loaded)
        })
        .collect::<Result<Vec<_>, ToolError>>()?;
    progress.check_cancelled()?;
    progress.set_phase(PHASE_INDEXING);

    let mut store = Store::new(vector_requested)?;
    #[cfg(feature = "vector")]
    if let Some(e) = embedder {
        store.set_embedder(Some(e));
    }
    let vector = store.is_vector_ready();
    #[cfg(feature = "vector")]
    if vector_requested && !vector {
        degraded_reason = "vector index initialization failed".into();
    }
    let vector_degraded = enable_vector && !vector;
    let mut parsed: HashMap<String, ParsedFile> = HashMap::new();
    let mut files: HashMap<String, FileRecord> = HashMap::new();
    let mut skipped_binary = 0u64;
    let mut skipped_oversize = outcome.skipped_oversize;
    let mut skipped_other = 0usize;
    let mut index = store.initial_index()?;
    for lf in loaded {
        progress.check_cancelled()?;
        progress.files_indexed.fetch_add(1, Ordering::Relaxed);
        let lf = match lf {
            Ok(lf) => lf,
            Err(walker::LoadSkip::Binary) => {
                skipped_binary += 1;
                continue;
            }
            Err(walker::LoadSkip::Oversize) => {
                // collect 与读取之间文件增长：并入 oversize 计数。
                skipped_oversize += 1;
                continue;
            }
            Err(walker::LoadSkip::Read) => {
                skipped_other += 1;
                continue;
            }
        };
        if let Err(err) = index.insert_file(&lf.parsed, &lf.calls) {
            skipped_other += 1;
            tracing::warn!(
                rel = %lf.parsed.rel_path,
                error = %err.message,
                "insert_file failed; skipping file"
            );
            continue;
        }
        files.insert(lf.parsed.rel_path.clone(), lf.record);
        parsed.insert(lf.parsed.rel_path.clone(), lf.parsed);
    }
    index.finish()?;
    let symbols = store.stats().symbols;
    let mem_est_mb = match (rss_before, vm_rss_kb()) {
        (Some(before), Some(after)) => (after as f64 - before as f64) / 1024.0,
        _ => 0.0,
    };
    Ok(BuiltContext {
        context: ProjectContext {
            root: root.to_path_buf(),
            store,
            parsed,
            files,
            callflow_skipped: skipped_other + (skipped_binary + skipped_oversize) as usize,
            vector_degraded,
            vector_degraded_reason: degraded_reason.clone(),
            // 占位：manager 在 git 线程汇合后用真实溯源覆盖。
            provenance: crate::provenance::with_git(
                crate::provenance::git_unavailable("provenance not computed yet"),
                &HashMap::new(),
            ),
        },
        symbols,
        mem_est_mb,
        vector,
        skipped_binary,
        skipped_oversize,
        skipped_unsupported: outcome.skipped_unsupported,
        vector_degraded,
        vector_degraded_reason: degraded_reason,
    })
}

/// 串行化读取或修改进程级向量环境变量的测试。
#[cfg(all(test, feature = "vector"))]
pub(crate) static VECTOR_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(all(test, feature = "vector"))]
mod tests {
    use super::*;
    use codeidx_store::EMBED_DIM;

    /// 测试用嵌入器：embed_batch 返回固定零向量。
    struct MockEmbedder;

    impl Embedder for MockEmbedder {
        fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            Ok(texts.iter().map(|_| vec![0f32; EMBED_DIM]).collect())
        }
        fn dim(&self) -> usize {
            EMBED_DIM
        }
    }

    /// 场景一：enable_vector=false → 不降级、不碰模型。
    #[test]
    fn resolve_vector_not_requested_no_degrade() {
        let (on, embedder, reason) =
            resolve_vector_with(false, || Err("must not be called".into()));
        assert!(!on);
        assert!(embedder.is_none());
        assert_eq!(reason, "", "未请求向量不属降级");
    }

    /// 场景二：CODEIDX_DISABLE_VECTOR=1 → 降级且原因固定文案。
    #[test]
    fn resolve_vector_env_disabled_degrades() {
        let _guard = VECTOR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("CODEIDX_DISABLE_VECTOR", "1");
        let (on, embedder, reason) = resolve_vector_with(true, || Err("must not be called".into()));
        std::env::remove_var("CODEIDX_DISABLE_VECTOR");
        assert!(!on);
        assert!(embedder.is_none());
        assert_eq!(reason, "CODEIDX_DISABLE_VECTOR=1");
    }

    /// 场景三：模型初始化失败 → 降级且原因携带失败详情。
    #[test]
    fn resolve_vector_model_init_failure_degrades() {
        let _guard = VECTOR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // 隔离其它用例残留的环境变量。
        std::env::remove_var("CODEIDX_DISABLE_VECTOR");
        let (on, embedder, reason) =
            resolve_vector_with(true, || Err("onnx session build failed".into()));
        assert!(!on);
        assert!(embedder.is_none());
        assert_eq!(reason, "model init failed: onnx session build failed");
    }

    /// 场景四：模型就绪 → 启用向量、无降级。
    #[test]
    fn resolve_vector_model_ready_enables() {
        let _guard = VECTOR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("CODEIDX_DISABLE_VECTOR");
        let (on, embedder, reason) =
            resolve_vector_with(true, || Ok(Arc::new(MockEmbedder) as Arc<dyn Embedder>));
        assert!(on);
        assert!(embedder.is_some());
        assert_eq!(reason, "");
    }
}
