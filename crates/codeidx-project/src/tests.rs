//! codeidx-project 单元测试（Phase 1-B）。
//!
//! 全部用 tests/fixtures/sample-project 真实挂载；需要改文件的用例
//! 先把 fixture 复制到 tempdir，不污染仓库。测试各自持有独立
//! ProjectManager 实例，天然并行安全。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::walker;
use crate::ProjectManager;

/// fixture 根目录（仓库内只读迷你仓：3 rust + 2 py + 1 ts + __pycache__）。
fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/sample-project")
        // canonicalize：与 MountReport.path 的 canonical 形态对齐
        .canonicalize()
        .expect("fixture dir exists")
}

/// 递归复制目录（fixture → tempdir 工作副本）。
fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create tempdir");
    for entry in fs::read_dir(src).expect("read fixture dir") {
        let entry = entry.expect("fixture entry");
        let ty = entry.file_type().expect("fixture entry type");
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), &to).expect("copy fixture file");
        }
    }
}

/// 唯一 tempdir 名计数器：测试并行时副本互不冲突。
static COPY_SEQ: AtomicU64 = AtomicU64::new(0);

/// fixture 的独立 tempdir 副本（可自由修改）。
fn temp_project(tag: &str) -> PathBuf {
    let seq = COPY_SEQ.fetch_add(1, Ordering::SeqCst);
    let dst = std::env::temp_dir().join(format!(
        "codeidx-project-test-{tag}-{}-{seq}",
        std::process::id()
    ));
    copy_dir(&fixture_root(), &dst);
    dst
}

/// mount 后 files==6（3 rust + 2 py + 1 ts）、symbols>=10、parsed 含 6 键。
#[test]
fn mount_indexes_six_source_files() {
    let mgr = ProjectManager::new();
    let root = fixture_root();
    let report = mgr.mount(&root, false).expect("mount fixture");
    assert!(report.mounted);
    assert_eq!(report.files, 6, "3 rust + 2 py + 1 ts");
    assert!(report.symbols >= 10, "symbols = {}", report.symbols);
    assert!(!report.vector);
    assert_eq!(report.path, root.to_string_lossy().into_owned());

    mgr.with_project(&root, |ctx| {
        assert_eq!(ctx.parsed.len(), 6, "parsed cache holds all files");
        assert_eq!(ctx.files.len(), 6);
        for rel in [
            "src/lib.rs",
            "src/main.rs",
            "src/utils.rs",
            "app.py",
            "utils.py",
            "index.ts",
        ] {
            assert!(ctx.files.contains_key(rel), "missing {rel}");
        }
        // __pycache__ 黑名单 + Cargo.toml/README.md 非源文件，一并不可见。
        assert!(!ctx.files.keys().any(|k| k.contains("__pycache__")));
        assert!(!ctx.files.contains_key("Cargo.toml"));
        assert_eq!(ctx.store.stats().files, 6);
        assert!(ctx.store.stats().symbols >= 10);
        Ok(())
    })
    .expect("with_project after mount");

    mgr.unmount(&root).expect("cleanup unmount");
}

/// 重复 mount 同一路径幂等：两次 stats 一致、list 无重复条目。
#[test]
fn remount_same_path_is_idempotent() {
    let mgr = ProjectManager::new();
    let root = fixture_root();
    let first = mgr.mount(&root, false).expect("first mount");
    let second = mgr.mount(&root, false).expect("second mount");
    assert_eq!(first.files, second.files);
    assert_eq!(first.symbols, second.symbols);

    let list = mgr.list();
    assert_eq!(list.len(), 1, "no duplicate entries: {list:?}");
    assert_eq!(list[0].path, root.to_string_lossy().into_owned());
    assert_eq!(list[0].files, first.files);
    assert_eq!(list[0].symbols, first.symbols);
    assert!(list[0].lsps.is_empty(), "Phase 1 has no LSP processes");
    assert!(!list[0].vector);

    mgr.unmount(&root).expect("cleanup unmount");
}

/// 未挂载路径 with_project 报 "not mounted"（F1.11 文案）。
#[test]
fn with_project_requires_mount() {
    let mgr = ProjectManager::new();
    let missing = Path::new("/tmp/codeidx-definitely-not-mounted-xyz");
    let err = mgr
        .with_project(missing, |_| Ok(()))
        .expect_err("unmounted path must fail");
    assert!(err.message.contains("not mounted"), "{:?}", err.message);
    assert!(err.message.contains("codeidx-definitely-not-mounted-xyz"));
}

