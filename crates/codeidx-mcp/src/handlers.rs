//! 索引和 LSP 工具处理器。
//!
//! - mount / unmount / list / sync：直连全局 `ProjectManager`（main.rs 单例）；
//! - get_repo_map / search_code / get_file_outline / read_symbol：
//!   `with_project` 拿上下文后调用 ast / store 真引擎；
//! - lsp_*：调用共享 LSP 桥。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::Value;

use codeidx_ast::{detect_lang, pagerank, Lang};
use codeidx_project::MountOutcome;
use codeidx_protocol::tools::{
    CompareTreesParams, HoverReport, Location, LocationsReport, LspPositionParams, MountParams,
    MountProgressInfo, MountReport, MountStatus, MountingProjectInfo, OutlineParams, PathParams,
    ProjectsReport, ReadSymbolParams, RepoMapParams, SearchHit, SearchMode, SearchParams,
    SearchResult,
};
use codeidx_protocol::{ToolError, ToolPayload};

use crate::output::OutputFormat;
use crate::{output_compare, output_navigation, output_search, output_status, MANAGER};

/// 参数反序列化：失败统一转执行错误（isError）。
pub(crate) fn parse_args<T: DeserializeOwned>(args: &Value) -> Result<T, ToolError> {
    serde_json::from_value(args.clone())
        .map_err(|e| ToolError::new(format!("invalid arguments: {e}")))
}

pub fn mount_project(args: &Value) -> Result<ToolPayload, ToolError> {
    begin_mount(args)?.finish()
}

pub(crate) struct MountWait {
    ticket: codeidx_project::MountTicket<'static>,
    format: OutputFormat,
    deadline: Instant,
}

/// 在读取下一条请求前登记到具体代次，等待期间不得再按路径启动挂载。
pub(crate) fn begin_mount(args: &Value) -> Result<MountWait, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: MountParams = parse_args(args)?;
    let enable_vector = params.enable_vector.unwrap_or(false);
    let budget = Duration::from_millis(
        params
            .wait_ms
            .unwrap_or(DEFAULT_MOUNT_WAIT_MS)
            .min(MAX_MOUNT_WAIT_MS),
    );
    let ticket = MANAGER.begin_mount(
        Path::new(&params.path),
        enable_vector,
        params.auto_sync.unwrap_or(true),
    )?;
    Ok(MountWait {
        ticket,
        format,
        deadline: Instant::now() + budget,
    })
}

impl MountWait {
    pub(crate) fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub(crate) fn finish(self) -> Result<ToolPayload, ToolError> {
        let report = match self
            .ticket
            .wait(self.deadline.saturating_duration_since(Instant::now()))?
        {
            MountOutcome::Mounted(report) => *report,
            MountOutcome::Mounting(info) => mounting_report(info),
        };
        Ok(self
            .format
            .render(&report, || output_status::mount(&report)))
    }
}

/// mount_project 默认等待预算。
///
/// 取 30 秒：纯关键词挂载中小仓库通常在 1 秒内完成；启用向量时首次要
/// 懒加载 embedding 模型，实测空仓库也要约 18 秒，预算必须覆盖它，
/// 否则常见用法会被误判成"进行中"。
const DEFAULT_MOUNT_WAIT_MS: u64 = 30_000;
/// 等待预算上限：再长也不该独占一次工具调用。
const MAX_MOUNT_WAIT_MS: u64 = 600_000;
/// 建议的重试间隔（进行中报告里回传给客户端）。
const MOUNT_RETRY_AFTER_MS: u64 = 3_000;

