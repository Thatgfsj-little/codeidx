//! compare_trees 的输出 DTO（溯源维度第二支：两棵树的内容差异）。
//!
//! 硬编码纪律：全部字段恒出现——空数组、0、false 也序列化，消费方
//! 按固定字段集判读。路径列表按字典序并截断到 max_items，`*_total`
//! 始终是未截断的真实总数，`truncated` 标记是否有条目被省略。
//!
//! 覆盖范围诚实声明：对比只基于两边**已索引文件**
//! （scope=indexed_files）。walker 跳过的二进制 / 超限 / 非受支持语言
//! 文件不参与，因此 identical=true 只证明已索引源码一致，
//! 不证明两个目录逐字节相同。

use serde::{Deserialize, Serialize};

use crate::tools::GitProvenance;

/// compare_trees 结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareTreesReport {
    /// 树 A 根路径（canonicalize 后）。
    pub path_a: String,
    /// 树 B 根路径（canonicalize 后）。
    pub path_b: String,
    /// 两边已索引文件集合与逐文件哈希是否完全一致。
    pub identical: bool,
    /// 树 A 的已索引内容指纹。
    pub fingerprint_a: String,
    /// 树 B 的已索引内容指纹。
    pub fingerprint_b: String,
    /// 仅 A 有的相对路径（字典序，截断到 max_items）。
    pub only_a: Vec<String>,
    /// 仅 B 有的相对路径（字典序，截断到 max_items）。
    pub only_b: Vec<String>,
    /// 两边都有但内容哈希不同的相对路径（字典序，截断到 max_items）。
    pub differ: Vec<String>,
    /// 仅 A 有的文件总数（未截断）。
    pub only_a_total: u64,
    /// 仅 B 有的文件总数（未截断）。
    pub only_b_total: u64,
    /// 内容不同的文件总数（未截断）。
    pub differ_total: u64,
    /// 两边同路径同哈希的文件总数。
    pub same_total: u64,
    /// 任一列表被 max_items 截断时 true。
    pub truncated: bool,
    /// 本次生效的列表条数上限。
    pub max_items: u64,
    /// 对比覆盖范围；当前恒为 indexed_files。
    pub scope: String,
    /// 两份快照是否取自同一时刻。
    ///
    /// 实现逐棵树取读锁再释放（不持双锁，规避死锁），因此两份快照之间
    /// 自动同步可能改动过某一棵树。为 false 时本结果混合了不同时刻的
    /// 状态，差异可能是时间差造成的假象，应重试；见 `snapshot_note`。
    pub snapshot_consistent: bool,
    /// snapshot_consistent=false 的具体说明；一致时为空串。
    pub snapshot_note: String,
    /// 树 A 的 git 身份回显。
    pub git_a: GitProvenance,
    /// 树 B 的 git 身份回显。
    pub git_b: GitProvenance,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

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
            reason: "notgit".into(),
        }
    }

    /// 硬编码纪律：全零值态下键集依然完整，空列表序列化为 []。
    #[test]
    fn compare_report_hardcoded_fields_always_present() {
        let report = CompareTreesReport {
            path_a: "/a".into(),
            path_b: "/b".into(),
            identical: true,
            fingerprint_a: String::new(),
            fingerprint_b: String::new(),
            only_a: Vec::new(),
            only_b: Vec::new(),
            differ: Vec::new(),
            only_a_total: 0,
            only_b_total: 0,
            differ_total: 0,
            same_total: 0,
            truncated: false,
            max_items: 20,
            scope: "indexed_files".into(),
            snapshot_consistent: true,
            snapshot_note: String::new(),
            git_a: zero_git(),
            git_b: zero_git(),
        };
        let value: Value = serde_json::to_value(&report).expect("serializes");
        for key in [
            "path_a",
            "path_b",
            "identical",
            "fingerprint_a",
            "fingerprint_b",
            "only_a",
            "only_b",
            "differ",
            "only_a_total",
            "only_b_total",
            "differ_total",
            "same_total",
            "truncated",
            "max_items",
            "scope",
            "snapshot_consistent",
            "snapshot_note",
            "git_a",
            "git_b",
        ] {
            assert!(
                value.get(key).is_some(),
                "CompareTreesReport 恒出现字段缺失: {key}"
            );
        }
        assert_eq!(value["only_a"], serde_json::json!([]));
        assert_eq!(value["git_a"]["detected"], false);
        assert!(!value["git_a"]["reason"].as_str().unwrap().is_empty());
        let back: CompareTreesReport = serde_json::from_value(value).expect("round trip");
        assert_eq!(back, report);
    }
}