/// unmount 后再查报 "not mounted"、二次 unmount 报错、list 不含。
#[test]
fn unmount_releases_context() {
    let mgr = ProjectManager::new();
    let root = fixture_root();
    mgr.mount(&root, false).expect("mount");

    let report = mgr.unmount(&root).expect("unmount");
    assert!(report.unmounted);
    assert_eq!(report.killed_lsps, 0, "Phase 1 has no LSP to kill");

    let err = mgr.unmount(&root).expect_err("double unmount must fail");
    assert!(err.message.contains("not mounted"), "{:?}", err.message);
    let err = mgr
        .with_project(&root, |_| Ok(()))
        .expect_err("query after unmount must fail");
    assert!(err.message.contains("not mounted"), "{:?}", err.message);

    let listed = root.to_string_lossy().into_owned();
    assert!(
        !mgr.list().iter().any(|p| p.path == listed),
        "list must not contain unmounted root"
    );
}

/// sync 三分类：改 1 增 1 删 1 → 1/1/1，且 store 检索反映变更。
#[test]
fn sync_reconciles_add_modify_remove() {
    let mgr = ProjectManager::new();
    let root = temp_project("sync");
    mgr.mount_with_auto_sync(&root, false, false)
        .expect("mount copy without watcher");

    // 改 1：src/lib.rs 追加函数（size 与内容都变）。
    let lib = root.join("src/lib.rs");
    let old = fs::read_to_string(&lib).expect("read lib.rs");
    fs::write(
        &lib,
        format!("{old}pub fn edited_fn_added_later() -> u32 {{ 7 }}"),
    )
    .expect("append to lib.rs");
    // 增 1：全新文件。
    fs::write(
        root.join("src/extra.rs"),
        "pub fn brand_new_fn() -> u32 { 42 }",
    )
    .expect("write extra.rs");
    // 删 1：移除 app.py。
    fs::remove_file(root.join("app.py")).expect("remove app.py");
    // 让秒级 mtime 也翻转（快筛本就命中 size 变化，此处只为稳定）。
    std::thread::sleep(Duration::from_millis(1100));

    let report = mgr.sync(&root).expect("sync");
    assert_eq!(report.added, 1, "added: {report:?}");
    assert_eq!(report.modified, 1, "modified: {report:?}");
    assert_eq!(report.removed, 1, "removed: {report:?}");
    assert_eq!(report.files, 6, "6 + 1 - 1 = 6");
    assert_eq!((report.files_read, report.files_hashed), (6, 6));
    assert_eq!((report.files_parsed, report.files_written), (2, 2));

    mgr.with_project(&root, |ctx| {
        // 新文件已入库可检索。
        let hits = ctx
            .store
            .search_keyword("brand_new_fn", 8)
            .expect("search new");
        assert!(
            hits.iter().any(|h| h.file == "src/extra.rs"),
            "extra.rs must be searchable: {:?}",
            hits.iter().map(|h| h.file.clone()).collect::<Vec<_>>()
        );
        // 修改后的内容已生效。
        let hits = ctx
            .store
            .search_keyword("edited_fn_added_later", 8)
            .expect("search edited");
        assert!(!hits.is_empty(), "edited content must be indexed");
        // 删除的文件不再可检索：helper_spinner 仍有命中（utils.py 等），
        // 但任何命中都不应来自 app.py。
        let hits = ctx
            .store
            .search_keyword("helper_spinner", 8)
            .expect("search helper");
        assert!(!hits.is_empty(), "utils.py still indexed");
        assert!(
            hits.iter().all(|h| h.file != "app.py"),
            "app.py content must be gone"
        );
        assert!(!ctx.files.contains_key("app.py"));
        assert!(ctx.files.contains_key("src/extra.rs"));
        assert_eq!(ctx.files.len(), 6);
        Ok(())
    })
    .expect("with_project after sync");

    // 二次同步仍复核所有内容，但不解析、不写索引。
    let again = mgr.sync(&root).expect("second sync");
    assert_eq!((again.added, again.modified, again.removed), (0, 0, 0));
    assert_eq!((again.files_read, again.files_hashed), (6, 6));
    assert_eq!((again.files_parsed, again.files_written), (0, 0));

    mgr.unmount(&root).expect("cleanup unmount");
    fs::remove_dir_all(&root).ok();
}

