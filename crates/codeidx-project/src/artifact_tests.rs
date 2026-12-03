//! inspect_artifact 单测：合成字节文件 + 验收夹具里的真实 Go 二进制。
//!
//! 夹具不在仓库内；路径不存在时打印跳过原因并直接返回，不伪造通过。

use std::io::Write as _;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::artifact::{detect_format, inspect_artifact, MAX_ARTIFACT_SCAN_BYTES};
use crate::artifact_buildinfo::BUILDINFO_MAGIC;

/// 验收夹具根目录（只读）。
const ACCEPTANCE: &str = "/home/thatgfsj/AIagent/codeidx-acceptance";
/// 夹具已知值：baseline 树 HEAD（与 go version -m 输出一致）。
const BASELINE_HEAD: &str = "a2e28b4283c887ed676cfd81fdb8ab17306d2d82";
/// 夹具已知值：haiku-longctx-fixed 树 HEAD。
const FIXED_HEAD: &str = "8aac579e1f4ecfa66a31b366f3c799c19202192a";

fn fixture(rel: &str) -> Option<PathBuf> {
    let path = Path::new(ACCEPTANCE).join(rel);
    if path.exists() {
        Some(path)
    } else {
        eprintln!("skip: acceptance fixture missing: {}", path.display());
        None
    }
}

fn tree(name: &str) -> String {
    format!("{ACCEPTANCE}/trees/{name}")
}

/// 进程内唯一临时文件（测试并行时互不覆盖）。
fn temp_file(tag: &str, bytes: &[u8]) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("codeidx-artifact-{}-{tag}.bin", std::process::id()));
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(bytes).unwrap();
    path
}

/// 合成一个新格式 buildinfo 段。
fn synth_segment(modinfo: &str) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&BUILDINFO_MAGIC[..]);
    out.push(8);
    out.push(2);
    out.extend_from_slice(&[0u8; 16]);
    let version = b"go1.26.10";
    out.push(version.len() as u8);
    out.extend_from_slice(version);
    let mut raw = vec![0x30; 16];
    raw.extend_from_slice(modinfo.as_bytes());
    raw.extend_from_slice(&[0x31; 16]);
    let mut len = raw.len();
    while len >= 0x80 {
        out.push((len as u8) | 0x80);
        len >>= 7;
    }
    out.push(len as u8);
    out.extend_from_slice(&raw);
    out
}

/// README 的“能证明/不能证明”必须保留已实现的边界。
#[test]
fn readme_preserves_provenance_boundaries() {
    let readme = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md"));
    let gib = MAX_ARTIFACT_SCAN_BYTES / (1024 * 1024 * 1024);
    assert!(readme.contains(&format!("扫描硬上限为 {gib} GiB")));
    assert!(readme.contains("buildinfo 是二进制自报信息，可以被篡改，它不是签名"));
    assert!(readme.contains("`compare_trees` 比较的是索引快照，本身不重新读取磁盘"));
    assert!(readme.contains("`fingerprint_scope` 恒为 `indexed_files`"));
    assert!(readme.contains("`sha256=\"\"`"));
}

#[test]
fn detects_container_formats_by_magic() {
    assert_eq!(detect_format(b"\x7fELF\x02\x01"), "elf");
    assert_eq!(detect_format(b"MZ\x90\x00"), "pe");
    assert_eq!(detect_format(&[0xcf, 0xfa, 0xed, 0xfe, 7]), "macho");
    assert_eq!(detect_format(&[0xca, 0xfe, 0xba, 0xbe]), "macho");
    assert_eq!(detect_format(b"hello"), "unknown");
    assert_eq!(detect_format(b""), "unknown");
}

