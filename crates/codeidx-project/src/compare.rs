//! compare_trees 引擎：两棵已挂载树的已索引文件对比。
//!
//! 判等依据只有 (相对路径, blake3)：路径集合相同且逐文件哈希相同即
//! identical=true。这与 content_fingerprint 同源，因此
//! identical 与 fingerprint_a == fingerprint_b 必然一致。
//!
//! 覆盖范围（必须如实呈现）：scope=indexed_files。两边 walker 跳过的
//! 二进制 / 超 512KB / 非受支持语言文件都不在比较集合内，identical=true
//! 只说明已索引源码一致，不代表两个目录逐字节相同。

use std::collections::BTreeMap;

use codeidx_protocol::tools::{CompareTreesReport, GitProvenance};

use crate::manager::ProjectContext;
use crate::provenance::FINGERPRINT_SCOPE;

/// max_items 默认值与上限（协议 schema 同值）。
const MAX_ITEMS_DEFAULT: usize = 20;
const MAX_ITEMS_CAP: usize = 200;

/// 一棵树的对比快照：读锁内拷出必要数据，避免跨树持双锁。
pub(crate) struct Snapshot {
    pub root: String,
    /// rel_path -> blake3（BTreeMap 直接给字典序）。
    pub hashes: BTreeMap<String, String>,
    pub fingerprint: String,
    pub git: GitProvenance,
}

/// 快照一致性：两份快照之间树 A 是否被自动同步改动过。
pub(crate) struct Consistency {
    pub consistent: bool,
    pub note: String,
}

impl Snapshot {
    pub(crate) fn of(ctx: &ProjectContext) -> Snapshot {
        Snapshot {
            root: ctx.root.to_string_lossy().into_owned(),
            hashes: ctx
                .files
                .iter()
                .map(|(rel, rec)| (rel.clone(), rec.hash.clone()))
                .collect(),
            fingerprint: ctx.provenance.content_fingerprint.clone(),
            git: ctx.provenance.git.clone(),
        }
    }
}

/// max_items 归一：缺省 20，硬 clamp 到 1..=200。
pub(crate) fn clamp_max_items(raw: Option<u32>) -> usize {
    raw.map(|v| (v as usize).clamp(1, MAX_ITEMS_CAP))
        .unwrap_or(MAX_ITEMS_DEFAULT)
}

/// 截断到上限并返回"是否截断"。
fn cut(mut list: Vec<String>, max_items: usize) -> (Vec<String>, bool) {
    let truncated = list.len() > max_items;
    list.truncate(max_items);
    (list, truncated)
}

