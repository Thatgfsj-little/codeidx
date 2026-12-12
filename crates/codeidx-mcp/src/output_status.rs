//! Compact text rendering for project reports and LSP point locations.
//!
//! Header string values use JSON quoting. TSV text cells escape backslash,
//! tab, CR and LF as \\, \t, \r and \n; the lsps cell is a compact JSON array.

use std::fmt::Write as _;

use crate::output::tsv_cell;
use codeidx_lsp::Location;
use codeidx_protocol::tools::{
    MountReport, MountStatus, ProjectsReport, SyncReport, TreeProvenance, UnmountReport,
};

/// 指纹在 compact 正文只显示前 16 位（正文不膨胀；完整值走 format:"json"）。
const FINGERPRINT_PREFIX: usize = 16;

/// mount 的第二行：溯源摘要。指纹截断到 16 位并加省略号，
/// reason 用 JSON 引号（可能含空格 / 换行）。
fn provenance_line(prov: &TreeProvenance) -> String {
    let reason = serde_json::to_string(&prov.git.reason).expect("reason serializes");
    let fingerprint: String = prov
        .content_fingerprint
        .chars()
        .take(FINGERPRINT_PREFIX)
        .collect();
    let ellipsis = if prov.content_fingerprint.chars().count() > FINGERPRINT_PREFIX {
        "…"
    } else {
        ""
    };
    format!(
        "# provenance git={} head={} branch={} dirty_tracked={} untracked={} \
         dirty_known={} linked_worktree={} fingerprint={fingerprint}{ellipsis} files={} \
         scope={} reason={reason}\n",
        u8::from(prov.git.detected),
        prov.git.head,
        prov.git.branch,
        prov.git.dirty_tracked,
        prov.git.untracked,
        u8::from(prov.git.dirty_counts_known),
        u8::from(prov.git.linked_worktree),
        prov.fingerprint_files,
        prov.fingerprint_scope,
    )
}

pub(crate) fn mount(report: &MountReport) -> String {
    let path = serde_json::to_string(&report.path).expect("path serializes");
    // 进行中：只给状态与进度，不输出会被误读为"最终结果"的零值字段。
    if report.status == MountStatus::Mounting {
        let p = &report.progress;
        let eta = if p.estimated_remaining_ms > 0 {
            format!(" eta_ms={}", p.estimated_remaining_ms)
        } else {
            String::new()
        };
        return format!(
            "# mount_project status=mounting mounted=0 path={path} phase={} \
             files_total={} files_parsed={} files_indexed={} elapsed_ms={}{eta} \
             retry_after_ms={}\n\
             # 索引仍在后台构建，这不是失败。请在 retry_after_ms 之后用同一 path 再次调用 \
             mount_project 继续等待（不会重复构建）；查询工具要等 status=mounted 才可用。\n",
            p.phase,
            p.files_total,
            p.files_parsed,
            p.files_indexed,
            report.elapsed_ms,
            p.retry_after_ms,
        );
    }
    let reason = serde_json::to_string(&report.vector_degraded_reason).expect("reason serializes");
    let provenance = provenance_line(&report.provenance);
    format!(
        "# mount_project status=mounted mounted={} path={path} files={} symbols={} elapsed_ms={} mem_est_mb={} \
         vector={} skipped_binary={} skipped_oversize={} skipped_unsupported={} \
         vector_degraded={} vector_degraded_reason={reason}\n{provenance}",
        u8::from(report.mounted),
        report.files,
        report.symbols,
        report.elapsed_ms,
        report.mem_est_mb,
        u8::from(report.vector),
        report.skipped_binary,
        report.skipped_oversize,
        report.skipped_unsupported,
        u8::from(report.vector_degraded),
    )
}

pub(crate) fn unmount(report: &UnmountReport) -> String {
    format!(
        "# unmount_project unmounted={} killed_lsps={}\n",
        u8::from(report.unmounted),
        report.killed_lsps,
    )
}