/// walker 过滤：node_modules / .git 黑名单、600KB 大文件、含 NUL 二进制。
#[test]
fn walker_skips_blacklist_large_and_binary_files() {
    let mgr = ProjectManager::new();
    let root = temp_project("walker");

    // 黑名单目录里的源文件。
    fs::create_dir_all(root.join("node_modules")).expect("mkdir node_modules");
    fs::write(
        root.join("node_modules/x.rs"),
        "pub fn blacklisted_dep_fn() -> u32 { 1 }",
    )
    .expect("write node_modules/x.rs");
    fs::create_dir_all(root.join(".git")).expect("mkdir .git");
    fs::write(root.join(".git/config"), "[core]").expect("write .git/config");
    // 600KB 大文件（> 512KB 防线）。
    let big_body = "// padding".repeat(60_000); // 600KB
    let big = format!("pub fn big_file_fn() -> u32 {{ 1 }} {big_body}");
    fs::write(root.join("big.rs"), &big).expect("write big.rs");
    // 含 NUL 的二进制（扩展名命中 lang，靠 NUL 防线跳过）。
    let mut nul = b"pub fn nul_file_fn() -> u32 { 0 }".to_vec();
    nul.push(0u8);
    nul.extend_from_slice(b"binary-junk");
    fs::write(root.join("nul.rs"), &nul).expect("write nul.rs");

    let report = mgr.mount(&root, false).expect("mount polluted copy");
    assert_eq!(
        report.files, 6,
        "only the 6 fixture sources; got {}",
        report.files
    );

    mgr.with_project(&root, |ctx| {
        for banned in ["node_modules/x.rs", ".git/config", "big.rs", "nul.rs"] {
            assert!(!ctx.files.contains_key(banned), "{banned} must be skipped");
        }
        // 检索词取各污染文件的独有词：拆词 OR 匹配下 "fn" 这类公共词
        // 会让正常块命中、断言失真。
        for needle in ["blacklisted", "big", "junk"] {
            let hits = ctx.store.search_keyword(needle, 8).expect("search");
            assert!(
                hits.is_empty(),
                "{needle} must not be indexed: {:?}",
                hits.iter().map(|h| h.file.clone()).collect::<Vec<_>>()
            );
        }
        Ok(())
    })
    .expect("with_project after polluted mount");

    mgr.unmount(&root).expect("cleanup unmount");
    fs::remove_dir_all(&root).ok();
}

/// mount 不存在路径报 "path not found"。
#[test]
fn mount_missing_path_reports_not_found() {
    let mgr = ProjectManager::new();
    let missing = Path::new("/tmp/codeidx-definitely-missing-root-xyz");
    let err = mgr.mount(missing, false).expect_err("mount missing path");
    assert!(err.message.contains("path not found"), "{:?}", err.message);
    assert!(err.message.contains("codeidx-definitely-missing-root-xyz"));
    assert!(mgr.list().is_empty());
}

/// 未挂载路径 sync 报 "not mounted"。
#[test]
fn sync_requires_mount() {
    let mgr = ProjectManager::new();
    let missing = Path::new("/tmp/codeidx-never-mounted-xyz");
    let err = mgr.sync(missing).expect_err("sync unmounted");
    assert!(err.message.contains("not mounted"), "{:?}", err.message);
}

/// walker 遵循项目根 .gitignore。
#[test]
fn collect_honors_gitignore() {
    let root = temp_project("gitignore");
    fs::write(root.join(".gitignore"), "ignored.rs").expect("write .gitignore");
    fs::write(root.join("ignored.rs"), "pub fn ignored_fn() -> u32 { 0 }")
        .expect("write ignored.rs");

    let collected = walker::collect(&root);
    assert!(
        !collected.iter().any(|s| s.rel_path == "ignored.rs"),
        "gitignored file must not be collected"
    );
    assert!(collected.iter().any(|s| s.rel_path == "src/lib.rs"));
    // 元数据完整：mtime 与 size 均有值。
    let lib = collected
        .iter()
        .find(|s| s.rel_path == "src/lib.rs")
        .unwrap();
    assert!(lib.size > 0);
    assert!(lib.mtime > 0);

    fs::remove_dir_all(&root).ok();
}

// ------------------------------------------------------------------ Phase 2 --
// 向量挂载管线（Issue #5）：环境变量门禁 + 真模型冒烟（#[ignore]）。

