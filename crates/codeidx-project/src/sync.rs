//! sync 引擎：三分类（added / removed / modified）增量重建。
//!
//! 手动同步读取并哈希所有已索引源文件；自动同步仍由 mtime/size 与文件事件
//! 选择候选。内容哈希变化才解析和提取，随后单文件事务 replace_file 并同步
//! parsed / files 表。
//!
//! 产物语义硬化：部分失败真实列出——读取失败 / 二进制 / 超限 / 入库
//! 失败的文件计入 failed 并列出（failed_files 上限 20，超出置
//! failed_files_truncated=true）。

use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use rayon::prelude::*;

use crate::manager::{FileRecord, ProjectContext};
use crate::walker::{self, SourceFile};
use codeidx_protocol::tools::SyncReport;

/// failed_files 列名上限（超出的文件仍计入 failed 总数）。
const FAILED_FILES_MAX: usize = 20;

/// 追加失败文件名；超上限置 truncated 标记。
fn push_failed(list: &mut Vec<String>, truncated: &mut bool, rel: String) {
    if list.len() < FAILED_FILES_MAX {
        list.push(rel);
    } else {
        *truncated = true;
    }
}

enum FileUpdate {
    Failed,
    Metadata,
    Parsed(walker::LoadedFile),
}

/// 在同一个 worker 内完成读取、哈希比较和按需解析。完全未变的文件不占用结果槽位。
fn check_file(sf: &SourceFile, old: Option<&FileRecord>) -> Option<FileUpdate> {
    let Ok(source) = walker::read_and_hash_file(sf) else {
        return Some(FileUpdate::Failed);
    };
    if let Some(rec) = old.filter(|rec| rec.hash == source.hash.to_hex().as_str()) {
        return (rec.mtime != sf.mtime || rec.size != sf.size).then_some(FileUpdate::Metadata);
    }
    Some(FileUpdate::Parsed(source.parse()))
}

/// 对已挂载上下文执行一次增量同步（手动 sync_project）。
///
/// 手动同步逐文件复核哈希。Git 清单不覆盖无仓库、未跟踪文件，且 Git 自己也有 stat 快筛。
pub(crate) fn reconcile(
    ctx: &mut ProjectContext,
    present: Vec<SourceFile>,
    started: Instant,
) -> SyncReport {
    reconcile_changes(ctx, present, started, |_| true, &Default::default())
}