/// 魔数恰好跨越 1 MiB 块边界时仍能被流式扫描找到，sha256 与整读一致。
#[test]
fn streaming_scan_finds_magic_across_chunk_boundary() {
    let chunk = 1024 * 1024;
    // 魔数起点 = chunk - 8（16 字节对齐），跨过第一块末尾。
    let start = chunk - 16 + 8;
    let start = start - start % 16;
    assert!(start + BUILDINFO_MAGIC.len() > chunk - 16);
    let mut bytes = vec![0u8; start];
    bytes[..4].copy_from_slice(b"\x7fELF");
    bytes.extend(synth_segment(
        "path\tex.com/m\nmod\tex.com/m\t(devel)\t\nbuild\tvcs=git\nbuild\tvcs.revision=0123456789abcdef0123456789abcdef01234567\nbuild\tvcs.modified=true\n",
    ));
    bytes.extend(vec![0u8; 4096]);
    let path = temp_file("boundary", &bytes);
    let report = inspect_artifact(&path, &[]).unwrap();
    std::fs::remove_file(&path).ok();
    assert_eq!(report.format, "elf");
    assert_eq!(report.size, bytes.len() as u64);
    assert_eq!(report.sha256, format!("{:x}", Sha256::digest(&bytes)));
    assert!(report.go_buildinfo.found);
    assert_eq!(
        report.go_buildinfo.vcs_revision,
        "0123456789abcdef0123456789abcdef01234567"
    );
    assert_eq!(report.go_buildinfo.vcs_modified, "true");
    assert!(report.notes.iter().any(|n| n.contains("vcs.modified=true")));
    assert_eq!(report.matched_tree, "");
}

/// 魔数不在 16 字节对齐位置：视为普通数据，不得解析。
#[test]
fn misaligned_magic_is_ignored() {
    let mut bytes = vec![0u8; 24];
    bytes.extend(synth_segment("build\tvcs.revision=deadbeef\n"));
    let path = temp_file("misaligned", &bytes);
    let report = inspect_artifact(&path, &[]).unwrap();
    std::fs::remove_file(&path).ok();
    assert!(!report.go_buildinfo.found);
    assert_eq!(report.go_buildinfo.vcs_revision, "");
}

/// 文件在 buildinfo 中途被截断：如实报告，不 panic。
#[test]
fn truncated_file_is_safe() {
    let mut bytes = vec![0u8; 32];
    let segment = synth_segment("build\tvcs.revision=deadbeef\n");
    bytes.extend_from_slice(&segment[..36]);
    let path = temp_file("truncated", &bytes);
    let report = inspect_artifact(&path, &[]).unwrap();
    std::fs::remove_file(&path).ok();
    assert_eq!(report.go_buildinfo.vcs_revision, "");
    assert!(!report.notes.is_empty());
}

/// 非 Go 文件与空文件：found=false，回执字段齐全。
#[test]
fn non_go_and_empty_files() {
    for (tag, bytes) in [("plain", &b"hello, world!\n"[..]), ("empty", &b""[..])] {
        let path = temp_file(tag, bytes);
        let report = inspect_artifact(&path, &[]).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(report.format, "unknown");
        assert!(!report.go_buildinfo.found);
        assert_eq!(report.size, bytes.len() as u64);
        assert_eq!(report.sha256, format!("{:x}", Sha256::digest(bytes)));
        assert_eq!(report.matched_tree, "");
    }
}

#[test]
fn missing_artifact_and_too_many_candidates_are_errors() {
    assert!(inspect_artifact(Path::new("/nonexistent/codeidx/artifact"), &[]).is_err());
    let many: Vec<String> = (0..33).map(|i| format!("/tmp/{i}")).collect();
    let err = inspect_artifact(Path::new("/nonexistent"), &many).unwrap_err();
    assert!(err.contains("too many candidates"), "{err}");
}

/// 真实 Go 二进制：vcs_revision 与 go version -m 一致，并按 HEAD 命中 baseline。
#[test]
fn real_go_binary_matches_baseline_tree() {
    let Some(artifact) = fixture("artifacts/new-api") else {
        return;
    };
    let candidates = vec![
        tree("baseline"),
        tree("haiku-longctx"),
        tree("haiku-longctx-fixed"),
        tree("worktree-0328"),
    ];
    let report = inspect_artifact(&artifact, &candidates).unwrap();
    let info = &report.go_buildinfo;
    assert_eq!(report.format, "elf");
    assert!(info.found);
    assert_eq!(info.go_version, "go1.26.10");
    assert_eq!(info.main_path, "github.com/acc/new-api");
    assert_eq!(info.vcs, "git");
    assert_eq!(info.vcs_revision, BASELINE_HEAD);
    assert_eq!(info.vcs_modified, "false");
    assert_eq!(report.matched_tree, tree("baseline"));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("self-reported buildinfo") && note.contains("unsigned")));
    let verdicts: Vec<_> = report
        .candidates
        .iter()
        .map(|c| c.r#match.as_str())
        .collect();
    assert_eq!(verdicts, ["head", "no_git", "none", "head"]);
    // worktree-0328 与 baseline 同 HEAD 但工作区脏：两条提示都必须出现。
    assert!(report
        .notes
        .iter()
        .any(|n| n.starts_with("多个候选 HEAD 命中")));
    assert!(report.notes.iter().any(|n| n.contains("候选工作区 dirty")));
    let bytes = std::fs::read(&artifact).unwrap();
    assert_eq!(report.sha256, format!("{:x}", Sha256::digest(&bytes)));
}