#[cfg(feature = "vector")]
use crate::manager::vm_rss_kb;

/// F2.5：CODEIDX_DISABLE_VECTOR=1 时 mount 一律 vector=false 且不碰模型。
#[cfg(feature = "vector")]
#[test]
fn disable_vector_env_forces_fts_only() {
    let _guard = crate::mount::VECTOR_ENV_LOCK
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    std::env::set_var("CODEIDX_DISABLE_VECTOR", "1");
    let mgr = ProjectManager::new();
    let report = mgr.mount(&fixture_root(), true).expect("mount");
    // 先清环境变量再断言：断言失败也不泄漏进程环境。
    std::env::remove_var("CODEIDX_DISABLE_VECTOR");
    assert!(report.mounted);
    assert_eq!(report.files, 6);
    assert!(!report.vector, "F2.5: 禁用环境变量下 vector 必须为 false");
    // 挂载正常、检索走纯 FTS5 路径。
    mgr.with_project(&fixture_root(), |ctx| {
        assert!(!ctx.store.is_vector_enabled());
        assert!(!ctx.store.search_keyword("unicorn", 8).unwrap().is_empty());
        let err = ctx.store.search_vector("unicorn", 8).unwrap_err();
        assert!(err.message.contains("vector search disabled"), "{err:?}");
        Ok(())
    })
    .expect("with_project");
    mgr.unmount(&fixture_root()).expect("cleanup");
}

/// F2.2 冒烟（真模型，#[ignore]）：需 ~/.cache/codeidx-mcp 已有
/// bge-small-zh-v1.5 缓存（探针已下载 90.5MB，可拷贝；空缓存时首次运行
/// 联网下载）。中文查询应命中 unicorn_marker_fn（store 层等价调用）。
///
/// 手动运行：cargo test -p codeidx-project real_vector -- --ignored --nocapture
#[cfg(feature = "vector")]
#[test]
#[ignore = "real fastembed model required (cache at ~/.cache/codeidx-mcp)"]
fn real_vector_smoke_chinese_query() {
    let _guard = crate::mount::VECTOR_ENV_LOCK
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let mgr = ProjectManager::new();
    let root = fixture_root();
    let rss_before = vm_rss_kb();
    let t0 = std::time::Instant::now();
    let report = mgr.mount(&root, true).expect("mount with vector");
    let mount_ms = t0.elapsed().as_millis();
    assert!(
        report.vector,
        "真模型环境应启用向量（缓存缺失请先跑探针或允许联网下载）"
    );
    let rss_after = vm_rss_kb();
    let delta_mb = (rss_after.unwrap_or(0) as f64 - rss_before.unwrap_or(0) as f64) / 1024.0;
    eprintln!(
        "[smoke] mount files={} elapsed_ms={mount_ms} VmRSS {rss_before:?} -> {rss_after:?} KB (+{delta_mb:.1} MB)",
        report.files
    );

    let query = "组合配置生成标记字符串的函数";
    mgr.with_project(&root, |ctx| {
        // 纯向量路。
        let t = std::time::Instant::now();
        let hits = ctx.store.search_vector(query, 8).expect("search_vector");
        let dt = t.elapsed().as_millis();
        eprintln!("[smoke] search_vector elapsed={dt}ms hits={}", hits.len());
        for (i, h) in hits.iter().enumerate() {
            eprintln!(
                "[smoke]   #{} score={:.4} {} L{}-{} {}",
                i + 1,
                h.score,
                h.file,
                h.start_line,
                h.end_line,
                h.symbol.clone().unwrap_or_default()
            );
        }
        assert!(
            hits.iter()
                .any(|h| h.symbol.as_deref() == Some("unicorn_marker_fn")),
            "vector 中文查询应命中 unicorn_marker_fn: {:?}",
            hits.iter().map(|h| h.symbol.clone()).collect::<Vec<_>>()
        );
        // 混合路（RRF 融合）。
        let t = std::time::Instant::now();
        let hy = ctx.store.search_hybrid(query, 8).expect("search_hybrid");
        let dt2 = t.elapsed().as_millis();
        eprintln!("[smoke] search_hybrid elapsed={dt2}ms hits={}", hy.len());
        for (i, h) in hy.iter().enumerate() {
            eprintln!(
                "[smoke]   #{} score={:.4} {} L{}-{} {}",
                i + 1,
                h.score,
                h.file,
                h.start_line,
                h.end_line,
                h.symbol.clone().unwrap_or_default()
            );
        }
        assert!(
            hy.iter()
                .any(|h| h.symbol.as_deref() == Some("unicorn_marker_fn")),
            "hybrid 中文查询应命中 unicorn_marker_fn"
        );
        Ok(())
    })
    .expect("with_project smoke");
    mgr.unmount(&root).expect("cleanup");
}

