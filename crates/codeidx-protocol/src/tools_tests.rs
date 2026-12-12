//! tools.rs 的 DTO 单元测试（拆出以使 tools.rs 保持在 1000 行以内）。
//!
//! 作为 `tools` 的子模块挂载（见 tools.rs 末尾的 `#[path]` 声明），
//! `use super::*` 照常访问全部 DTO。

use super::*;
use serde::de::DeserializeOwned;

/// 测试用零值溯源（git 未检出，reason 非空）。
fn sample_provenance() -> TreeProvenance {
    TreeProvenance {
        git: GitProvenance {
            detected: false,
            head: String::new(),
            branch: String::new(),
            dirty_tracked: 0,
            untracked: 0,
            linked_worktree: false,
            common_dir: String::new(),
            dirty_counts_known: false,
            reason: "not a git repository".into(),
        },
        content_fingerprint: "ab".repeat(32),
        fingerprint_files: 0,
        fingerprint_scope: "indexed_files".into(),
    }
}

fn round_trip<T>(value: &T)
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let json = serde_json::to_string(value).unwrap();
    let back: T = serde_json::from_str(&json).unwrap();
    assert_eq!(&back, value);
}

#[test]
fn mount_report_compact_json_shape() {
    let report = MountReport {
        status: MountStatus::Mounted,
        progress: MountProgressInfo::default(),
        mounted: true,
        path: "/repo".into(),
        files: 12,
        symbols: 34,
        elapsed_ms: 56,
        mem_est_mb: 1.5,
        vector: false,
        skipped_binary: 1,
        skipped_oversize: 2,
        skipped_unsupported: 3,
        vector_degraded: false,
        vector_degraded_reason: String::new(),
        provenance: sample_provenance(),
    };
    let value: Value = serde_json::to_value(&report).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "status": "mounted",
            "mounted": true,
            "path": "/repo",
            "files": 12,
            "symbols": 34,
            "elapsed_ms": 56,
            "mem_est_mb": 1.5,
            "vector": false,
            "skipped_binary": 1,
            "skipped_oversize": 2,
            "skipped_unsupported": 3,
            "vector_degraded": false,
            "vector_degraded_reason": "",
            "provenance": serde_json::to_value(sample_provenance()).unwrap(),
            // 后台挂载进度：完成态全零默认值（字段恒出现，硬编码纪律）。
            "progress": {
                "phase": "",
                "files_total": 0,
                "files_parsed": 0,
                "files_indexed": 0,
                "estimated_remaining_ms": 0,
                "retry_after_ms": 0
            }
        })
    );
    round_trip(&report);
}

/// 硬编码纪律：新固定字段在零值态也必须序列化（AI 按固定字段集判读，
/// 不做缺省键探测）。MountReport 全零 / 未降级时键集完整。
#[test]
fn mount_report_hardcoded_fields_always_present() {
    let value: Value = serde_json::to_value(&MountReport {
        status: MountStatus::Mounted,
        progress: MountProgressInfo::default(),
        mounted: true,
        path: "/r".into(),
        files: 0,
        symbols: 0,
        elapsed_ms: 0,
        mem_est_mb: 0.0,
        vector: false,
        skipped_binary: 0,
        skipped_oversize: 0,
        skipped_unsupported: 0,
        vector_degraded: false,
        vector_degraded_reason: String::new(),
        provenance: sample_provenance(),
    })
    .unwrap();
    for key in [
        "mounted",
        "path",
        "files",
        "symbols",
        "elapsed_ms",
        "mem_est_mb",
        "vector",
        "skipped_binary",
        "skipped_oversize",
        "skipped_unsupported",
        "vector_degraded",
        "vector_degraded_reason",
        "provenance",
    ] {
        assert!(
            value.get(key).is_some(),
            "MountReport 恒出现字段缺失: {key}"
        );
    }
    assert_eq!(value["vector_degraded_reason"], "");
}