/// 把进行中快照转成 MountReport（字段集与完成态完全一致）。
///
/// mounted=false 且 status="mounting"：调用方据此判断"仍在构建"，
/// 而不是把它误读成失败。files/symbols 为当前进度，不是最终值。
fn mounting_report(info: codeidx_project::MountingInfo) -> MountReport {
    MountReport {
        status: MountStatus::Mounting,
        mounted: false,
        path: info.path,
        files: info.files_indexed,
        symbols: 0,
        elapsed_ms: info.elapsed_ms,
        mem_est_mb: 0.0,
        vector: false,
        skipped_binary: 0,
        skipped_oversize: 0,
        skipped_unsupported: 0,
        vector_degraded: false,
        vector_degraded_reason: String::new(),
        provenance: codeidx_project::provenance::with_git(
            codeidx_project::provenance::git_unavailable("mount still in progress"),
            &std::collections::HashMap::new(),
        ),
        progress: MountProgressInfo {
            phase: info.phase.to_owned(),
            files_total: info.files_total,
            files_parsed: info.files_parsed,
            files_indexed: info.files_indexed,
            estimated_remaining_ms: info.estimated_remaining_ms.unwrap_or(0),
            retry_after_ms: MOUNT_RETRY_AFTER_MS,
        },
    }
}

/// unmount_project：摘除上下文（store 随之 drop，内存即释放），
/// 并 SIGKILL 该 root 关联的全部 LSP 子进程（F3.4，报告真值）。
pub fn unmount_project(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: PathParams = parse_args(args)?;
    let root = Path::new(&params.path);
    let mut report = MANAGER.unmount(root)?;
    report.killed_lsps = crate::LSP.kill_for_root(root) as u32;
    Ok(format.render(&report, || output_status::unmount(&report)))
}

/// list_mounted_projects：manager.list 汇总 + LSP 桥的活动服务器名
pub fn list_mounted_projects(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let mut projects = MANAGER.list();
    for info in &mut projects {
        info.lsps = crate::LSP.active_lsps(Path::new(&info.path));
    }
    let mounting = MANAGER
        .mounting()
        .into_iter()
        .map(|info| MountingProjectInfo {
            path: info.path,
            phase: info.phase.to_owned(),
            files_total: info.files_total,
            files_parsed: info.files_parsed,
            files_indexed: info.files_indexed,
            elapsed_ms: info.elapsed_ms,
            estimated_remaining_ms: info.estimated_remaining_ms.unwrap_or(0),
        })
        .collect();
    let report = ProjectsReport { projects, mounting };
    Ok(format.render(&report, || output_status::projects(&report)))
}

/// sync_project：mtime/size 快筛 + blake3 复核的增量重建。
pub fn sync_project(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: PathParams = parse_args(args)?;
    let report = MANAGER.sync(Path::new(&params.path))?;
    Ok(format.render(&report, || output_status::sync(&report)))
}

/// compare_trees：两棵已挂载树的已索引文件对比。
pub fn compare_trees(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: CompareTreesParams = parse_args(args)?;
    let report = MANAGER.compare(
        Path::new(&params.path_a),
        Path::new(&params.path_b),
        params.max_items,
    )?;
    Ok(format.render(&report, || output_compare::compare(&report)))
}

/// get_repo_map：parsed 全集 symbols+refs → ast::repo_map 纯文本骨架。
/// focus_files / token_budget 缺省：空聚焦、预算 3000。
pub fn get_repo_map(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: RepoMapParams = parse_args(args)?;
    MANAGER.with_project(Path::new(&params.path), |ctx| {
        let mut symbols = Vec::new();
        let mut refs = Vec::new();
        for pf in ctx.parsed.values() {
            symbols.extend(pf.symbols.iter().cloned());
            refs.extend(pf.refs.iter().cloned());
        }
        let focus = params.focus_files.clone().unwrap_or_default();
        let budget = params
            .max_tokens
            .or(params.token_budget)
            .unwrap_or(3500)
            .clamp(1, 8000) as usize;
        let ranked = pagerank(&symbols, &refs, &focus);
        let (text, json) = output_navigation::compact_repo_map(
            &ranked,
            &focus,
            budget,
            params.path_prefix.as_deref(),
            params.max_depth.map(|depth| depth.min(64) as usize),
        );
        Ok(format.render(&json, || text))
    })
}