// ------------------------------------------------- 溯源维度（P0 / P1）--

/// mount 回执携带溯源：非 git 副本 detected=false + reason 非空，
/// 指纹非空且 fingerprint_files 等于已索引文件数。
#[test]
fn mount_report_carries_provenance() {
    let mgr = ProjectManager::new();
    let root = temp_project("prov-mount");
    let report = mgr.mount(&root, false).expect("mount copy");
    let prov = &report.provenance;
    assert!(!prov.git.detected, "tempdir 副本不是 git 工作树");
    assert!(!prov.git.reason.is_empty(), "读不到 git 必须有 reason");
    assert_eq!(prov.git.head, "");
    assert_eq!(prov.fingerprint_files, report.files);
    assert_eq!(prov.content_fingerprint.len(), 64, "blake3 十六进制");
    assert_eq!(prov.fingerprint_scope, "indexed_files");
    // list 的精简溯源与 mount 一致。
    let infos = mgr.list();
    let info = infos.first().expect("one project listed");
    assert!(!info.git_detected);
    assert!(!info.dirty);
    assert_eq!(info.head, "");
    assert_eq!(info.content_fingerprint, prov.content_fingerprint);
    fs::remove_dir_all(&root).ok();
}

/// sync 后指纹必须重算：改一个文件再 sync，ProjectInfo 的指纹随之变化。
#[test]
fn sync_refreshes_content_fingerprint() {
    let mgr = ProjectManager::new();
    let root = temp_project("prov-sync");
    let before = mgr
        .mount_with_auto_sync(&root, false, false)
        .expect("mount copy")
        .provenance
        .content_fingerprint;
    // 改内容（哈希必变）；mtime 粒度为秒，sleep 规避同秒同大小快筛漏判。
    fs::write(
        root.join("src/lib.rs"),
        "pub fn brand_new_marker() -> u32 { 42 }\n",
    )
    .expect("rewrite lib.rs");
    std::thread::sleep(Duration::from_millis(1100));
    let report = mgr.sync(&root).expect("sync");
    assert_eq!(report.modified, 1, "一处修改");
    let after = mgr
        .list()
        .first()
        .expect("listed")
        .content_fingerprint
        .clone();
    assert_ne!(after, before, "sync 后指纹必须重算，不得过期");
    assert_eq!(after.len(), 64);
    // 上下文缓存也同步刷新（with_project 读到同一值）。
    mgr.with_project(&root, |ctx| {
        assert_eq!(ctx.provenance.content_fingerprint, after);
        assert_eq!(ctx.provenance.fingerprint_files, ctx.files.len() as u64);
        Ok(())
    })
    .expect("with_project");
    fs::remove_dir_all(&root).ok();
}

/// 同内容的两个独立副本：指纹相等，compare_trees 判 identical。
#[test]
fn compare_trees_identical_copies_and_edited_copy() {
    let mgr = ProjectManager::new();
    let a = temp_project("cmp-a");
    let b = temp_project("cmp-b");
    let ra = mgr.mount_with_auto_sync(&a, false, false).expect("mount a");
    let rb = mgr.mount_with_auto_sync(&b, false, false).expect("mount b");
    assert_eq!(
        ra.provenance.content_fingerprint, rb.provenance.content_fingerprint,
        "同内容不同目录指纹相等"
    );
    let same = mgr.compare(&a, &b, None).expect("compare identical");
    assert!(same.identical);
    assert_eq!(same.differ_total, 0);
    assert_eq!(same.same_total, ra.files);
    assert_eq!(same.max_items, 20, "max_items 缺省 20");
    assert_eq!(same.scope, "indexed_files");

    // 改 b 的一个文件并同步 → 指纹不同、differ 列出该文件。
    fs::write(b.join("src/utils.rs"), "pub fn changed() -> u32 { 7 }\n").expect("edit b");
    std::thread::sleep(Duration::from_millis(1100));
    mgr.sync(&b).expect("sync b");
    let diff = mgr.compare(&a, &b, None).expect("compare edited");
    assert!(!diff.identical);
    assert_eq!(diff.differ, vec!["src/utils.rs".to_string()]);
    assert_eq!(diff.differ_total, 1);
    assert_eq!(diff.only_a_total, 0);
    assert_eq!(diff.only_b_total, 0);
    assert_ne!(diff.fingerprint_a, diff.fingerprint_b);

    // 删 b 的一个文件 → only_a 列出。
    fs::remove_file(b.join("app.py")).expect("remove app.py");
    mgr.sync(&b).expect("sync b again");
    let removed = mgr.compare(&a, &b, None).expect("compare removed");
    assert_eq!(removed.only_a, vec!["app.py".to_string()]);
    assert_eq!(removed.only_b_total, 0);
    fs::remove_dir_all(&a).ok();
    fs::remove_dir_all(&b).ok();
}