/// SearchResult / SyncReport / ProjectInfo 同样遵守恒出现纪律。
#[test]
fn search_sync_info_hardcoded_fields_always_present() {
    let search: Value = serde_json::to_value(&SearchResult {
        results: String::new(),
        mode: SearchMode::Keyword,
        elapsed_ms: 0,
        degraded: false,
        degraded_reason: String::new(),
        total_candidates: 0,
        truncated_snippets: 0,
        next_offset: None,
    })
    .unwrap();
    for key in [
        "results",
        "mode",
        "elapsed_ms",
        "degraded",
        "degraded_reason",
        "total_candidates",
        "truncated_snippets",
    ] {
        assert!(
            search.get(key).is_some(),
            "SearchResult 恒出现字段缺失: {key}"
        );
    }
    assert_eq!(search["degraded_reason"], "");
    assert_eq!(search["results"], "");

    let sync: Value = serde_json::to_value(&SyncReport {
        added: 0,
        modified: 0,
        removed: 0,
        files: 0,
        elapsed_ms: 0,
        files_read: 0,
        files_hashed: 0,
        files_parsed: 0,
        files_written: 0,
        failed: 0,
        failed_files: Vec::new(),
        failed_files_truncated: false,
    })
    .unwrap();
    for key in [
        "added",
        "modified",
        "removed",
        "files",
        "elapsed_ms",
        "files_read",
        "files_hashed",
        "files_parsed",
        "files_written",
        "failed",
        "failed_files",
        "failed_files_truncated",
    ] {
        assert!(sync.get(key).is_some(), "SyncReport 恒出现字段缺失: {key}");
    }
    assert_eq!(sync["failed_files"], serde_json::json!([]));
    assert_eq!(sync["failed_files_truncated"], false);

    let info: Value = serde_json::to_value(&ProjectInfo {
        path: "/r".into(),
        files: 0,
        symbols: 0,
        lsps: Vec::new(),
        vector: false,
        vector_degraded: false,
        vector_degraded_reason: String::new(),
        git_detected: false,
        head: String::new(),
        branch: String::new(),
        dirty_tracked: 0,
        untracked: 0,
        linked_worktree: false,
        dirty: false,
        dirty_counts_known: false,
        git_reason: String::new(),
        content_fingerprint: String::new(),
        fingerprint_scope: "indexed_files".into(),
    })
    .unwrap();
    for key in [
        "path",
        "files",
        "symbols",
        "lsps",
        "vector",
        "vector_degraded",
        "vector_degraded_reason",
        "git_detected",
        "head",
        "dirty",
        "content_fingerprint",
    ] {
        assert!(info.get(key).is_some(), "ProjectInfo 恒出现字段缺失: {key}");
    }
}