pub(crate) fn projects(report: &ProjectsReport) -> String {
    let mut out = format!(
        "# list_mounted_projects projects={} mounting={}\n",
        report.projects.len(),
        report.mounting.len()
    );
    for project in &report.projects {
        let lsps = serde_json::to_string(&project.lsps).expect("LSP names serialize");
        // 追加溯源列：git / head / branch / dirty_tracked / untracked /
        // linked_worktree / dirty / dirty_known / reason /
        // fingerprint（前 16 位，完整值走 JSON）/ scope。
        // dirty_known=0 时 dirty 与两个计数均表示"未知"，不是"干净"。
        let fingerprint: String = project
            .content_fingerprint
            .chars()
            .take(FINGERPRINT_PREFIX)
            .collect();
        writeln!(
            out,
            "{}\t{}\t{}\t{}\t{}\t{}\t{lsps}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{fingerprint}\t{}",
            tsv_cell(&project.path),
            project.files,
            project.symbols,
            u8::from(project.vector),
            u8::from(project.vector_degraded),
            tsv_cell(&project.vector_degraded_reason),
            u8::from(project.git_detected),
            project.head,
            tsv_cell(&project.branch),
            project.dirty_tracked,
            project.untracked,
            u8::from(project.linked_worktree),
            u8::from(project.dirty),
            u8::from(project.dirty_counts_known),
            tsv_cell(&project.git_reason),
            tsv_cell(&project.fingerprint_scope),
        )
        .expect("writing to String is infallible");
    }
    // 进行中的挂载单独成段：这些项目尚不可查询，只报进度，首列为 ~ 以示区分。
    for m in &report.mounting {
        writeln!(
            out,
            "~\t{}\tmounting\tphase={}\tindexed={}/{}\tparsed={}\telapsed_ms={}\teta_ms={}",
            tsv_cell(&m.path),
            m.phase,
            m.files_indexed,
            m.files_total,
            m.files_parsed,
            m.elapsed_ms,
            m.estimated_remaining_ms,
        )
        .expect("writing to String is infallible");
    }
    out
}

pub(crate) fn sync(report: &SyncReport) -> String {
    let mut out = format!(
        "# sync_project added={} modified={} removed={} files={} elapsed_ms={} \
         files_read={} files_hashed={} files_parsed={} files_written={} \
         failed={} failed_files={} failed_files_truncated={}\n",
        report.added,
        report.modified,
        report.removed,
        report.files,
        report.elapsed_ms,
        report.files_read,
        report.files_hashed,
        report.files_parsed,
        report.files_written,
        report.failed,
        report.failed_files.len(),
        u8::from(report.failed_files_truncated),
    );
    if !report.failed_files.is_empty() {
        for file in &report.failed_files {
            writeln!(out, "{}", tsv_cell(file)).expect("writing to String is infallible");
        }
    }
    out
}