/// search_code：mode 分流。keyword → FTS5；vector → 向量；hybrid → RRF。
/// top_k 缺省 8。**降级可见性（F2.5）**：vector 未就绪（未启用/
/// CODEIDX_DISABLE_VECTOR/模型加载失败）时一律降级 keyword，且响应
/// mode 字段回显实际执行模式——客户端据 mode 即可感知降级。
/// top_k 硬 clamp（产物语义硬化：上下文防爆）：缺省 8、上限 50；
/// 传 >50 取 50；显式传 0 视为空结果请求照常下发。
fn clamp_top_k(raw: Option<u32>) -> usize {
    raw.unwrap_or(8).min(50) as usize
}

/// token_budget 硬 clamp（紧凑化第三闸）：缺省 1200、区间 200..8000。
fn clamp_token_budget(raw: Option<u32>) -> usize {
    raw.unwrap_or(1200).clamp(200, 8000) as usize
}

/// search 命中行文本（产物紧凑化）：首行元信息
/// `# search hits=<shown> truncated_hits=<k> tokens≈<t>/budget=<b>`，
/// 次行列名，数据行 `file<TAB>symbol<TAB>start<TAB>end<TAB>score<TAB>snippet`。
/// - score 一律四位小数（排序语义保留）；
/// - snippet 列内换行转义为字面 \n 两字符、tab 替换空格（保行结构）；
/// - symbol 缺省 "-" 占位（列不缺位）；
/// - 逐数据行累计 (len+1)/4，超出 token_budget 即停止追加并
///   truncated_hits 计数（元信息行与列名行不计入预算）。
fn snippet_prefix(text: &str, lines: usize, bytes: usize) -> &str {
    let mut end = text.len().min(bytes);
    if let Some(newline) = text.as_bytes()[..end]
        .iter()
        .enumerate()
        .filter_map(|(i, b)| (*b == b'\n').then_some(i))
        .nth(lines - 1)
    {
        end = newline + 1;
    }
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn page_next_offset(offset: usize, shown: usize, returned: usize, has_more: bool) -> Option<u32> {
    (shown > 0 && (shown < returned || has_more) && offset + shown <= 1000)
        .then_some((offset + shown) as u32)
}
fn hits_to_lines(hits: &[SearchHit], token_budget: usize) -> (String, usize) {
    let mut lines: Vec<String> = Vec::new();
    let mut chars = 0usize;
    let mut truncated_hits = 0usize;
    for hit in hits {
        let symbol = hit.symbol.as_deref().unwrap_or("-");
        let snippet = hit.snippet.replace('\n', "\\n").replace('\t', " ");
        let line = format!(
            "{}\t{}\t{}\t{}\t{:.4}\t{}",
            hit.file, symbol, hit.start_line, hit.end_line, hit.score, snippet
        );
        let cost = (chars + line.len() + 1).div_ceil(4);
        if cost > token_budget {
            truncated_hits = hits.len() - lines.len();
            break;
        }
        chars += line.len() + 1;
        lines.push(line);
    }
    let tokens = chars.div_ceil(4);
    let mut out = format!(
        "# search hits={} truncated_hits={} tokens≈{}/budget={} evidence=snippets_not_definitions\n",
        lines.len(),
        truncated_hits,
        tokens,
        token_budget
    );
    out.push_str("file\tsymbol\tstart\tend\tscore\tsnippet\n");
    for line in &lines {
        out.push_str(line);
        out.push('\n');
    }
    (out, lines.len())
}

pub fn search_code(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: SearchParams = parse_args(args)?;
    let mode = params.mode.unwrap_or(SearchMode::Hybrid);
    let top_k = clamp_top_k(params.top_k);
    let token_budget = clamp_token_budget(params.token_budget);
    MANAGER.with_project(Path::new(&params.path), |ctx| {
        let started = Instant::now();
        let effective = if mode == SearchMode::Keyword || ctx.store.is_vector_ready() {
            mode
        } else {
            tracing::warn!(
                requested = ?mode,
                "vector not ready; degrading to keyword search"
            );
            SearchMode::Keyword
        };
        let degraded = effective != mode;
        let degraded_reason = if degraded {
            ctx.vector_search_degraded_reason().to_owned()
        } else {
            String::new()
        };
        let offset = params.offset.unwrap_or(0).min(1000) as usize;
        let fetch = top_k.saturating_add(offset).saturating_add(1);
        let fetched = match effective {
            SearchMode::Keyword => ctx.store.search_keyword(&params.query, fetch),
            SearchMode::Vector => ctx.store.search_vector(&params.query, fetch),
            SearchMode::Hybrid => ctx.store.search_hybrid(&params.query, fetch),
        }?;
        let has_more = fetched.len() > offset.saturating_add(top_k);
        let mut results: Vec<_> = fetched.into_iter().skip(offset).take(top_k).collect();
        let lines = params.max_snippet_lines.unwrap_or(3).clamp(1, 3) as usize;
        let bytes = params.max_bytes.unwrap_or(1200).clamp(1, 8000) as usize;
        let mut truncated_snippets = 0;
        for hit in &mut results {
            let end = snippet_prefix(&hit.snippet, lines, bytes).len();
            truncated_snippets += usize::from(end < hit.snippet.len());
            hit.snippet.truncate(end);
        }
        // 候选块总数：parsed 缓存与 store 同步维护（mount/sync 一致性契约）。
        let total_candidates: u64 = ctx.parsed.values().map(|pf| pf.chunks.len() as u64).sum();
        // 紧凑行文本（产物紧凑化）：top_k 条数闸之后再过 token_budget 总量闸。
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if format != OutputFormat::Json {
            return Ok(format.text(output_search::render_search(
                &results,
                token_budget,
                output_search::SearchMeta {
                    mode: effective,
                    elapsed_ms,
                    degraded,
                    degraded_reason: &degraded_reason,
                    total_candidates,
                    truncated_snippets,
                    rank_offset: offset,
                    next_offset: has_more.then_some(offset + results.len()),
                    dedup_lines: params.dedup_lines.unwrap_or(false),
                },
            )));
        }
        let (results_text, shown) = hits_to_lines(&results, token_budget);
        let next_offset = page_next_offset(offset, shown, results.len(), has_more);
        let report = SearchResult {
            results: results_text,
            mode: effective,
            elapsed_ms,
            degraded,
            degraded_reason,
            total_candidates,
            truncated_snippets,
            next_offset,
        };
        Ok(format.render(&report, String::new))
    })
}

/// get_file_outline：store.file_outline → 紧凑行文本（产物紧凑化）；
/// 文件未索引报执行错误（文案不变）。
pub fn get_file_outline(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: OutlineParams = parse_args(args)?;
    MANAGER.with_project(Path::new(&params.path), |ctx| {
        if !ctx.files.contains_key(&params.file_path) {
            return Err(ToolError::new(format!(
                "file not indexed: {}",
                params.file_path
            )));
        }
        let symbols = ctx.store.file_outline(&params.file_path)?;
        let (text, json) = output_navigation::compact_outline(&params.file_path, &symbols);
        Ok(format.render(&json, || text))
    })
}

/// read_symbol：store.read_symbol 完整实现体；未命中报执行错误。
pub fn read_symbol(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: ReadSymbolParams = parse_args(args)?;
    MANAGER.with_project(Path::new(&params.path), |ctx| {
        let file_path = match params.file_path.as_deref().filter(|f| !f.is_empty()) {
            Some(file) => file.to_owned(),
            None => resolve_symbol_file(&ctx.store, &params.symbol_name)?,
        };
        match ctx.store.read_symbol(&file_path, &params.symbol_name)? {
            Some(mut code) => {
                let lines = params.max_snippet_lines.unwrap_or(200).clamp(1, 2000) as usize;
                let bytes = params.max_bytes.unwrap_or(12000).clamp(1, 64000) as usize;
                let start = params.offset.unwrap_or(0) as usize;
                if start > code.code.len() || !code.code.is_char_boundary(start) {
                    return Err(ToolError::new(
                        "offset must be within the symbol at a UTF-8 character boundary",
                    ));
                }
                let page = snippet_prefix(&code.code[start..], lines, bytes);
                if page.is_empty() && start < code.code.len() {
                    return Err(ToolError::new(
                        "max_bytes is too small for the next UTF-8 character",
                    ));
                }
                let end = start + page.len();
                code.start_line +=
                    code.code[..start].bytes().filter(|b| *b == b'\n').count() as u32;
                code.end_line = code.start_line + (page.lines().count() as u32).saturating_sub(1);
                code.truncated = end < code.code.len();
                code.original_bytes = code.code.len();
                code.next_offset = code.truncated.then_some(end as u32);
                code.code = page.to_owned();
                Ok(format.render(&code, || {
                    let suffix = if code.truncated {
                        format!(
                            " truncated=1 original_bytes={} next_offset={}",
                            code.original_bytes,
                            code.next_offset.expect("truncated page has a continuation")
                        )
                    } else {
                        String::new()
                    };
                    format!(
                        "{}:{}-{}{suffix}\n{}",
                        code.file.escape_debug(),
                        code.start_line,
                        code.end_line,
                        code.code
                    )
                }))
            }
            None => Err(ToolError::new(format!(
                "symbol not found: {}",
                params.symbol_name
            ))),
        }
    })
}

/// 未给 file_path 时最多列出的候选位置数（防止常见名如 `new` 撑爆上下文）。
const SYMBOL_CANDIDATE_LIMIT: usize = 20;

/// read_symbol 未给 file_path：全项目按符号名定位。
///
/// 恰好一个定义 → 返回其文件；没有 → `symbol not found`；多个 → 报
/// `ambiguous symbol` 并逐行列出 `file:line`，调用方补上 file_path 重试。
fn resolve_symbol_file(store: &codeidx_store::Store, name: &str) -> Result<String, ToolError> {
    let hits = store.find_symbol_locations(name, SYMBOL_CANDIDATE_LIMIT)?;
    match hits.as_slice() {
        [] => Err(ToolError::new(format!("symbol not found: {name}"))),
        [(file, _)] => Ok(file.clone()),
        _ => {
            let more = hits.len() > SYMBOL_CANDIDATE_LIMIT;
            let mut message = format!(
                "ambiguous symbol: {name:?} is defined in multiple places; \
                 pass file_path to choose one:"
            );
            for (file, line) in hits.iter().take(SYMBOL_CANDIDATE_LIMIT) {
                message.push_str(&format!("\n{}:{line}", file.escape_debug()));
            }
            if more {
                message.push_str(&format!(
                    "\n... more than {SYMBOL_CANDIDATE_LIMIT} definitions; narrow with file_path"
                ));
            }
            Err(ToolError::new(message))
        }
    }
}

// ------------------------------------------------------------------ LSP --
// Phase 3 接线：lsp_* 是 async 语义请求（LSP 子进程往返，冷启动秒级），
// server.rs 在 tools/call 层按工具名分流到 lsp_dispatch（本模块不提供
// 同步兜底——router 同步表已移除 lsp 三项）。

/// lsp_* 三工具的 async 分发入口（server 层按名分流到此）。
pub async fn lsp_dispatch(name: &str, args: &Value) -> Result<ToolPayload, ToolError> {
    use codeidx_protocol::tools::tool_name;
    match name {
        tool_name::LSP_DEFINITION => lsp_definition_async(args).await,
        tool_name::LSP_REFERENCES => lsp_references_async(args).await,
        tool_name::LSP_HOVER => lsp_hover_async(args).await,
        other => Err(ToolError::new(format!("unknown lsp tool: {other}"))),
    }
}

/// lsp_* 公共前置：挂载校验 → 语言探测 → 磁盘读全文。
///
/// 未挂载 → project not mounted: <path>（与其它工具同文案）；
/// 扩展名不受支持 → unsupported language for LSP: <file_path>；
/// 读盘失败 → cannot read file: <file_path>: <原因>。
async fn lsp_prepare(params: &LspPositionParams) -> Result<(PathBuf, Lang, String), ToolError> {
    let root = Path::new(&params.path);
    // 只做挂载校验，不消费索引内容（语义查询以磁盘文件 + LSP 分析为准）。
    MANAGER.with_project(root, |_| Ok(()))?;
    let Some(lang) = detect_lang(&params.file_path) else {
        return Err(ToolError::new(format!(
            "unsupported language for LSP: {}",
            params.file_path
        )));
    };
    let text = std::fs::read_to_string(root.join(&params.file_path))
        .map_err(|e| ToolError::new(format!("cannot read file {}: {e}", params.file_path)))?;
    Ok((root.to_path_buf(), lang, text))
}

/// lsp_definition：Location 列表（1-based line、0-based character）。
async fn lsp_definition_async(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: LspPositionParams = parse_args(args)?;
    let (root, lang, text) = lsp_prepare(&params).await?;
    let locations = crate::LSP
        .definition(
            &root,
            lang,
            &params.file_path,
            params.line,
            params.character,
            &text,
        )
        .await
        .map_err(|e| ToolError::new(e.to_string()))?;
    if format != OutputFormat::Json {
        return Ok(format.text(output_status::locations("lsp_definition", &locations)));
    }
    let report = LocationsReport {
        locations: to_protocol_locations(locations),
    };
    Ok(format.render(&report, String::new))
}

/// lsp_references：引用集（includeDeclaration=false）。
async fn lsp_references_async(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: LspPositionParams = parse_args(args)?;
    let (root, lang, text) = lsp_prepare(&params).await?;
    let locations = crate::LSP
        .references(
            &root,
            lang,
            &params.file_path,
            params.line,
            params.character,
            &text,
        )
        .await
        .map_err(|e| ToolError::new(e.to_string()))?;
    if format != OutputFormat::Json {
        return Ok(format.text(output_status::locations("lsp_references", &locations)));
    }
    let report = LocationsReport {
        locations: to_protocol_locations(locations),
    };
    Ok(format.render(&report, String::new))
}

/// lsp_hover：纯文本 contents；无信息时按契约返回空串。
async fn lsp_hover_async(args: &Value) -> Result<ToolPayload, ToolError> {
    let format = OutputFormat::parse(args)?;
    let params: LspPositionParams = parse_args(args)?;
    let (root, lang, text) = lsp_prepare(&params).await?;
    let contents = crate::LSP
        .hover(
            &root,
            lang,
            &params.file_path,
            params.line,
            params.character,
            &text,
        )
        .await
        .map_err(|e| ToolError::new(e.to_string()))?;
    if format != OutputFormat::Json {
        return Ok(format.text(contents));
    }
    Ok(format.render(
        &HoverReport {
            contents: Value::String(contents),
        },
        String::new,
    ))
}

/// 桥 Location → 协议 DTO（行号约定一致：1-based line、0-based character、
/// 根相对路径）。
fn to_protocol_locations(locations: Vec<codeidx_lsp::Location>) -> Vec<Location> {
    locations
        .into_iter()
        .map(|l| Location {
            file: l.file,
            line: l.line,
            character: l.character,
        })
        .collect()
}

#[cfg(test)]
#[path = "handlers_tests.rs"]
mod tests;