/// 对比两棵树的快照。列表已按字典序（BTreeMap 遍历顺序）。
pub(crate) fn compare(
    a: &Snapshot,
    b: &Snapshot,
    max_items: usize,
    consistency: Consistency,
) -> CompareTreesReport {
    let mut only_a: Vec<String> = Vec::new();
    let mut differ: Vec<String> = Vec::new();
    let mut same_total = 0u64;
    for (rel, hash) in &a.hashes {
        match b.hashes.get(rel) {
            None => only_a.push(rel.clone()),
            Some(other) if other == hash => same_total += 1,
            Some(_) => differ.push(rel.clone()),
        }
    }
    let only_b: Vec<String> = b
        .hashes
        .keys()
        .filter(|rel| !a.hashes.contains_key(rel.as_str()))
        .cloned()
        .collect();
    let only_a_total = only_a.len() as u64;
    let only_b_total = only_b.len() as u64;
    let differ_total = differ.len() as u64;
    let identical = only_a_total == 0 && only_b_total == 0 && differ_total == 0;
    let (only_a, cut_a) = cut(only_a, max_items);
    let (only_b, cut_b) = cut(only_b, max_items);
    let (differ, cut_d) = cut(differ, max_items);
    CompareTreesReport {
        path_a: a.root.clone(),
        path_b: b.root.clone(),
        identical,
        fingerprint_a: a.fingerprint.clone(),
        fingerprint_b: b.fingerprint.clone(),
        only_a,
        only_b,
        differ,
        only_a_total,
        only_b_total,
        differ_total,
        same_total,
        truncated: cut_a || cut_b || cut_d,
        max_items: max_items as u64,
        scope: FINGERPRINT_SCOPE.to_owned(),
        snapshot_consistent: consistency.consistent,
        snapshot_note: consistency.note,
        git_a: a.git.clone(),
        git_b: b.git.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provenance::git_unavailable;

    fn ok_consistency() -> Consistency {
        Consistency {
            consistent: true,
            note: String::new(),
        }
    }

    fn snap(root: &str, pairs: &[(&str, &str)]) -> Snapshot {
        let hashes: BTreeMap<String, String> = pairs
            .iter()
            .map(|(rel, hash)| ((*rel).to_owned(), (*hash).to_owned()))
            .collect();
        Snapshot {
            root: root.to_owned(),
            fingerprint: format!("fp-{}", hashes.len()),
            hashes,
            git: git_unavailable("test snapshot"),
        }
    }

    /// 完全相同的两棵树：identical=true，差异列表全空，same_total 计全量。
    #[test]
    fn identical_trees_report_no_difference() {
        let a = snap("/a", &[("src/a.rs", "h1"), ("src/b.rs", "h2")]);
        let b = snap("/b", &[("src/a.rs", "h1"), ("src/b.rs", "h2")]);
        let report = compare(&a, &b, MAX_ITEMS_DEFAULT, ok_consistency());
        assert!(report.identical);
        assert_eq!(report.same_total, 2);
        assert_eq!(report.differ_total, 0);
        assert!(report.only_a.is_empty() && report.only_b.is_empty());
        assert!(!report.truncated);
        assert_eq!(report.scope, "indexed_files");
    }

    /// 三类差异各就各位，且列表按字典序。
    #[test]
    fn difference_classes_are_separated_and_sorted() {
        let a = snap(
            "/a",
            &[
                ("z.rs", "h"),
                ("a.rs", "h1"),
                ("only_a2.rs", "x"),
                ("only_a1.rs", "x"),
            ],
        );
        let b = snap("/b", &[("z.rs", "h"), ("a.rs", "h2"), ("only_b.rs", "y")]);
        let report = compare(&a, &b, MAX_ITEMS_DEFAULT, ok_consistency());
        assert!(!report.identical);
        assert_eq!(report.same_total, 1, "z.rs 相同");
        assert_eq!(report.differ, vec!["a.rs".to_string()]);
        assert_eq!(
            report.only_a,
            vec!["only_a1.rs".to_string(), "only_a2.rs".to_string()],
            "only_a 按字典序"
        );
        assert_eq!(report.only_b, vec!["only_b.rs".to_string()]);
        assert_eq!(report.only_a_total, 2);
        assert_eq!(report.only_b_total, 1);
        assert_eq!(report.differ_total, 1);
    }

    /// 截断：列表裁到 max_items，*_total 仍是真实总数，truncated=true。
    #[test]
    fn truncation_keeps_totals_honest() {
        let owned: Vec<(String, String)> = (0..30)
            .map(|i| (format!("f{i:02}.rs"), "h".to_owned()))
            .collect();
        let pairs: Vec<(&str, &str)> = owned
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let a = snap("/a", &pairs);
        let b = snap("/b", &[]);
        let report = compare(&a, &b, 5, ok_consistency());
        assert_eq!(report.only_a.len(), 5);
        assert_eq!(report.only_a_total, 30);
        assert!(report.truncated);
        assert_eq!(report.max_items, 5);
        assert_eq!(report.only_a[0], "f00.rs");
    }

    /// max_items 归一：缺省 20、下限 1、上限 200。
    #[test]
    fn max_items_clamped() {
        assert_eq!(clamp_max_items(None), 20);
        assert_eq!(clamp_max_items(Some(0)), 1);
        assert_eq!(clamp_max_items(Some(9999)), 200);
        assert_eq!(clamp_max_items(Some(7)), 7);
    }

    /// 空树对空树：identical=true 但 same_total=0（空集合不是证据）。
    #[test]
    fn empty_trees_are_identical_with_zero_evidence() {
        let report = compare(
            &snap("/a", &[]),
            &snap("/b", &[]),
            MAX_ITEMS_DEFAULT,
            ok_consistency(),
        );
        assert!(report.identical);
        assert_eq!(report.same_total, 0);
    }
}
