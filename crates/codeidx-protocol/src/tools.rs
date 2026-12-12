//! 13 个 MCP 工具的输入 / 输出 DTO。
//!
//! - 输出 DTO 序列化为紧凑 JSON 文本，作为 tools/call 的 content
//!   （ARCHITECTURE §4 的省 token 约定），字段名与表格逐字一致；
//! - 参数命名同样蛇形：JSON 字段名 = Rust 字段名（serde 默认），
//!   以 ARCHITECTURE §4 契约表格为唯一事实来源；
//! - 行号字段一律 1-based line / 0-based character。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// compare_trees 的输出 DTO 定义在 compare_dto.rs（单文件行数纪律），
/// 这里再导出一次，保持 `tools::` 单一 import 路径。
pub use crate::compare_dto::CompareTreesReport;

/// 工具名常量（路由表与日志共用；完整事实来源是 schema::TOOL_SPECS）。
pub mod tool_name {
    /// mount_project
    pub const MOUNT_PROJECT: &str = "mount_project";
    /// unmount_project
    pub const UNMOUNT_PROJECT: &str = "unmount_project";
    /// list_mounted_projects
    pub const LIST_MOUNTED_PROJECTS: &str = "list_mounted_projects";
    /// sync_project
    pub const SYNC_PROJECT: &str = "sync_project";
    /// get_repo_map
    pub const GET_REPO_MAP: &str = "get_repo_map";
    /// search_code
    pub const SEARCH_CODE: &str = "search_code";
    /// get_file_outline
    pub const GET_FILE_OUTLINE: &str = "get_file_outline";
    /// read_symbol
    pub const READ_SYMBOL: &str = "read_symbol";
    /// lsp_definition
    pub const LSP_DEFINITION: &str = "lsp_definition";
    /// lsp_references
    pub const LSP_REFERENCES: &str = "lsp_references";
    /// lsp_hover
    pub const LSP_HOVER: &str = "lsp_hover";
    /// trace_calls
    pub const TRACE_CALLS: &str = "trace_calls";
    /// compare_trees
    pub const COMPARE_TREES: &str = "compare_trees";
    /// inspect_artifact
    pub const INSPECT_ARTIFACT: &str = "inspect_artifact";
}

/// trace_calls 的遍历方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceDirectionParam {
    /// 展开被调方。
    Down,
    /// 展开调用方。
    Up,
    /// 展开两个方向。
    Both,
}

/// trace_calls 返回的可续查节点位置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceFromParam {
    /// 项目内相对路径。
    pub file: String,
    /// 从 1 开始的定义行。
    pub line: u32,
    /// 符号名。
    pub symbol: String,
}

/// trace_calls 参数，未设的选项使用调用链引擎的默认值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceCallsParams {
    /// 已挂载项目绝对路径。
    pub path: String,
    /// 要展开的符号名。
    pub symbol: Option<String>,
    /// 与符号名一起用来消歧的项目内相对路径。
    pub file_path: Option<String>,
    /// 使用上次结果的定义位置续查。
    pub from: Option<TraceFromParam>,
    /// 要展开的方向。
    pub direction: Option<TraceDirectionParam>,
    /// 遍历深度限制。
    pub max_depth: Option<usize>,
    /// 自动入口数量限制。
    pub max_roots: Option<usize>,
    /// 节点数量限制。
    pub max_nodes: Option<usize>,
    /// 三种格式共享的正文预算。
    pub budget: Option<usize>,
    /// 是否用 LSP 精化歧义边。
    pub refine_lsp: Option<bool>,
}

/// search_code 的检索模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchMode {
    /// FTS5 keyword + 向量 RRF 融合（向量不可用时降级 keyword）。
    #[serde(rename = "hybrid")]
    Hybrid,
    /// 纯 FTS5 keyword。
    #[serde(rename = "keyword")]
    Keyword,
    /// 纯向量。
    #[serde(rename = "vector")]
    Vector,
}

// ---------------------------------------------------------------- 输入 DTO --

