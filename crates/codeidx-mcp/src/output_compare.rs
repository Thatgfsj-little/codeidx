//! Compact text rendering for compare_trees report.

use codeidx_protocol::tools::CompareTreesReport;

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
    // 数据行：每行 <D|A|B>\t<path>
    for path in &report.only_a {
        out.push_str("A\t");
        out.push_str(path);
        out.push('\n');
    }
    for path in &report.only_b {
        out.push_str("B\t");
        out.push_str(path);
        out.push('\n');
    }
    for path in &report.differ {
        out.push_str("D\t");
        out.push_str(path);
        out.push('\n');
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
            only_a: vec!["only_a1.rs".into(), "only_a2.rs".into()],
            only_b: vec!["only_b.rs".into()],
            differ: vec!["change.rs".into()],
            only_a_total: 2,
            only_b_total: 1,
            differ_total: 1,
            same_total: 10,
            truncated: false,
            max_items: 20,
            scope: "indexed_files".into(),
            git_a: zero_git(),
            git_b: zero_git(),
        };
        let text = compare(&report);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(
            lines[0],
            "# compare_trees identical=0 same=10 differ=1 only_a=2 only_b=1 truncated=0"
        );
        assert_eq!(lines[1], "A\tonly_a1.rs");
        assert_eq!(lines[2], "A\tonly_a2.rs");
        assert_eq!(lines[3], "B\tonly_b.rs");
        assert_eq!(lines[4], "D\tchange.rs");
        assert_eq!(lines.len(), 5);
    }
}
