//! stdio 单写者。按输入顺序处理请求，只有挂载的等待阶段离开主循环。
//! stdout 仅写 JSON-RPC 响应，日志经 tracing 发往 stderr。

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter, Stdout};
use tokio::task::JoinSet;

use codeidx_protocol::jsonrpc::{self, Incoming, Outgoing, Request};
use codeidx_protocol::mcp::{self, ToolsCallParams};
use codeidx_protocol::schema::TOOL_SPECS;
use codeidx_protocol::tools::tool_name;
use codeidx_protocol::{CallToolResult, ToolError, ToolPayload};

use crate::{callflow, handlers, router};

// 限制阻塞等待的线程数，达到上限时仍可查询和取消。
const MAX_WAITERS: usize = 32;

pub async fn serve() {
    let _reaper = Arc::clone(&crate::LSP).spawn_reaper();
    let mut pending = JoinSet::new();
    let mut stdout = BufWriter::new(tokio::io::stdout());
    if let Err(error) = run_loop(&mut stdout, &mut pending).await {
        tracing::error!(%error, "stdio failed; stopping");
    }
    // 包括 wait_ms=0 后不再轮询的任务。先唤醒阻塞线程，再清理 LSP。
    crate::MANAGER.cancel_pending_mounts();
    pending.shutdown().await;
    let killed = crate::LSP.kill_all();
    tracing::info!(killed, "shutdown: killed all LSP child processes");
    tracing::info!("shutdown complete");
}

#[cfg(unix)]
async fn shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut sigint = signal(SignalKind::interrupt()).expect("install SIGINT handler");
    let mut sigterm = signal(SignalKind::terminate()).expect("install SIGTERM handler");
    tokio::select! {
        _ = sigint.recv() => tracing::info!("SIGINT received; shutting down gracefully"),
        _ = sigterm.recv() => tracing::info!("SIGTERM received; shutting down gracefully"),
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("CTRL_C event; shutting down gracefully");
}

async fn run_loop(
    stdout: &mut BufWriter<Stdout>,
    pending: &mut JoinSet<Outgoing>,
) -> std::io::Result<()> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => return Ok(()),
            Some(result) = pending.join_next(), if !pending.is_empty() => {
                write_msg(stdout, &result.map_err(std::io::Error::other)?).await?;
            }
            line = lines.next_line() => {
                let Some(raw) = line? else {
                    // 给管道一次性输入的短请求留出回包时间，退出不等待整个挂载预算。
                    tracing::info!("stdin EOF; shutting down");
                    let drain = async {
                        while let Some(result) = pending.join_next().await {
                            write_msg(stdout, &result.map_err(std::io::Error::other)?).await?;
                        }
                        Ok(())
                    };
                    return tokio::time::timeout(Duration::from_secs(1), drain).await.unwrap_or(Ok(()));
                };
                if let Some(msg) = handle_line(&raw, pending).await {
                    write_msg(stdout, &msg).await?;
                }
            }
        }
    }
}

async fn handle_line(raw: &str, pending: &mut JoinSet<Outgoing>) -> Option<Outgoing> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    tracing::debug!(incoming = trimmed, "recv");
    let request = match serde_json::from_str::<Incoming>(trimmed) {
        Ok(Incoming::Request(request)) => request,
        Ok(Incoming::Notification(notification)) => {
            if notification.method == mcp::method::NOTIFICATIONS_INITIALIZED {
                tracing::info!("client completed initialization");
            }
            return None;
        }
        Err(e) => {
            tracing::warn!(error = %e, "malformed JSON-RPC message");
            return Some(Outgoing::parse_error());
        }
    };
    Some(match request.method.as_str() {
        mcp::method::INITIALIZE => Outgoing::ok(request.id, initialize_result()),
        mcp::method::PING => Outgoing::ok(request.id, serde_json::json!({})),
        mcp::method::TOOLS_LIST => Outgoing::ok(request.id, tools_list_result()),
        mcp::method::TOOLS_CALL => return handle_tools_call(request, pending).await,
        other => Outgoing::error(
            request.id,
            jsonrpc::METHOD_NOT_FOUND,
            format!("method not found: {other}"),
        ),
    })
}

fn initialize_result() -> mcp::InitializeResult {
    mcp::InitializeResult {
        protocol_version: mcp::PROTOCOL_VERSION.to_owned(),
        capabilities: mcp::ServerCapabilities {
            tools: mcp::ToolsCapability {
                list_changed: Some(false),
            },
        },
        server_info: mcp::Implementation {
            name: env!("CARGO_PKG_NAME").to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
    }
}

fn tools_list_result() -> mcp::ToolsListResult {
    mcp::ToolsListResult {
        tools: TOOL_SPECS.iter().map(|spec| spec.to_descriptor()).collect(),
    }
}

fn tool_result(result: Result<ToolPayload, ToolError>) -> CallToolResult {
    match result {
        Ok(payload) => payload.into(),
        Err(err) => err.into(),
    }
}

/// 参数结构错误走 INVALID_PARAMS，工具错误走 isError。挂载先登记，再分派等待。
async fn handle_tools_call(request: Request, pending: &mut JoinSet<Outgoing>) -> Option<Outgoing> {
    let params: ToolsCallParams =
        match serde_json::from_value(request.params.unwrap_or(Value::Null)) {
            Ok(params) => params,
            Err(e) => {
                return Some(Outgoing::error(
                    request.id,
                    jsonrpc::INVALID_PARAMS,
                    format!("invalid tools/call params: {e}"),
                ))
            }
        };
    tracing::debug!(tool = %params.name, "tools/call");
    let result = match params.name.as_str() {
        tool_name::MOUNT_PROJECT if pending.len() >= MAX_WAITERS => {
            ToolError::new("too many pending mount requests; retry later").into()
        }
        tool_name::MOUNT_PROJECT => match handlers::begin_mount(&params.arguments) {
            Err(err) => err.into(),
            Ok(wait) if wait.expired() => tool_result(wait.finish()),
            Ok(wait) => {
                pending.spawn(async move {
                    let result = tokio::task::spawn_blocking(move || wait.finish())
                        .await
                        .unwrap_or_else(|e| Err(ToolError::new(format!("mount wait failed: {e}"))));
                    Outgoing::ok(request.id, tool_result(result))
                });
                return None;
            }
        },
        tool_name::TRACE_CALLS => tool_result(callflow::dispatch(&params.arguments).await),
        name if is_lsp_tool(name) => {
            tool_result(handlers::lsp_dispatch(name, &params.arguments).await)
        }
        name => router::dispatch(name, &params.arguments),
    };
    Some(Outgoing::ok(request.id, result))
}

pub(crate) fn is_lsp_tool(name: &str) -> bool {
    matches!(
        name,
        tool_name::LSP_DEFINITION | tool_name::LSP_REFERENCES | tool_name::LSP_HOVER
    )
}

async fn write_msg(stdout: &mut BufWriter<Stdout>, msg: &Outgoing) -> std::io::Result<()> {
    let mut line = serde_json::to_string(msg).expect("outgoing message serializes");
    line.push('\n');
    stdout.write_all(line.as_bytes()).await?;
    stdout.flush().await
}
