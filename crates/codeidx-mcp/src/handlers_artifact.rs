//! inspect_artifact 处理器与 compact 渲染。
//!
//! 不依赖 ProjectManager：产物与候选树都直接按路径只读访问。
//! compact 首行 `# inspect_artifact key=value ...`，字符串值用 JSON 引号；
//! 其后候选逐行 TSV（match\tdirty\thead前12\tpath），最后 `note\t...` 行。
//! dirty 列：1 有改动、0 干净、? 未知（git status 失败，不代表干净）。

use std::fmt::Write as _;
use std::path::Path;

use serde_json::Value;

use crate::output::tsv_cell;
use codeidx_protocol::tools::{ArtifactCandidate, ArtifactReport, InspectArtifactParams};

/// 候选 dirty 列：无 git 或 status 失败时输出 "?"，避免把未知渲染成 0（干净）。
fn dirty_cell(candidate: &ArtifactCandidate) -> &'static str {
    match (candidate.dirty_counts_known, candidate.dirty) {
        (false, _) => "?",
        (true, true) => "1",
        (true, false) => "0",
    }
}
use codeidx_protocol::{ToolError, ToolPayload};

use crate::handlers::parse_args;
use crate::output::OutputFormat;

/// inspect_artifact：只读解析产物 + 候选树 HEAD 比对。
pub fn inspect_artifact(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: InspectArtifactParams = parse_args(args)?;
    let candidates = params.candidates.unwrap_or_default();
    let report =
        codeidx_project::artifact::inspect_artifact(Path::new(&params.artifact_path), &candidates)
            .map_err(ToolError::new)?;
    Ok(format.render(&report, || compact(&report)))
}

/// 截取前 n 个字符（哈希为 ASCII，按字符截取即可安全处理异常输入）。
fn prefix(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

fn json_str(text: &str) -> String {
    serde_json::to_string(text).expect("string serializes")
}

pub(crate) fn compact(report: &ArtifactReport) -> String {
    let info = &report.go_buildinfo;
    let mut out = format!(
        "# inspect_artifact format={} size={} sha256={} go={} go_version={} \
         vcs_revision={} vcs_modified={} matched_tree={}\n",
        report.format,
        report.size,
        prefix(&report.sha256, 16),
        u8::from(info.found),
        json_str(&info.go_version),
        json_str(&prefix(&info.vcs_revision, 12)),
        json_str(&info.vcs_modified),
        json_str(&report.matched_tree),
    );
    for candidate in &report.candidates {
        writeln!(
            out,
            "{}\t{}\t{}\t{}",
            candidate.r#match,
            dirty_cell(candidate),
            prefix(&candidate.head, 12),
            tsv_cell(&candidate.path),
        )
        .expect("writing to String is infallible");
    }
    for note in &report.notes {
        writeln!(out, "note\t{}", tsv_cell(note)).expect("writing to String is infallible");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeidx_protocol::tools::{ArtifactCandidate, GoBuildInfo};

    #[test]
    fn compact_header_candidates_and_notes() {
        let report = ArtifactReport {
            artifact_path: "/a".into(),
            size: 42,
            sha256: "0123456789abcdef0123".into(),
            format: "elf".into(),
            go_buildinfo: GoBuildInfo {
                found: true,
                go_version: "go1.26.10".into(),
                vcs_revision: "a2e28b4283c887ed676cfd81fdb8ab17306d2d82".into(),
                vcs_modified: "false".into(),
                ..GoBuildInfo::default()
            },
            matched_tree: "/t/base".into(),
            candidates: vec![ArtifactCandidate {
                path: "/t/ba\tse".into(),
                git_detected: true,
                head: "a2e28b4283c887ed676cfd81fdb8ab17306d2d82".into(),
                dirty: true,
                dirty_counts_known: true,
                git_reason: String::new(),
                r#match: "head".into(),
            }],
            notes: vec!["line1\nline2".into()],
        };
        let text = compact(&report);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(
            lines[0],
            "# inspect_artifact format=elf size=42 sha256=0123456789abcdef go=1 \
             go_version=\"go1.26.10\" vcs_revision=\"a2e28b4283c8\" vcs_modified=\"false\" \
             matched_tree=\"/t/base\""
        );
        assert_eq!(lines[1], "head\t1\ta2e28b4283c8\t/t/ba\\tse");
        assert_eq!(lines[2], "note\tline1\\nline2");
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn handler_rejects_missing_artifact_as_tool_error() {
        let args = serde_json::json!({"artifact_path": "/nonexistent/codeidx-artifact"});
        let Err(err) = inspect_artifact(&args) else {
            panic!("missing file is an error");
        };
        assert!(
            err.message.contains("cannot read artifact"),
            "{}",
            err.message
        );
    }
}