/// mount_project 参数（JSON 字段名 = Rust 蛇形字段名，ARCHITECTURE §4）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MountParams {
    /// 项目根目录绝对路径。
    pub path: String,
    /// 是否启用向量检索（懒加载 embedding 模型）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_vector: Option<bool>,
    /// 是否监听文件系统并自动更新索引（默认 true）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_sync: Option<bool>,
    /// 本次调用最多等待多少毫秒（默认 15000，clamp 0..=600000）。
    ///
    /// 超时不是失败：返回 `status="mounting"` 与当前进度，索引在后台继续
    /// 构建；以同一 path 再次调用即可继续等待，不会重复构建。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
}

/// compare_trees 参数：两棵已挂载树的根路径。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompareTreesParams {
    /// 树 A 根目录绝对路径（必须已挂载）。
    pub path_a: String,
    /// 树 B 根目录绝对路径（必须已挂载）。
    pub path_b: String,
    /// 每类路径列表的条数上限（默认 20，上限 200）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_items: Option<u32>,
}

/// 仅需 path 的工具参数（unmount_project / sync_project）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathParams {
    /// 已挂载项目的根目录绝对路径。
    pub path: String,
}

/// get_repo_map 参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepoMapParams {
    /// 已挂载项目的根目录绝对路径。
    pub path: String,
    /// 聚焦文件（相对路径，其符号权重显著提升）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_files: Option<Vec<String>>,
    /// 输出 token 预算（默认 3000）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<u32>,
    /// 紧凑正文最大 token 数；优先于兼容旧字段 token_budget。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// 仅显示此项目内相对路径前缀（目录边界匹配）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_prefix: Option<String>,
    /// 最大相对路径目录深度；根目录文件为 0。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_depth: Option<u32>,
}

/// search_code 参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchParams {
    /// 已挂载项目的根目录绝对路径。
    pub path: String,
    /// 检索词。
    pub query: String,
    /// 检索模式（默认 hybrid）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<SearchMode>,
    /// 返回命中数上限（默认 8，上限 50）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    /// 结果 token 预算（默认 1200，区间 200..8000）：与 top_k 条数闸
    /// 并列的总量闸，超预算的数据行被截断并计入 truncated_hits。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<u32>,
    /// 单条命中片段最大行数（默认 3，上限 3）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_snippet_lines: Option<u32>,
    /// 单条命中片段最大 UTF-8 字节数（默认 1200，上限 8000）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u32>,
    /// 是否在紧凑文本中引用同文件的重复行（默认关闭）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup_lines: Option<bool>,
    /// 分页偏移（按命中数，最大 1000）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
}

/// get_file_outline 参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineParams {
    /// 已挂载项目的根目录绝对路径。
    pub path: String,
    /// 目标文件相对路径。
    pub file_path: String,
}

/// read_symbol 参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadSymbolParams {
    /// 已挂载项目的根目录绝对路径。
    pub path: String,
    /// 符号所在文件相对路径。省略时在全项目按符号名查找：恰好一个定义
    /// 则直接返回；多个定义时报错并列出全部候选位置，需补上 file_path。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    /// 符号名。
    pub symbol_name: String,
    /// 返回实现的最大行数（默认 200，上限 2000）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_snippet_lines: Option<u32>,
    /// 返回实现的最大 UTF-8 字节数（默认 12000，上限 64000）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u32>,
    /// 分页偏移（按符号源码的 UTF-8 字节）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
}

/// lsp_definition / lsp_references / lsp_hover 的位置参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LspPositionParams {
    /// 已挂载项目的根目录绝对路径。
    pub path: String,
    /// 目标文件相对路径。
    pub file_path: String,
    /// 行号（1-based）。
    pub line: u32,
    /// 列号（0-based，UTF-16 code unit）。
    pub character: u32,
}

// ---------------------------------------------------------------- 输出 DTO --

/// 挂载状态（mount_project 报告的 status 字段）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MountStatus {
    /// 挂载完成，全部字段为最终值，查询工具可立即使用。
    #[default]
    Mounted,
    /// 挂载在后台进行中：mounted=false，计数字段为当前进度，
    /// 再次以同一路径调用 mount_project 即可继续等待。
    Mounting,
}

