//! inspect_artifact（产物溯源）的输入 / 输出 DTO。
//!
//! 硬编码纪律：全部字段恒出现，零值也序列化——消费方不需要做 `?.` 兜底，
//! "读不到"与"确实为零"由字段语义本身区分（见各字段注释）。
//! 独立成文件而非塞进 tools.rs，是为了守住单文件 1000 行上限；
//! tools.rs 末尾再导出一次，保证 `codeidx_protocol::tools::*` 路径不变。

use serde::{Deserialize, Serialize};

/// 候选目录数量上限（超限直接报错，不静默截断）。
pub const MAX_ARTIFACT_CANDIDATES: usize = 32;

/// inspect_artifact 入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InspectArtifactParams {
    /// 待检产物的绝对路径（只读打开，绝不执行）。
    pub artifact_path: String,
    /// 候选源码树绝对路径列表；省略视为空列表，上限 32 项。
    #[serde(default)]
    pub candidates: Option<Vec<String>>,
}

/// 从二进制里读出的 Go buildinfo。
///
/// `found=false` 时其余字段为空串 / 0：这表示"没读到"，
/// 不表示"该产物没有版本信息"——原因见报告的 notes。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoBuildInfo {
    /// 是否成功解析出 buildinfo 段。
    pub found: bool,
    /// 构建用的 Go 版本串，如 "go1.26.10"。
    pub go_version: String,
    /// 主模块导入路径（modinfo 的 path 行）。
    pub main_path: String,
    /// 主模块版本（modinfo 的 mod 行第二列），常见为 "(devel)"。
    pub main_version: String,
    /// vcs 类型，如 "git"；未嵌入为空串。
    pub vcs: String,
    /// vcs.revision 完整提交哈希；未嵌入为空串。
    pub vcs_revision: String,
    /// vcs.time 提交时间（RFC3339）；未嵌入为空串。
    pub vcs_time: String,
    /// vcs.modified 原值 "true" / "false"；未嵌入为空串（三态，不折叠成 bool）。
    pub vcs_modified: String,
    /// build 设置行数量。
    pub settings_count: u64,
    /// dep 依赖行数量。
    pub deps_count: u64,
}

/// 单个候选树的比对结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactCandidate {
    /// 候选树路径（原样回显入参）。
    pub path: String,
    /// 是否读到了 git 工作树与 HEAD。
    pub git_detected: bool,
    /// 候选树 HEAD；读不到为空串。
    pub head: String,
    /// 候选树是否有未提交改动或未跟踪文件。
    /// 仅当 `dirty_counts_known` 为 true 时有效；为 false 时此处的 false
    /// 表示**未知**，不得解读为"候选树干净"。
    pub dirty: bool,
    /// 候选树的 `git status` 是否成功执行。
    pub dirty_counts_known: bool,
    /// 候选树 git 读取失败原因或补充说明；完全正常为空串。
    pub git_reason: String,
    /// 比对结论："head"（HEAD 等于 vcs_revision）、"none"（有 git 但不等）、"no_git"。
    pub r#match: String,
}

/// inspect_artifact 回执。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactReport {
    /// 入参路径原样回显。
    pub artifact_path: String,
    /// 文件字节数。
    pub size: u64,
    /// 全文件 sha256（小写十六进制，流式计算）。超过扫描上限时为空串，notes 说明跳过原因。
    pub sha256: String,
    /// 按魔数判定的容器格式："elf" / "macho" / "pe" / "unknown"。
    pub format: String,
    /// Go buildinfo 解析结果。
    pub go_buildinfo: GoBuildInfo,
    /// HEAD 等于 vcs_revision 的候选路径；无 vcs_revision 或无命中一律空串。
    pub matched_tree: String,
    /// 逐候选比对明细（顺序同入参）。
    pub candidates: Vec<ArtifactCandidate>,
    /// 解释性提示：读不到什么、匹配能证明到什么程度。
    pub notes: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 硬编码纪律：零值字段也必须出现在 JSON 里。
    #[test]
    fn zero_value_fields_still_serialize() {
        let report = ArtifactReport {
            artifact_path: "/tmp/a.bin".into(),
            size: 0,
            sha256: String::new(),
            format: "unknown".into(),
            go_buildinfo: GoBuildInfo::default(),
            matched_tree: String::new(),
            candidates: Vec::new(),
            notes: Vec::new(),
        };
        let value = serde_json::to_value(&report).unwrap();
        for key in [
            "artifact_path",
            "size",
            "sha256",
            "format",
            "go_buildinfo",
            "matched_tree",
            "candidates",
            "notes",
        ] {
            assert!(value.get(key).is_some(), "missing field {key}");
        }
        for key in [
            "found",
            "go_version",
            "main_path",
            "main_version",
            "vcs",
            "vcs_revision",
            "vcs_time",
            "vcs_modified",
            "settings_count",
            "deps_count",
        ] {
            assert!(
                value["go_buildinfo"].get(key).is_some(),
                "missing go_buildinfo field {key}"
            );
        }
        let back: ArtifactReport = serde_json::from_value(value).unwrap();
        assert_eq!(back, report);
    }

    /// match 是 Rust 关键字，serde 字段名必须仍然是 "match"。
    #[test]
    fn candidate_match_field_is_named_match() {
        let candidate = ArtifactCandidate {
            path: "/t".into(),
            git_detected: true,
            head: "a".repeat(40),
            dirty: false,
            dirty_counts_known: true,
            git_reason: String::new(),
            r#match: "head".into(),
        };
        let value = serde_json::to_value(&candidate).unwrap();
        assert_eq!(value["match"], "head");
    }

    #[test]
    fn params_accept_omitted_candidates() {
        let params: InspectArtifactParams =
            serde_json::from_value(serde_json::json!({"artifact_path": "/a"})).unwrap();
        assert_eq!(params.candidates, None);
    }
}
