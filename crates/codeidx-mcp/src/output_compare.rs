//! Compact text rendering for compare_trees report.
//!
//! 第二行给出双方指纹、git HEAD / dirty 与对比范围，使 compact 与 JSON
//! 结论一致：只看 compact 也能知道"比的是什么、各自是哪个版本"。
//! 路径经 `tsv_cell` 转义，含制表或换行的文件名不会破坏行与列结构。

use std::fmt::Write as _;

use codeidx_protocol::tools::{CompareTreesReport, GitProvenance};

use crate::output::tsv_cell;

/// 指纹在 compact 中只显示前 16 位，完整值走 JSON。
const FINGERPRINT_PREFIX: usize = 16;

fn short(text: &str) -> String {
    text.chars().take(FINGERPRINT_PREFIX).collect()
}

/// dirty 三态：1 有改动、0 干净、? 未知（无 git 或 git status 失败）。
fn dirty_flag(git: &GitProvenance) -> &'static str {
    if !git.detected || !git.dirty_counts_known {
        "?"
    } else if git.dirty_tracked + git.untracked > 0 {
        "1"
    } else {
        "0"
    }
}

pub(crate) fn compare(report: &CompareTreesReport) -> String {
    // 首行：# compare_trees identical=0|1 same=N differ=N only_a=N only_b=N truncated=0|1
    let mut out = format!(
        "# compare_trees identical={} same={} differ={} only_a={} only_b={} truncated={}\n",
        u8::from(report.identical),
        report.same_total,
        report.differ_total,
        report.only_a_total,
        report.only_b_total,
        u8::from(report.truncated),
    );
    // 第二行：双方身份与对比范围。
    writeln!(
        out,
        "# scope={} a_fingerprint={}… a_head={} a_dirty={} \
         b_fingerprint={}… b_head={} b_dirty={}",
        report.scope,
        short(&report.fingerprint_a),
        if report.git_a.head.is_empty() {
            "-"
        } else {
            &report.git_a.head
        },
        dirty_flag(&report.git_a),
        short(&report.fingerprint_b),
        if report.git_b.head.is_empty() {
            "-"
        } else {
            &report.git_b.head
        },
        dirty_flag(&report.git_b),
    )
    .expect("writing to String is infallible");
    if !report.snapshot_consistent {
        writeln!(
            out,
            "# snapshot_consistent=0 snapshot_note={}",
            serde_json::to_string(&report.snapshot_note).expect("snapshot note serializes"),
        )
        .expect("writing to String is infallible");
    }
    // 数据行：每行 <D|A|B>\t<path>（路径已转义）。
    for (tag, paths) in [
        ("A", &report.only_a),
        ("B", &report.only_b),
        ("D", &report.differ),
    ] {
        for path in paths {
            writeln!(out, "{tag}\t{}", tsv_cell(path)).expect("writing to String is infallible");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeidx_protocol::tools::GitProvenance;

    fn zero_git() -> GitProvenance {
        GitProvenance {
            detected: false,
            head: String::new(),
            branch: String::new(),
            dirty_tracked: 0,
            untracked: 0,
            linked_worktree: false,
            common_dir: String::new(),
            dirty_counts_known: false,
            reason: "test".into(),
        }
    }

    #[test]
    fn compact_compare_separates_classes() {
        let report = CompareTreesReport {
            path_a: "/a".into(),
            path_b: "/b".into(),
            identical: false,
            fingerprint_a: "a".repeat(64),
            fingerprint_b: "b".repeat(64),
            only_a: vec!["only_a1.rs".into(), "weird\nname.rs".into()],
            only_b: vec!["only_b.rs".into()],
            differ: vec!["change.rs".into()],
            only_a_total: 2,
            only_b_total: 1,
            differ_total: 1,
            same_total: 10,
            truncated: false,
            max_items: 20,
            scope: "indexed_files".into(),
            snapshot_consistent: true,
            snapshot_note: String::new(),
            git_a: zero_git(),
            git_b: zero_git(),
        };
        let text = compare(&report);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(
            lines[0],
            "# compare_trees identical=0 same=10 differ=1 only_a=2 only_b=1 truncated=0"
        );
        // 第二行：双方身份与范围；无 git 时 head="-"、dirty="?"（未知，不是干净）。
        assert_eq!(
            lines[1],
            format!(
                "# scope=indexed_files a_fingerprint={}… a_head=- a_dirty=? \
                 b_fingerprint={}… b_head=- b_dirty=?",
                "a".repeat(16),
                "b".repeat(16)
            )
        );
        assert_eq!(lines[2], "A\tonly_a1.rs");
        // 文件名中的换行必须转义，一个差异恰好占一行。
        assert_eq!(lines[3], "A\tweird\\nname.rs");
        assert_eq!(lines[4], "B\tonly_b.rs");
        assert_eq!(lines[5], "D\tchange.rs");
        assert_eq!(lines.len(), 6);
    }

    /// git status 失败（detected=true 但计数未知）时 dirty 必须渲染为 "?"。
    #[test]
    fn compact_compare_reports_inconsistent_snapshot() {
        let report = CompareTreesReport {
            path_a: "/a".into(),
            path_b: "/b".into(),
            identical: true,
            fingerprint_a: String::new(),
            fingerprint_b: String::new(),
            only_a: vec![],
            only_b: vec![],
            differ: vec![],
            only_a_total: 0,
            only_b_total: 0,
            differ_total: 0,
            same_total: 0,
            truncated: false,
            max_items: 20,
            scope: "indexed_files".into(),
            snapshot_consistent: false,
            snapshot_note: "changed\twhile\nreading".into(),
            git_a: zero_git(),
            git_b: zero_git(),
        };
        let text = compare(&report);
        assert!(
            text.contains("# snapshot_consistent=0 snapshot_note=\"changed\\twhile\\nreading\""),
            "{text:?}"
        );
        assert_eq!(
            text.lines().count(),
            3,
            "warning is escaped to exactly one row"
        );
    }

    #[test]
    fn compact_compare_unknown_dirty_is_not_clean() {
        let mut git = zero_git();
        git.detected = true;
        git.head = "c".repeat(40);
        git.dirty_counts_known = false;
        git.reason = "git status unavailable".into();
        assert_eq!(dirty_flag(&git), "?");
        git.dirty_counts_known = true;
        assert_eq!(dirty_flag(&git), "0");
        git.untracked = 1;
        assert_eq!(dirty_flag(&git), "1");
    }
}
