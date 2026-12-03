#!/usr/bin/env python3
"""变异验证：每个变异单独落盘，要求指定回归失败，finally 恢复原文件。"""
import pathlib, subprocess, json
ROOT = pathlib.Path(__file__).resolve().parents[1]
mutations = [
    ("R1-head-object", "crates/codeidx-project/src/provenance.rs", [('&["rev-parse", "--verify", "HEAD^{commit}"]', '&["rev-parse", "HEAD"]')], "codeidx-project", "missing_head_commit_is_not_detected"),
    ("R2-assume", "crates/codeidx-project/src/provenance.rs", [("Ok(count) => {", "Ok(count) if count == 0 => {") , ("Ok(0) => {}", "Ok(_) => {}")], "codeidx-project", "assume_unchanged_makes_dirty_state_unknown"),
    ("R2-skip", "crates/codeidx-project/src/provenance.rs", [("Ok(count) => {", "Ok(count) if count == 0 => {") , ("Ok(0) => {}", "Ok(_) => {}")], "codeidx-project", "skip_worktree_makes_dirty_state_unknown"),
    ("R3-scan-cap", "crates/codeidx-project/src/artifact.rs", [("if metadata_size > MAX_ARTIFACT_SCAN_BYTES {", "if false && metadata_size > MAX_ARTIFACT_SCAN_BYTES {")], "codeidx-project", "scan_rejects_oversized_metadata_without_reading"),
    ("R4-risk-note", "crates/codeidx-project/src/artifact.rs", [("if !matches.is_empty() {", "if false && !matches.is_empty() {")], "codeidx-project", "real_go_binary_matches_baseline_tree"),
    ("R4-revision", "crates/codeidx-project/src/artifact_buildinfo.rs", [("if revisions.len() > 1 || revisions.iter().any(|revision| !valid_revision(revision)) {", "if false && (revisions.len() > 1 || revisions.iter().any(|revision| !valid_revision(revision))) {")], "codeidx-project", "invalid_or_extended_vcs_revision_is_ignored"),
    ("empty-candidate", "crates/codeidx-project/src/provenance.rs", [("if root.as_os_str().is_empty() {", "if false && root.as_os_str().is_empty() {")], "codeidx-project", "empty_git_path_is_not_the_process_directory"),
    ("sync-no-git", "crates/codeidx-project/src/sync.rs", [("started, |_| true, &Default::default()", "started, |_| false, &Default::default()")], "codeidx-project", "manual_sync_rehashes_without_git"),
    ("snapshot-compact", "crates/codeidx-mcp/src/output_compare.rs", [("if !report.snapshot_consistent {", "if false && !report.snapshot_consistent {")], "codeidx-mcp", "compact_compare_reports_inconsistent_snapshot"),
    ("stream-identity", "crates/codeidx-project/src/artifact.rs", [("window.extend_from_slice(&bytes[..want]);", "window.extend_from_slice(&vec![0; want]);")], "codeidx-project", "buildinfo_window_is_captured_from_the_hashed_stream"),
    ("scope", "crates/codeidx-project/src/provenance.rs", [('pub const FINGERPRINT_SCOPE: &str = "indexed_files";', 'pub const FINGERPRINT_SCOPE: &str = "whole_tree";')], "codeidx-project", "fingerprint_scope_excludes_unindexed_resources"),
    ("novcs-guess", "crates/codeidx-project/src/artifact.rs", [('let matched_tree = matches.first().cloned().unwrap_or_default();', 'let matched_tree = matches.first().cloned().or_else(|| candidates.first().cloned()).unwrap_or_default();')], "codeidx-project", "real_novcs_binary_never_guesses_a_match"),
    ("git-locale", "crates/codeidx-project/src/provenance.rs", [('.env("LC_ALL", "C")', '.env("LC_ALL", "zh_CN.UTF-8")')], "codeidx-project", "git_command_fixes_locale_and_disables_optional_locks"),
    ("git-locks", "crates/codeidx-project/src/provenance.rs", [('.arg("--no-optional-locks")', '.arg("--no-pager")')], "codeidx-project", "git_command_fixes_locale_and_disables_optional_locks"),
    ("dto-zero", "crates/codeidx-protocol/src/compare_dto.rs", [("    pub snapshot_note: String,", '    #[serde(skip_serializing_if = "String::is_empty")]\n    pub snapshot_note: String,')], "codeidx-protocol", "compare_report_hardcoded_fields_always_present"),
    ("tsv", "crates/codeidx-mcp/src/output.rs", [("    if !text.contains(", "    if true || !text.contains(")], "codeidx-mcp", "tsv_cell_escapes_all_record_and_cell_separators"),
]
mutations.extend([
    ("git-environment", "crates/codeidx-project/src/provenance.rs", [("command.env_remove(variable);", "let _ = variable;")], "codeidx-project", "git_command_fixes_locale_and_disables_optional_locks"),
    ("documentation", "README.md", [("buildinfo 是二进制自报信息，可以被篡改，它不是签名", "buildinfo 是不可伪造的签名证明")], "codeidx-project", "readme_preserves_provenance_boundaries"),
    ("fsmonitor-hook", "crates/codeidx-project/src/provenance.rs", [('.arg("core.fsmonitor=false")', '.arg("core.untrackedCache=false")')], "codeidx-project", "provenance_does_not_run_candidate_fsmonitor_hook"),
    ("lazy-fetch", "crates/codeidx-project/src/provenance.rs", [('.env("GIT_NO_LAZY_FETCH", "1")', '.env("GIT_NO_LAZY_FETCH", "0")')], "codeidx-project", "git_command_fixes_locale_and_disables_optional_locks"),
    ("artifact-exec", "crates/codeidx-project/src/artifact.rs", [("    let scanned = scan(&mut file, metadata.len()).map_err(open_error)?;", "    let _ = std::process::Command::new(artifact_path).status();\n    let scanned = scan(&mut file, metadata.len()).map_err(open_error)?;")], "codeidx-project", "artifact_is_read_without_executing_it"),
])
results = []
for name, rel, changes, package, test in mutations:
    file = ROOT / rel
    original = file.read_text()
    mutated = original
    for old, new in changes:
        if mutated.count(old) != 1:
            raise SystemExit(f"{name}: expected unique target {old!r}, got {mutated.count(old)}")
        mutated = mutated.replace(old, new, 1)
    try:
        file.write_text(mutated)
        result = subprocess.run(["cargo", "test", "--offline", "-p", package, test, "--", "--nocapture"], cwd=ROOT, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90)
        output = result.stdout
        killed = result.returncode != 0 and "test result: FAILED" in output and test in output
        details = output[output.find("running 1 test"):][-2600:]
        results.append(dict(mutation=name, test=test, exit=result.returncode, killed=killed, details=details))
        print(json.dumps(results[-1], ensure_ascii=False), flush=True)
        if not killed:
            print(output, flush=True)
            raise SystemExit(f"mutation survived or did not reach assertions: {name}")
    finally:
        file.write_text(original)
(ROOT / "target/provenance-mutations.json").write_text(json.dumps(results, ensure_ascii=False, indent=2))
print(f"ALL {len(results)} MUTANTS KILLED; originals restored", flush=True)