/// compare_trees 未挂载：两侧都走 `project not mounted: <path>`。
#[test]
fn compare_trees_requires_both_mounted() {
    let mgr = ProjectManager::new();
    let a = temp_project("cmp-unmounted");
    mgr.mount_with_auto_sync(&a, false, false).expect("mount a");
    let err = mgr
        .compare(&a, &fixture_root(), None)
        .expect_err("b not mounted");
    assert!(
        err.message.starts_with("project not mounted: "),
        "message = {}",
        err.message
    );
    let err = mgr
        .compare(&fixture_root(), &a, None)
        .expect_err("a not mounted");
    assert!(err.message.starts_with("project not mounted: "));
    fs::remove_dir_all(&a).ok();
}

/// 同一棵树与自身对比：identical=true 且不死锁（读锁逐个获取后释放）。
#[test]
fn compare_trees_self_is_identical() {
    let mgr = ProjectManager::new();
    let root = temp_project("cmp-self");
    mgr.mount_with_auto_sync(&root, false, false)
        .expect("mount");
    let report = mgr.compare(&root, &root, Some(1)).expect("self compare");
    assert!(report.identical);
    assert_eq!(report.max_items, 1);
    assert!(!report.truncated, "无差异不触发截断");
    fs::remove_dir_all(&root).ok();
}

/// git 可用时初始化仓库并提交全部文件；不可用返回 false（调用方跳过）。
fn git_init_commit(root: &Path) -> bool {
    let run = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    };
    run(&["init", "-q"])
        && run(&["add", "-A"])
        && run(&[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-qm",
            "init",
        ])
}

/// 回归（审查 Major）：等长改写并把 mtime 还原成原值，size 与 mtime 都
/// 不变，纯快筛会漏判，指纹停在旧值。手动 sync 必须逐个复核。
#[test]
fn manual_sync_catches_same_size_same_mtime_edit_via_git() {
    let mgr = ProjectManager::new();
    let root = temp_project("prov-stale");
    if !git_init_commit(&root) {
        eprintln!("skip: git unavailable");
        return;
    }
    let file = root.join("src/lib.rs");
    let before = mgr
        .mount_with_auto_sync(&root, false, false)
        .expect("mount")
        .provenance
        .content_fingerprint;
    let original = fs::read(&file).expect("read");
    let mtime = fs::metadata(&file)
        .and_then(|m| m.modified())
        .expect("mtime");
    // 等长改写：翻转一个字节，长度不变。
    let mut edited = original.clone();
    let pos = edited
        .iter()
        .position(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
        .expect("editable byte");
    edited[pos] = if edited[pos] == b'x' { b'y' } else { b'x' };
    assert_eq!(edited.len(), original.len(), "必须等长");
    fs::write(&file, &edited).expect("rewrite");
    // 还原 mtime，使快筛的两个判据都不变。
    fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|f| f.set_modified(mtime))
        .expect("restore mtime");
    let report = mgr.sync(&root).expect("sync");
    assert_eq!(report.modified, 1, "git 已知脏的文件必须被复核");
    let after = mgr
        .list()
        .first()
        .expect("listed")
        .content_fingerprint
        .clone();
    assert_ne!(after, before, "指纹必须反映新内容，不得停在旧值");
}