/// 进行中挂载的进度（status=mounting 时有意义；mounted 时为全 0）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountProgressInfo {
    /// 当前阶段：scanning / parsing / indexing / provenance / finishing；
    /// 挂载完成时为空串。
    pub phase: String,
    /// 待索引源文件总数（scanning 完成前为 0）。
    pub files_total: u64,
    /// 已解析的文件数。
    pub files_parsed: u64,
    /// 已写入索引库的文件数。
    pub files_indexed: u64,
    /// 按入库速率外推的剩余毫秒数；无法估计时为 0。
    pub estimated_remaining_ms: u64,
    /// 建议客户端在多少毫秒后再次调用 mount_project；完成时为 0。
    pub retry_after_ms: u64,
}

/// mount_project 结果。
///
/// 硬编码纪律（产物语义硬化）：skipped_* 三类跳过计数与 vector_degraded
/// 两字段恒出现——0 / false / 空串也序列化，AI 消费方可按固定字段集
/// 直接判读，无需缺省键探测。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MountReport {
    /// 挂载状态：mounted（完成）或 mounting（后台进行中，需再次调用）。
    #[serde(default)]
    pub status: MountStatus,
    /// 是否已挂载完成（status=mounted 时 true；进行中为 false）。
    pub mounted: bool,
    /// 项目根路径。
    pub path: String,
    /// 已索引文件数。
    pub files: u64,
    /// 提取到的符号数。
    pub symbols: u64,
    /// 索引构建耗时（毫秒）。
    pub elapsed_ms: u64,
    /// 索引内存占用估算（MB）。
    pub mem_est_mb: f64,
    /// 向量检索是否启用。
    pub vector: bool,
    /// walker 跳过的含 NUL 二进制文件数。
    pub skipped_binary: u64,
    /// walker 跳过的超 512KB 文件数。
    pub skipped_oversize: u64,
    /// walker 跳过的非受支持语言文件数。
    pub skipped_unsupported: u64,
    /// 请求 enable_vector=true 但实际降级为纯 FTS5 时 true。
    pub vector_degraded: bool,
    /// 降级原因（"CODEIDX_DISABLE_VECTOR=1" / "model init failed: ..."）；
    /// 未降级为空串。
    pub vector_degraded_reason: String,
    /// 这棵树的溯源维度（git 身份 + 已索引内容指纹）；恒出现，
    /// git 读不到时内部 detected=false 且 reason 非空。
    pub provenance: TreeProvenance,
    /// 后台挂载进度；status=mounted 时为全零默认值（字段恒出现）。
    #[serde(default)]
    pub progress: MountProgressInfo,
}

/// unmount_project 结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnmountReport {
    /// 是否成功卸载。
    pub unmounted: bool,
    /// 本次回收的 LSP 子进程数。
    pub killed_lsps: u32,
}

/// list_mounted_projects 的单个项目信息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectInfo {
    /// 项目根路径。
    pub path: String,
    /// 已索引文件数。
    pub files: u64,
    /// 符号数。
    pub symbols: u64,
    /// 该项目存活的语言服务器（进程名）。
    pub lsps: Vec<String>,
    /// 向量检索是否启用。
    pub vector: bool,
    /// 挂载时请求向量但实际降级为纯 FTS5 时 true（MountReport 同名字段
    /// 的持久化形态，list 亦可见）。
    pub vector_degraded: bool,
    /// 降级原因；未降级为空串。
    pub vector_degraded_reason: String,
    /// 是否读到 git 身份（false 时 head 为空串，不代表"干净"）。
    pub git_detected: bool,
    /// HEAD 完整提交哈希；未检出为空串。
    pub head: String,
    /// 分支名；detached HEAD 或读取失败为空串。
    pub branch: String,
    /// 已跟踪文件改动数；仅 `dirty_counts_known` 为 true 时有效。
    pub dirty_tracked: u64,
    /// 未跟踪文件数（逐文件计数）；仅 `dirty_counts_known` 为 true 时有效。
    pub untracked: u64,
    /// 是否为 git worktree add 挂出的联动工作树。
    pub linked_worktree: bool,
    /// 工作区是否有改动（dirty_tracked + untracked > 0）。
    /// 仅当 `dirty_counts_known` 为 true 时有效；git 未检出或
    /// `git status` 失败时恒 false，此时**不代表工作区干净**。
    pub dirty: bool,
    /// `git status` 是否成功执行。false 时 `dirty` 的 false 表示未知。
    pub dirty_counts_known: bool,
    /// git 读取失败原因或补充说明；完全正常为空串。
    pub git_reason: String,
    /// 已索引文件内容指纹（sync 后重算）。
    pub content_fingerprint: String,
    /// 指纹覆盖范围；当前恒为 "indexed_files"。
    pub fingerprint_scope: String,
}