/// 监听点名的路径也需要复核内容，覆盖同秒同大小的原子替换。
/// `force_rehash`：无论快筛结果如何都复核的相对路径集合。
pub(crate) fn reconcile_changes(
    ctx: &mut ProjectContext,
    present: Vec<SourceFile>,
    started: Instant,
    changed: impl Fn(&Path) -> bool,
    force_rehash: &std::collections::HashSet<String>,
) -> SyncReport {
    // ---- 三分类（纯内存比对，无 IO）----
    let present_map: HashMap<&str, &SourceFile> = present
        .iter()
        .map(|sf| (sf.rel_path.as_str(), sf))
        .collect();

    let mut added: Vec<&SourceFile> = Vec::new();
    let mut candidates: Vec<&SourceFile> = Vec::new();
    for sf in &present {
        match ctx.files.get(&sf.rel_path) {
            None => added.push(sf),
            Some(rec) => {
                if rec.mtime != sf.mtime
                    || rec.size != sf.size
                    || changed(&sf.abs)
                    || force_rehash.contains(sf.rel_path.as_str())
                {
                    candidates.push(sf);
                }
            }
        }
    }
    let removed: Vec<String> = ctx
        .files
        .keys()
        .filter(|rel| !present_map.contains_key(rel.as_str()))
        .cloned()
        .collect();

    // ---- 部分失败记账（产物语义硬化）----
    let mut failed: u64 = 0;
    let mut failed_files: Vec<String> = Vec::new();
    let mut failed_truncated = false;

    // ---- 删除先行（单文件事务）----
    let mut removed_n = 0u64;
    for rel in &removed {
        if let Err(err) = ctx.store.remove_file(rel) {
            tracing::warn!(rel = %rel, error = %err.message, "remove_file failed; keeping record");
            failed += 1;
            push_failed(&mut failed_files, &mut failed_truncated, rel.clone());
            continue;
        }
        ctx.files.remove(rel);
        ctx.parsed.remove(rel);
        removed_n += 1;
    }

    let files_read = (added.len() + candidates.len()) as u64;
    let files = &ctx.files;
    let updates: Vec<_> = added
        .into_par_iter()
        .chain(candidates)
        .filter_map(|sf| check_file(sf, files.get(&sf.rel_path)).map(|update| (sf, update)))
        .collect();

    // 完全未变的文件也已完成哈希，只有读取和校验失败的文件需要扣除。
    let mut files_hashed = files_read;
    let mut files_parsed = 0u64;
    let mut added_n = 0u64;
    let mut modified_n = 0u64;
    for (sf, update) in updates {
        let lf = match update {
            FileUpdate::Failed => {
                files_hashed -= 1;
                failed += 1;
                push_failed(
                    &mut failed_files,
                    &mut failed_truncated,
                    sf.rel_path.clone(),
                );
                continue;
            }
            FileUpdate::Metadata => {
                // 仅 touch 时保留解析缓存和索引，刷新自动同步的快筛元数据。
                if let Some(rec) = ctx.files.get_mut(&sf.rel_path) {
                    rec.mtime = sf.mtime;
                    rec.size = sf.size;
                }
                continue;
            }
            FileUpdate::Parsed(lf) => lf,
        };
        files_parsed += 1;
        if let Err(err) = ctx.store.replace_file_with_calls(&lf.parsed, &lf.calls) {
            tracing::warn!(
                rel = %sf.rel_path,
                error = %err.message,
                "replace_file failed; keeping old index"
            );
            failed += 1;
            push_failed(
                &mut failed_files,
                &mut failed_truncated,
                sf.rel_path.clone(),
            );
            continue;
        }
        if ctx.files.insert(sf.rel_path.clone(), lf.record).is_some() {
            modified_n += 1;
        } else {
            added_n += 1;
        }
        ctx.parsed.insert(sf.rel_path.clone(), lf.parsed);
    }

    ctx.callflow_skipped += failed as usize;
    // 溯源刷新：文件表已变更，指纹与 git 状态（提交 / 脏改）一并重算。
    ctx.provenance = crate::provenance::tree_provenance(&ctx.root, &ctx.files);
    SyncReport {
        added: added_n,
        modified: modified_n,
        removed: removed_n,
        files: ctx.files.len() as u64,
        elapsed_ms: started.elapsed().as_millis() as u64,
        files_read,
        files_hashed,
        files_parsed,
        files_written: added_n + modified_n,
        failed,
        failed_files,
        failed_files_truncated: failed_truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeidx_ast::Lang;
    use codeidx_store::Store;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let seq = SEQ.fetch_add(1, Ordering::SeqCst);
        let dst = std::env::temp_dir().join(format!(
            "codeidx-sync-test-{tag}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dst).expect("create tempdir");
        dst
    }

    /// 手工构造上下文（不依赖 mount）。
    fn make_ctx() -> ProjectContext {
        ProjectContext {
            root: PathBuf::from("/tmp/ctx"),
            store: Store::new(false).expect("store"),
            parsed: HashMap::new(),
            files: HashMap::new(),
            callflow_skipped: 0,
            vector_degraded: false,
            vector_degraded_reason: String::new(),
            provenance: crate::provenance::tree_provenance(Path::new("/tmp/ctx"), &HashMap::new()),
        }
    }

    fn source_of(root: &Path, name: &str, mtime: u64, size: u64) -> SourceFile {
        SourceFile {
            rel_path: name.to_string(),
            abs: root.join(name),
            mtime,
            size,
            lang: Lang::Rust,
        }
    }

    #[test]
    fn read_failure_after_scan_keeps_cached_file_and_call_sites() {
        let root = temp_dir("read-failure");
        let path = root.join("a.rs");
        fs::write(&path, "fn run() { before(); }").unwrap();
        let mut ctx = make_ctx();
        let present = walker::collect(&root);
        let first = reconcile(&mut ctx, present.clone(), Instant::now());
        assert_eq!(first.added, 1);
        let record = ctx.files["a.rs"].clone();
        let parsed = ctx.parsed["a.rs"].clone();
        let fingerprint = ctx.provenance.content_fingerprint.clone();
        let sites = ctx.store.call_graph().unwrap().sites;
        assert!(sites.iter().any(|site| site.name == "before"));

        // 扫描后、读取前文件消失：不是本轮已确认的删除，必须保留上次快照。
        fs::remove_file(&path).unwrap();
        let report = reconcile(&mut ctx, present, Instant::now());
        assert_eq!((report.files_read, report.files_hashed), (1, 0));
        assert_eq!((report.files_parsed, report.files_written), (0, 0));
        assert_eq!((report.failed, report.removed, report.files), (1, 0, 1));
        assert_eq!(report.failed_files, ["a.rs"]);
        assert_eq!(ctx.files["a.rs"], record);
        assert_eq!(ctx.parsed["a.rs"], parsed);
        assert_eq!(ctx.provenance.content_fingerprint, fingerprint);
        assert_eq!(ctx.store.call_graph().unwrap().sites, sites);
        assert!(ctx.store.read_symbol("a.rs", "run").unwrap().is_some());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn auto_sync_rechecks_events_and_refreshes_touch_metadata_without_parsing() {
        let root = temp_dir("watcher");
        fs::write(root.join("a.rs"), "fn run() { first(); }").unwrap();
        fs::write(root.join("b.rs"), "fn other() {}").unwrap();
        let mut ctx = make_ctx();
        let mut present = walker::collect(&root);
        let first = reconcile(&mut ctx, present.clone(), Instant::now());
        assert_eq!(first.added, 2);

        // 只改动 a 的快筛时间，b 没收到事件且元数据不变：只复核 a。
        present[0].mtime += 1;
        let auto = |ctx: &mut ProjectContext, event: bool| {
            reconcile_changes(
                ctx,
                present.clone(),
                Instant::now(),
                |path| event && path == present[0].abs,
                &Default::default(),
            )
        };
        let touch = auto(&mut ctx, false);
        assert_eq!((touch.files_read, touch.files_hashed), (1, 1));
        assert_eq!((touch.files_parsed, touch.files_written), (0, 0));
        assert_eq!(ctx.files["a.rs"].mtime, present[0].mtime);
        assert_eq!(auto(&mut ctx, false).files_read, 0);

        // 等长、同元数据的改写由事件点名复核，并更新调用点。
        fs::write(root.join("a.rs"), "fn run() { later(); }").unwrap();
        let change = auto(&mut ctx, true);
        assert_eq!((change.files_read, change.files_hashed), (1, 1));
        assert_eq!((change.files_parsed, change.files_written), (1, 1));
        assert_eq!(change.modified, 1);
        let sites = ctx.store.call_graph().unwrap().sites;
        assert!(sites.iter().any(|site| site.name == "later"));
        assert!(!sites.iter().any(|site| site.name == "first"));
        fs::remove_dir_all(root).ok();
    }

    /// 变更候选读取失败（含 NUL）→ failed=1、failed_files 列出、
    /// 旧记录保留。
    #[test]
    fn reconcile_lists_binary_failure_in_failed_files() {
        let root = temp_dir("failed");
        let mut nul = b"pub fn gone_binary() -> u32 { 0 }".to_vec();
        nul.push(0u8);
        fs::write(root.join("a.rs"), &nul).expect("write nul a.rs");

        let mut ctx = make_ctx();
        ctx.files.insert(
            "a.rs".to_string(),
            FileRecord {
                mtime: 1,
                size: 4,
                hash: "old".to_string(),
            },
        );
        // 磁盘版本 mtime/size 已变 → 变更候选 → 读取报 Binary。
        let present = vec![source_of(&root, "a.rs", 2, 40)];
        let report = reconcile(&mut ctx, present, Instant::now());

        assert_eq!(report.added, 0);
        assert_eq!(report.modified, 0);
        assert_eq!(report.removed, 0);
        assert_eq!(report.failed, 1, "binary candidate counted");
        assert_eq!((report.files_read, report.files_hashed), (1, 0));
        assert_eq!((report.files_parsed, report.files_written), (0, 0));
        assert_eq!(report.failed_files, vec!["a.rs".to_string()]);
        assert!(!report.failed_files_truncated);
        // 旧记录保留（失败不清索引）。
        assert!(ctx.files.contains_key("a.rs"));
        fs::remove_dir_all(&root).ok();
    }

    /// 失败文件超过 20 条：failed 计全量、failed_files 截断到 20、
    /// failed_files_truncated=true。
    #[test]
    fn reconcile_truncates_failed_files_beyond_twenty() {
        let root = temp_dir("truncate");
        let mut nul = b"pub fn x() -> u32 { 0 }".to_vec();
        nul.push(0u8);
        fs::write(root.join("nul.rs"), &nul).expect("write shared nul source");

        let mut ctx = make_ctx();
        let mut present = Vec::new();
        for i in 0..25 {
            let name = format!("f{i:02}.rs");
            ctx.files.insert(
                name.clone(),
                FileRecord {
                    mtime: 1,
                    size: 4,
                    hash: "old".to_string(),
                },
            );
            let mut sf = source_of(&root, "nul.rs", 2, 40);
            sf.rel_path = name.clone();
            present.push(sf);
        }
        let report = reconcile(&mut ctx, present, Instant::now());
        assert_eq!(report.failed, 25, "failed counts all 25");
        assert_eq!(report.failed_files.len(), 20, "list capped at 20");
        assert!(report.failed_files_truncated);
        fs::remove_dir_all(&root).ok();
    }

    /// 无失败时 failed 字段零值但恒出现。
    #[test]
    fn reconcile_zero_failures_reported_honestly() {
        let root = temp_dir("clean");
        fs::write(root.join("ok.rs"), "pub fn fine() -> u32 { 1 }").expect("write");

        let mut ctx = make_ctx();
        let present = vec![source_of(&root, "ok.rs", 1, 30)];
        let report = reconcile(&mut ctx, present, Instant::now());
        assert_eq!(report.failed, 0);
        assert!(report.failed_files.is_empty());
        assert!(!report.failed_files_truncated);
        assert_eq!(report.added, 1);
        fs::remove_dir_all(&root).ok();
    }
}