/// 无 Git 时同尺寸同 mtime 的改写也必须由手动同步发现。
#[test]
fn manual_sync_rehashes_without_git() {
    let mgr = ProjectManager::new();
    let root = temp_project("full-rehash");
    let file = root.join("src/lib.rs");
    let before = mgr
        .mount_with_auto_sync(&root, false, false)
        .unwrap()
        .provenance
        .content_fingerprint;
    let mtime = fs::metadata(&file).unwrap().modified().unwrap();
    let mut bytes = fs::read(&file).unwrap();
    let index = bytes.iter().position(|byte| *byte == b'a').unwrap();
    bytes[index] = b'z';
    fs::write(&file, bytes).unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let report = mgr.sync(&root).unwrap();
    assert_eq!(report.modified, 1);
    assert_eq!((report.files_read, report.files_hashed), (6, 6));
    assert_eq!((report.files_parsed, report.files_written), (1, 1));
    assert_ne!(mgr.list()[0].content_fingerprint, before);
    mgr.unmount(&root).unwrap();
    fs::remove_dir_all(root).ok();
}

/// 未索引的资源变化不改变源码指纹，范围必须如实声明。
#[test]
fn fingerprint_scope_excludes_unindexed_resources() {
    let mgr = ProjectManager::new();
    let root = temp_project("scope-resource");
    let before = mgr
        .mount_with_auto_sync(&root, false, false)
        .unwrap()
        .provenance;
    fs::write(root.join("resource.bin"), [0, 1, 2, 255]).unwrap();
    mgr.sync(&root).unwrap();
    assert_eq!(
        mgr.list()[0].content_fingerprint,
        before.content_fingerprint
    );
    assert_eq!(before.fingerprint_scope, "indexed_files");
    mgr.unmount(&root).unwrap();
    fs::remove_dir_all(root).ok();
}

/// git 读取 status 失败时：detected=true 但 dirty_counts_known=false，
/// list 的 dirty 不得报为 false（干净），reason 必须说明原因。
#[test]
fn broken_git_index_reports_dirty_unknown_not_clean() {
    let mgr = ProjectManager::new();
    let root = temp_project("prov-broken-index");
    if !git_init_commit(&root) {
        eprintln!("skip: git unavailable");
        return;
    }
    fs::write(root.join(".git/index"), b"GARBAGE-NOT-AN-INDEX").expect("corrupt index");
    let prov = mgr
        .mount_with_auto_sync(&root, false, false)
        .expect("mount")
        .provenance;
    assert!(prov.git.detected, "HEAD 仍可读");
    assert!(!prov.git.dirty_counts_known, "status 失败必须标注未知");
    assert!(
        prov.git.reason.contains("dirty counts unknown"),
        "reason 必须说明: {}",
        prov.git.reason
    );
    let info = mgr.list().into_iter().next().expect("listed");
    assert!(!info.dirty_counts_known);
    assert!(!info.git_reason.is_empty(), "list 也必须带 reason");
}

/// untracked 按文件计数：新目录下两个文件必须数成 2，而不是折叠的 1。
#[test]
fn untracked_counts_files_not_collapsed_dirs() {
    let mgr = ProjectManager::new();
    let root = temp_project("prov-untracked-dir");
    if !git_init_commit(&root) {
        eprintln!("skip: git unavailable");
        return;
    }
    fs::create_dir_all(root.join("newdir")).expect("mkdir");
    fs::write(root.join("newdir/x.rs"), "fn x() {}\n").expect("x");
    fs::write(root.join("newdir/y.rs"), "fn y() {}\n").expect("y");
    let git = mgr
        .mount_with_auto_sync(&root, false, false)
        .expect("mount")
        .provenance
        .git;
    assert!(git.dirty_counts_known);
    assert_eq!(git.untracked, 2, "未跟踪目录必须展开到逐个文件");
}

/// git 的 stderr 文案随 locale 变化会让输出不确定（中文系统上 reason 是
/// 中文），消费方无法稳定匹配。git 调用固定 LC_ALL=C，reason 恒为英文。
#[test]
fn git_reason_is_locale_independent() {
    let root = temp_project("prov-locale");
    // 非 git 目录：reason 来自 git 的 stderr，正是受 locale 影响的那条。
    let git = crate::provenance::git_provenance(&root);
    assert!(!git.detected);
    if git.reason.starts_with("git not available") {
        eprintln!("skip: git unavailable");
        return;
    }
    assert!(
        git.reason.is_ascii(),
        "reason 必须是与 locale 无关的英文: {}",
        git.reason
    );
    assert!(
        git.reason.contains("not a git repository"),
        "reason 文案应稳定可匹配: {}",
        git.reason
    );
}