#[test]
fn mount_params_parse_snake_case_and_default() {
    let params: MountParams =
        serde_json::from_str(r#"{"path":"/repo","enable_vector":true,"auto_sync":false}"#).unwrap();
    assert_eq!(params.path, "/repo");
    assert_eq!(params.enable_vector, Some(true));
    assert_eq!(params.auto_sync, Some(false));

    let minimal: MountParams = serde_json::from_str(r#"{"path":"/r"}"#).unwrap();
    assert_eq!(minimal.enable_vector, None);
    assert_eq!(minimal.auto_sync, None);
    round_trip(&minimal);
}

#[test]
fn search_mode_serializes_lowercase() {
    assert_eq!(serde_json::to_value(SearchMode::Hybrid).unwrap(), "hybrid");
    assert_eq!(
        serde_json::to_value(SearchMode::Keyword).unwrap(),
        "keyword"
    );
    assert_eq!(serde_json::to_value(SearchMode::Vector).unwrap(), "vector");
}

#[test]
fn lsp_position_params_parse_snake_case() {
    let params: LspPositionParams =
        serde_json::from_str(r#"{"path":"/r","file_path":"src/a.rs","line":3,"character":7}"#)
            .unwrap();
    assert_eq!(params.file_path, "src/a.rs");
    assert_eq!(params.line, 3);
    assert_eq!(params.character, 7);
}

#[test]
fn search_params_parse_optional_mode_top_k_and_budget() {
    let params: SearchParams = serde_json::from_str(r#"{"path":"/r","query":"unicorn"}"#).unwrap();
    assert_eq!(params.mode, None);
    assert_eq!(params.top_k, None);
    assert_eq!(params.token_budget, None);

    let full: SearchParams = serde_json::from_str(
        r#"{"path":"/r","query":"u","mode":"keyword","top_k":5,"token_budget":600}"#,
    )
    .unwrap();
    assert_eq!(full.mode, Some(SearchMode::Keyword));
    assert_eq!(full.top_k, Some(5));
    assert_eq!(full.token_budget, Some(600));
}

#[test]
fn search_hit_omits_null_symbol_key() {
    let hit = SearchHit {
        file: "src/a.rs".into(),
        symbol: None,
        start_line: 1,
        end_line: 2,
        score: 0.5,
        snippet: "fn f()".into(),
    };
    let value: Value = serde_json::to_value(&hit).unwrap();
    assert!(value.get("symbol").is_none());
    round_trip(&hit);
}

/// 防回归：输出 JSON 的字段名必须是 ARCHITECTURE §4 契约表格的蛇形形态。
#[test]
fn output_json_uses_snake_case_keys() {
    let mount = serde_json::to_string(&MountReport {
        status: MountStatus::Mounted,
        progress: MountProgressInfo::default(),
        mounted: true,
        path: "/r".into(),
        files: 1,
        symbols: 2,
        elapsed_ms: 3,
        mem_est_mb: 4.0,
        vector: false,
        skipped_binary: 0,
        skipped_oversize: 0,
        skipped_unsupported: 0,
        vector_degraded: false,
        vector_degraded_reason: String::new(),
        provenance: sample_provenance(),
    })
    .unwrap();
    assert!(mount.contains("\"elapsed_ms\":3"));
    assert!(mount.contains("\"mem_est_mb\":4.0"));

    let unmount = serde_json::to_string(&UnmountReport {
        unmounted: true,
        killed_lsps: 1,
    })
    .unwrap();
    assert!(unmount.contains("\"killed_lsps\":1"));

    let hit = serde_json::to_string(&SearchHit {
        file: "src/a.rs".into(),
        symbol: None,
        start_line: 1,
        end_line: 2,
        score: 0.5,
        snippet: "s".into(),
    })
    .unwrap();
    assert!(hit.contains("\"start_line\":1"));
    assert!(hit.contains("\"end_line\":2"));

    let outline = serde_json::to_string(&OutlineEntry {
        kind: "fn".into(),
        name: "f".into(),
        start_line: 1,
        end_line: 2,
        sig: "fn f()".into(),
    })
    .unwrap();
    assert!(outline.contains("\"start_line\":1"));

    let sync = serde_json::to_string(&SyncReport {
        added: 1,
        modified: 2,
        removed: 3,
        files: 4,
        elapsed_ms: 5,
        files_read: 4,
        files_hashed: 4,
        files_parsed: 3,
        files_written: 3,
        failed: 0,
        failed_files: Vec::new(),
        failed_files_truncated: false,
    })
    .unwrap();
    assert!(sync.contains("\"elapsed_ms\":5"));
}

#[test]
fn all_output_dtos_round_trip() {
    round_trip(&UnmountReport {
        unmounted: true,
        killed_lsps: 2,
    });
    round_trip(&SyncReport {
        added: 1,
        modified: 2,
        removed: 3,
        files: 4,
        elapsed_ms: 5,
        files_read: 4,
        files_hashed: 4,
        files_parsed: 3,
        files_written: 3,
        failed: 0,
        failed_files: Vec::new(),
        failed_files_truncated: false,
    });
    round_trip(&ProjectsReport {
        mounting: Vec::new(),
        projects: vec![ProjectInfo {
            path: "/r".into(),
            files: 1,
            symbols: 2,
            lsps: vec!["rust-analyzer".into()],
            vector: true,
            vector_degraded: false,
            vector_degraded_reason: String::new(),
            git_detected: false,
            head: String::new(),
            branch: String::new(),
            dirty_tracked: 0,
            untracked: 0,
            linked_worktree: false,
            dirty: false,
            dirty_counts_known: false,
            git_reason: String::new(),
            content_fingerprint: String::new(),
            fingerprint_scope: "indexed_files".into(),
        }],
    });
    round_trip(&SearchResult {
        results: "# search hits=1 truncated_hits=0 tokens≈1/budget=1200".into(),
        mode: SearchMode::Hybrid,
        elapsed_ms: 9,
        degraded: false,
        degraded_reason: String::new(),
        total_candidates: 12,
        truncated_snippets: 0,
        next_offset: None,
    });
    round_trip(&FileOutline {
        file: "src/a.rs".into(),
        symbols: vec![OutlineEntry {
            kind: "fn".into(),
            name: "f".into(),
            start_line: 1,
            end_line: 2,
            sig: "fn f()".into(),
        }],
    });
    round_trip(&SymbolCode {
        file: "src/a.rs".into(),
        name: "f".into(),
        start_line: 1,
        end_line: 2,
        code: "fn f() {}".into(),
        truncated: false,
        original_bytes: 9,
        next_offset: None,
    });
    round_trip(&LocationsReport {
        locations: vec![Location {
            file: "src/a.rs".into(),
            line: 1,
            character: 0,
        }],
    });
    round_trip(&HoverReport {
        contents: serde_json::json!({"type": "markdown", "value": "x"}),
    });
}