/// The bridge exposes start points (1-based lines, 0-based UTF-16 columns).
pub(crate) fn locations(tool_name: &str, locations: &[Location]) -> String {
    let mut out = format!("# {tool_name} locations={}\n", locations.len());
    for location in locations {
        writeln!(
            out,
            "{}:{}:{}",
            tsv_cell(&location.file),
            location.line,
            location.character,
        )
        .expect("writing to String is infallible");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeidx_protocol::tools::{GitProvenance, MountProgressInfo, MountStatus};

    #[test]
    fn compact_sync_keeps_truncation_and_escapes_paths() {
        let report = SyncReport {
            added: 1,
            modified: 2,
            removed: 3,
            files: 4,
            elapsed_ms: 5,
            files_read: 24,
            files_hashed: 7,
            files_parsed: 6,
            files_written: 3,
            failed: 21,
            failed_files: (0..20).map(|i| format!("dir\\src\t{i}\r\n.rs")).collect(),
            failed_files_truncated: true,
        };
        let result = sync(&report);
        let lines: Vec<_> = result.lines().collect();
        assert!(lines[0].contains("files_read=24 files_hashed=7 files_parsed=6 files_written=3"));
        assert!(lines[0].ends_with("failed=21 failed_files=20 failed_files_truncated=1"));
        assert_eq!(lines.len(), 21);
        assert_eq!(lines[1], r"dir\\src\t0\r\n.rs");
        assert_eq!(lines[20], r"dir\\src\t19\r\n.rs");
    }

    #[test]
    fn compact_mount_reports_skips_and_degradation() {
        let report = MountReport {
            status: MountStatus::Mounted,
            progress: MountProgressInfo::default(),
            mounted: true,
            path: "/test repo".into(),
            files: 3,
            symbols: 4,
            elapsed_ms: 5,
            mem_est_mb: 0.25,
            vector: false,
            skipped_binary: 6,
            skipped_oversize: 7,
            skipped_unsupported: 8,
            vector_degraded: true,
            vector_degraded_reason: "model init failed:\nno model".into(),
            provenance: TreeProvenance {
                git: GitProvenance {
                    detected: true,
                    head: "c".repeat(40),
                    branch: "main".into(),
                    dirty_tracked: 2,
                    untracked: 1,
                    linked_worktree: true,
                    common_dir: "/repo/.git".into(),
                    dirty_counts_known: true,
                    reason: String::new(),
                },
                content_fingerprint: "0123456789abcdef".repeat(4),
                fingerprint_files: 3,
                fingerprint_scope: "indexed_files".into(),
            },
        };
        let head = "c".repeat(40);
        assert_eq!(
            mount(&report),
            format!(
                "# mount_project status=mounted mounted=1 path=\"/test repo\" files=3 symbols=4 elapsed_ms=5 \
                 mem_est_mb=0.25 vector=0 skipped_binary=6 skipped_oversize=7 skipped_unsupported=8 \
                 vector_degraded=1 vector_degraded_reason=\"model init failed:\\nno model\"\n\
                 # provenance git=1 head={head} branch=main dirty_tracked=2 untracked=1 \
                 dirty_known=1 \
                 linked_worktree=1 fingerprint=0123456789abcdef… files=3 scope=indexed_files reason=\"\"\n"
            ),
        );
    }

    /// 非 git 目录：git=0、head 为空、reason 以 JSON 引号原样给出。
    #[test]
    fn compact_mount_provenance_line_for_non_git_tree() {
        let prov = TreeProvenance {
            git: GitProvenance {
                detected: false,
                head: String::new(),
                branch: String::new(),
                dirty_tracked: 0,
                untracked: 0,
                linked_worktree: false,
                common_dir: String::new(),
                dirty_counts_known: false,
                reason: "fatal: not a git repository".into(),
            },
            content_fingerprint: "f".repeat(64),
            fingerprint_files: 9,
            fingerprint_scope: "indexed_files".into(),
        };
        assert_eq!(
            provenance_line(&prov),
            "# provenance git=0 head= branch= dirty_tracked=0 untracked=0 dirty_known=0 \
             linked_worktree=0 \
             fingerprint=ffffffffffffffff… files=9 scope=indexed_files \
             reason=\"fatal: not a git repository\"\n"
        );
    }

    /// list TSV 追加 git / head / dirty / fingerprint(16) 四列。
    #[test]
    fn compact_projects_appends_provenance_columns() {
        let report = ProjectsReport {
            mounting: Vec::new(),
            projects: vec![codeidx_protocol::tools::ProjectInfo {
                path: "/r".into(),
                files: 1,
                symbols: 2,
                lsps: Vec::new(),
                vector: false,
                vector_degraded: false,
                vector_degraded_reason: String::new(),
                git_detected: true,
                head: "d".repeat(40),
                branch: "feat\tx".into(),
                dirty_tracked: 2,
                untracked: 3,
                linked_worktree: true,
                dirty: true,
                dirty_counts_known: true,
                git_reason: "detached HEAD".into(),
                content_fingerprint: "e".repeat(64),
                fingerprint_scope: "indexed_files".into(),
            }],
        };
        let text = projects(&report);
        let row = text.lines().nth(1).expect("one row");
        let cells: Vec<_> = row.split('\t').collect();
        assert_eq!(cells.len(), 18, "row: {row}");
        assert_eq!(cells[7], "1", "git_detected");
        assert_eq!(cells[8], "d".repeat(40), "head");
        assert_eq!(cells[9], "feat\\tx", "branch is TSV-escaped");
        assert_eq!(cells[10], "2", "dirty_tracked");
        assert_eq!(cells[11], "3", "untracked");
        assert_eq!(cells[12], "1", "linked_worktree");
        assert_eq!(cells[13], "1", "dirty");
        assert_eq!(cells[14], "1", "dirty_known");
        assert_eq!(cells[15], "detached HEAD", "git_reason");
        assert_eq!(cells[16], "e".repeat(16), "fingerprint prefix");
        assert_eq!(cells[17], "indexed_files", "scope");
    }

    #[test]
    fn compact_locations_keep_tabs_out_of_paths() {
        let location = Location {
            file: "src/a\tb.rs".into(),
            line: 7,
            character: 0,
        };
        assert_eq!(
            locations("lsp_definition", &[location]),
            "# lsp_definition locations=1\nsrc/a\\tb.rs:7:0\n",
        );
        assert_eq!(
            locations("lsp_references", &[]),
            "# lsp_references locations=0\n",
        );
    }
}