/// list_mounted_projects 结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectsReport {
    /// 当前已挂载项目。
    pub projects: Vec<ProjectInfo>,
    /// 正在后台挂载、尚未可查询的项目（字段恒出现，空列表也序列化）。
    #[serde(default)]
    pub mounting: Vec<MountingProjectInfo>,
}

/// list_mounted_projects 里一个进行中挂载的进度。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountingProjectInfo {
    /// 项目根路径。
    pub path: String,
    /// 当前阶段：scanning / parsing / indexing / provenance / finishing。
    pub phase: String,
    /// 待索引源文件总数（scanning 完成前为 0）。
    pub files_total: u64,
    /// 已解析的文件数。
    pub files_parsed: u64,
    /// 已写入索引库的文件数。
    pub files_indexed: u64,
    /// 自挂载启动以来的耗时（毫秒）。
    pub elapsed_ms: u64,
    /// 按入库速率外推的剩余毫秒数；无法估计时为 0。
    pub estimated_remaining_ms: u64,
}

/// sync_project 结果。
///
/// 部分失败真实列出（产物语义硬化）：failed 计全部重建失败文件，
/// failed_files 恒出现（空数组也序列化），上限 20 条，超出置
/// failed_files_truncated=true。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncReport {
    /// 新增文件数。
    pub added: u64,
    /// 修改文件数。
    pub modified: u64,
    /// 删除文件数。
    pub removed: u64,
    /// 同步后项目总文件数。
    pub files: u64,
    /// 同步耗时（毫秒）。
    pub elapsed_ms: u64,
    /// 本轮尝试读取的源文件数（含读取失败）。
    #[serde(default)]
    pub files_read: u64,
    /// 读取并通过二进制、大小检查后完成内容哈希的文件数。
    #[serde(default)]
    pub files_hashed: u64,
    /// 运行解析及调用提取的文件数（含随后写入失败的文件）。
    #[serde(default)]
    pub files_parsed: u64,
    /// 成功写入新索引的文件数（新增或修改，删除另计 removed）。
    #[serde(default)]
    pub files_written: u64,
    /// 重建失败文件总数（读取失败 / 二进制 / 超限 / 入库失败）。
    pub failed: u64,
    /// 重建失败文件相对路径列表（上限 20）。
    pub failed_files: Vec<String>,
    /// 失败文件超过 20 条被截断时 true。
    pub failed_files_truncated: bool,
}

/// search_code 单条命中。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    /// 命中文件相对路径。
    pub file: String,
    /// 命中所属符号；文件级命中为 None（省略键）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// 命中起始行（1-based）。
    pub start_line: u32,
    /// 命中结束行（1-based，含）。
    pub end_line: u32,
    /// 排序得分（越高越相关）。
    pub score: f64,
    /// 命中片段（≤ 3 行）。
    pub snippet: String,
}

/// search_code 结果。
///
/// 产物紧凑化：results 为紧凑行文本（首行元信息 `# search hits=<shown>
/// truncated_hits=<k> tokens≈<t>/budget=<b>`，次行列名，数据行
/// `file<TAB>symbol<TAB>start<TAB>end<TAB>score<TAB>snippet`，score 四位
/// 小数、snippet 内换行转义为字面 \n、symbol 缺省 "-"）。JSON 壳保留
/// mode / degraded / degraded_reason / elapsed_ms / total_candidates /
/// truncated_snippets / next_offset；重复行仅引用同文件前序命中，引用以 JSON sentinel 标记。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    /// 命中行文本（紧凑格式，见类型文档）；空结果仅元信息行 + 列名行。
    pub results: String,
    /// 实际生效的检索模式。
    pub mode: SearchMode,
    /// 检索耗时（毫秒）。
    pub elapsed_ms: u64,
    /// 实际执行模式 ≠ 请求模式（向量路降级 keyword）时 true。
    pub degraded: bool,
    /// 降级原因（"vector not enabled for this mount" /
    /// "CODEIDX_DISABLE_VECTOR=1" / "model init failed: ..."）；未降级空串。
    pub degraded_reason: String,
    /// 本挂载参与检索排序的候选块总数。
    pub total_candidates: u64,
    /// 被输出片段行数或字节上限截断的命中数。
    #[serde(default)]
    pub truncated_snippets: usize,
    /// 结果列表下一页偏移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u32>,
}