#[test]
fn real_fixed_and_dirty_binaries() {
    let (Some(fixed), Some(dirty)) = (
        fixture("artifacts/new-api-fixed"),
        fixture("artifacts/new-api-dirty"),
    ) else {
        return;
    };
    let candidates = vec![tree("baseline"), tree("haiku-longctx-fixed")];
    let report = inspect_artifact(&fixed, &candidates).unwrap();
    assert_eq!(report.go_buildinfo.vcs_revision, FIXED_HEAD);
    assert_eq!(report.matched_tree, tree("haiku-longctx-fixed"));
    let report = inspect_artifact(&dirty, &candidates).unwrap();
    assert_eq!(report.go_buildinfo.vcs_revision, BASELINE_HEAD);
    assert_eq!(report.go_buildinfo.vcs_modified, "true");
    assert_eq!(report.matched_tree, tree("baseline"));
    assert!(report.notes.iter().any(|n| n.contains("vcs.modified=true")));
}

/// -buildvcs=false 的产物：buildinfo 在但无 revision，matched_tree 必须为空。
#[test]
fn real_novcs_binary_never_guesses_a_match() {
    let Some(artifact) = fixture("artifacts/new-api-novcs") else {
        return;
    };
    let report = inspect_artifact(&artifact, &[tree("baseline")]).unwrap();
    assert!(report.go_buildinfo.found);
    assert_eq!(report.go_buildinfo.main_version, "(devel)");
    assert_eq!(report.go_buildinfo.vcs_revision, "");
    assert_eq!(report.go_buildinfo.vcs_modified, "");
    assert_eq!(report.matched_tree, "");
    assert_eq!(report.candidates[0].r#match, "none");
    assert!(!report
        .notes
        .iter()
        .any(|note| note.contains("self-reported buildinfo")));
    assert!(report.notes.iter().any(|n| n.contains("未嵌入 vcs 信息")));
}

#[test]
fn oversized_sparse_artifact_skips_hash_and_buildinfo() {
    let path = std::env::temp_dir().join(format!("codeidx-large-{}", std::process::id()));
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(MAX_ARTIFACT_SCAN_BYTES + 1).unwrap();
    let report = inspect_artifact(&path, &[]).unwrap();
    std::fs::remove_file(&path).ok();
    assert_eq!(report.size, MAX_ARTIFACT_SCAN_BYTES + 1);
    assert_eq!(report.format, "unknown");
    assert_eq!(report.sha256, "");
    assert!(!report.go_buildinfo.found);
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("artifact exceeds") && note.contains("sha256 skipped")));
}

#[cfg(unix)]
#[test]
fn artifact_is_read_without_executing_it() {
    use std::os::unix::fs::PermissionsExt;
    let marker = std::env::temp_dir().join(format!("codeidx-noexec-{}", std::process::id()));
    let source = format!("#!/bin/sh\nprintf executed > '{}'\n", marker.display());
    let path = temp_file("noexec", source.as_bytes());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let report = inspect_artifact(&path, &[]).unwrap();
    let executed = marker.exists();
    std::fs::remove_file(&path).ok();
    std::fs::remove_file(&marker).ok();
    assert!(!executed, "被检产物不能被执行");
    assert!(!report.go_buildinfo.found);
}

#[test]
fn real_plain_file_is_not_go() {
    let Some(artifact) = fixture("artifacts/plain.bin") else {
        return;
    };
    let report = inspect_artifact(&artifact, &[]).unwrap();
    assert_eq!(report.format, "unknown");
    assert!(!report.go_buildinfo.found);
    assert_eq!(report.matched_tree, "");
}