/// get_file_outline 单条符号。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineEntry {
    /// 符号类别（小写字符串形态，如 "fn"、"class"；Phase 1-C 定映射）。
    pub kind: String,
    /// 符号名。
    pub name: String,
    /// 起始行（1-based）。
    pub start_line: u32,
    /// 结束行（1-based，含）。
    pub end_line: u32,
    /// 归一化签名。
    pub sig: String,
}

/// get_file_outline 结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileOutline {
    /// 文件相对路径。
    pub file: String,
    /// 符号列表。
    pub symbols: Vec<OutlineEntry>,
}

/// read_symbol 结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolCode {
    /// 符号所在文件相对路径。
    pub file: String,
    /// 符号名。
    pub name: String,
    /// 起始行（1-based）。
    pub start_line: u32,
    /// 结束行（1-based，含）。
    pub end_line: u32,
    /// 完整实现体文本。
    pub code: String,
    /// 实现正文是否因输出保护而截断。
    #[serde(default)]
    pub truncated: bool,
    /// 截断前正文的 UTF-8 字节数。
    #[serde(default)]
    pub original_bytes: usize,
    /// 后续源码分页字节偏移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u32>,
}

/// lsp 位置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Location {
    /// 文件相对路径。
    pub file: String,
    /// 行号（1-based）。
    pub line: u32,
    /// 列号（0-based）。
    pub character: u32,
}

/// lsp_definition / lsp_references 结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocationsReport {
    /// 位置列表。
    pub locations: Vec<Location>,
}

/// lsp_hover 结果（contents 内部结构由 Phase 3 冻结）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HoverReport {
    /// hover 内容。
    pub contents: Value,
}

// ------------------------------------------------------------ 溯源 DTO --

/// 一棵树的 git 身份。
///
/// 硬编码纪律：全部字段恒出现。`detected=false` 时其余字段为零值，
/// `reason` 必须非空——消费方不得把读取失败解读为"干净的非仓库目录"。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitProvenance {
    /// 是否成功读到工作树与 HEAD。
    pub detected: bool,
    /// HEAD 完整提交哈希；未检出为空串。
    pub head: String,
    /// 分支名；detached HEAD 或读取失败为空串。
    pub branch: String,
    /// 已跟踪文件的改动数；仅当 `dirty_counts_known` 为 true 时有效。
    pub dirty_tracked: u64,
    /// 未跟踪文件数（逐个文件计数，未跟踪目录已展开）；
    /// 仅当 `dirty_counts_known` 为 true 时有效。
    pub untracked: u64,
    /// 是否为 git worktree add 挂出的联动工作树。
    /// 仅 common_dir 非空时有效；布局读取失败时 false 表示未知，原因见 reason。
    pub linked_worktree: bool,
    /// 主仓库 git 公共目录绝对路径；未知为空串。
    pub common_dir: String,
    /// `git status` 是否成功执行。为 false 时 `dirty_tracked` 与
    /// `untracked` 的 0 表示**未知**，严禁解读为"工作区干净"；
    /// 具体原因见 `reason`。
    pub dirty_counts_known: bool,
    /// detected=false 的原因、status 读取失败原因，或 detached HEAD 等
    /// 补充说明（多条以 "; " 拼接）；完全正常时为空串。
    pub reason: String,
}

/// 一棵树的完整溯源维度：git 身份 + 内容指纹。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeProvenance {
    /// git 身份。
    pub git: GitProvenance,
    /// 已索引文件内容指纹（blake3 十六进制）。
    pub content_fingerprint: String,
    /// 参与指纹计算的文件数。
    pub fingerprint_files: u64,
    /// 指纹覆盖范围；当前恒为 "indexed_files"。
    pub fingerprint_scope: String,
}

// ------------------------------------------------------- 产物溯源 DTO --

pub use crate::tools_artifact::{
    ArtifactCandidate, ArtifactReport, GoBuildInfo, InspectArtifactParams, MAX_ARTIFACT_CANDIDATES,
};

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
