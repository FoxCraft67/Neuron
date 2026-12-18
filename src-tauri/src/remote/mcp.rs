//! Embedded MCP server exposing remote workspace tools (`neuron --mcp-remote`) to CLI agents.
//!
//! Spawned by Claude Code / Codex as `neuron --mcp-remote --data-dir <dir> --thread <thread_id>`.
//! Instead of opening a second iroh endpoint, every `tools/call` forwards over the local control channel
//! (`control.rs`) to the running Neuron instance, which validates the active session and relays the operation
//! to the target device over its existing iroh connection.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::error::{AppError, AppResult};
use crate::remote::workspace::{GitOp, SearchMode, WorkspaceOp};

/// MCP server name seen by agents (tools appear as `mcp__neuron_remote__…` in Claude Code).
pub const SERVER_NAME: &str = "neuron_remote";
pub const TOOL_READ: &str = "remote_read";
pub const TOOL_WRITE: &str = "remote_write";
pub const TOOL_EDIT: &str = "remote_edit";
pub const TOOL_SEARCH: &str = "remote_search";
pub const TOOL_GIT: &str = "remote_git";
pub const TOOL_RUN: &str = "remote_run";

pub const READ_ONLY_TOOLS: [&str; 3] = [TOOL_READ, TOOL_SEARCH, TOOL_GIT];
pub const EDIT_TOOLS: [&str; 2] = [TOOL_WRITE, TOOL_EDIT];
pub const ALL_TOOLS: [&str; 6] = [TOOL_READ, TOOL_WRITE, TOOL_EDIT, TOOL_SEARCH, TOOL_GIT, TOOL_RUN];

const FLAG: &str = "--mcp-remote";
const DEFAULT_PROTOCOL: &str = "2025-06-18";

/// How an agent process launches the remote workspace MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMcpLaunch {
    pub command: PathBuf,
    pub args: Vec<String>,
}

impl RemoteMcpLaunch {
    pub fn new(exe: PathBuf, data_dir: &Path, thread_id: &str) -> Self {
        Self {
            command: exe,
            args: vec![
                FLAG.into(),
                "--data-dir".into(),
                data_dir.display().to_string(),
                "--thread".into(),
                thread_id.into(),
            ],
        }
    }
}

/// `main` hook: runs the remote workspace MCP server when launched with `--mcp-remote`.
pub fn entry_from_args() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == FLAG) {
        return None;
    }
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let (Some(data_dir), Some(thread_id)) = (value("--data-dir"), value("--thread")) else {
        eprintln!("usage: neuron --mcp-remote --data-dir <dir> --thread <thread_id>");
        return Some(2);
    };
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_env_filter(tracing_subscriber::EnvFilter::new("warn,neuron_lib=info"))
        .try_init();

    let data_dir = PathBuf::from(data_dir);
    // Match the app's language so error messages and server info use the user's locale.
    let db_path = data_dir.join("neuron.db");
    let lang = if db_path.is_file() {
        rusqlite::Connection::open_with_flags(&db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()
            .and_then(|conn| crate::app_settings::load(&conn).ok())
            .and_then(|s| s.language)
    } else {
        None
    };
    crate::i18n::set(lang.unwrap_or_else(crate::i18n::detect));

    let Ok(rt) = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build() else {
        eprintln!("failed to start async runtime");
        return Some(1);
    };
    match rt.block_on(serve_stdio_concurrent(data_dir, thread_id)) {
        Ok(()) => Some(0),
        Err(err) => {
            tracing::error!(%err, "mcp remote server failed");
            Some(1)
        }
    }
}

/// Concurrent stdio JSON-RPC loop: `tools/call` runs in parallel Tokio tasks with serialized stdout writes.
async fn serve_stdio_concurrent(data_dir: PathBuf, thread_id: String) -> AppResult<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(resp) = rx.recv().await {
            let mut bytes = serde_json::to_vec(&resp).unwrap_or_default();
            bytes.push(b'\n');
            if stdout.write_all(&bytes).await.is_err() || stdout.flush().await.is_err() {
                break;
            }
        }
    });

    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut tasks = tokio::task::JoinSet::new();
    while let Some(line) = lines.next_line().await? {
        while tasks.try_join_next().is_some() {}
        if line.trim().is_empty() {
            continue;
        }
        let message = match serde_json::from_str::<Value>(&line) {
            Ok(m) => m,
            Err(err) => {
                let _ = tx.send(error_response(Value::Null, -32700, &format!("parse error: {err}")));
                continue;
            }
        };
        let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
        if method == "tools/call" {
            let Some(id) = message.get("id").cloned() else { continue };
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            let dir = data_dir.clone();
            let tid = thread_id.clone();
            let tx = tx.clone();
            tasks.spawn(async move {
                let result = call_tool_async(&dir, &tid, &params).await;
                let _ = tx.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
            });
        } else if let Some(resp) = handle_sync(&message) {
            let _ = tx.send(resp);
        }
    }
    while tasks.join_next().await.is_some() {}
    drop(tx);
    let _ = writer.await;
    Ok(())
}

/// Serve JSON-RPC 2.0 requests line-by-line until stdin closes.
pub fn serve(
    rt: &tokio::runtime::Runtime,
    data_dir: &Path,
    thread_id: &str,
    input: impl BufRead,
    mut output: impl Write,
) -> AppResult<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(message) => handle(rt, data_dir, thread_id, &message),
            Err(err) => Some(error_response(Value::Null, -32700, &format!("parse error: {err}"))),
        };
        if let Some(response) = response {
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
    Ok(())
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn text_result(text: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

fn handle_sync(message: &Value) -> Option<Value> {
    let id = message.get("id").cloned()?;
    let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(DEFAULT_PROTOCOL),
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": {
                "name": SERVER_NAME,
                "title": crate::i18n::pick("Neuron — espace de travail distant", "Neuron — remote workspace"),
                "version": env!("CARGO_PKG_VERSION"),
            },
            "instructions": crate::i18n::pick(
                "Outils de fichiers, recherche, git et terminal exécutés sur l'appareil cible de ce chat.",
                "File, search, git and shell tools executed on this chat's target device.",
            ),
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        _ => Err((-32601, crate::tr!("méthode inconnue : {method}", "unknown method: {method}"))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, msg)) => error_response(id, code, &msg),
    })
}

pub fn handle(rt: &tokio::runtime::Runtime, data_dir: &Path, thread_id: &str, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned()?;
    let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
    if method == "tools/call" {
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = rt.block_on(call_tool_async(data_dir, thread_id, &params));
        return Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }
    handle_sync(message)
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": TOOL_READ,
            "description": "Read a UTF-8 file (numbered lines), batch `paths`, or list a directory on the target device.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File or directory path (default '.')." },
                    "paths": { "type": "array", "items": { "type": "string" }, "description": "Optional batch of paths (max 20)." },
                    "offset": { "type": "integer", "description": "1-based starting line." },
                    "limit": { "type": "integer", "description": "Max lines (default 400, max 2000)." }
                },
                "required": []
            }
        },
        {
            "name": TOOL_WRITE,
            "description": "Create or overwrite a text file on the target device.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }
        },
        {
            "name": TOOL_EDIT,
            "description": "Replace exact `old_text` with `new_text` in a file on the target device.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "old_text": { "type": "string" },
                    "new_text": { "type": "string" },
                    "replace_all": { "type": "boolean" }
                },
                "required": ["path", "old_text", "new_text"]
            }
        },
        {
            "name": TOOL_SEARCH,
            "description": "Search files on the target device (respects .gitignore). mode: glob or grep (optional regex, file_glob, include_hidden).",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["glob", "grep"] },
                    "pattern": { "type": "string" },
                    "path": { "type": "string" },
                    "case_insensitive": { "type": "boolean" },
                    "regex": { "type": "boolean" },
                    "include_hidden": { "type": "boolean" },
                    "file_glob": { "type": "string" },
                    "max_results": { "type": "integer" }
                },
                "required": ["mode", "pattern"]
            }
        },
        {
            "name": TOOL_GIT,
            "description": "Read-only git on the target device (works in Plan mode). op: status, diff (optional staged, path), log (optional limit, path), branch.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["status", "diff", "log", "branch"] },
                    "path": { "type": "string" },
                    "staged": { "type": "boolean" },
                    "limit": { "type": "integer" }
                },
                "required": ["op"]
            }
        },
        {
            "name": TOOL_RUN,
            "description": "Run a shell command on the target device (PowerShell on Windows, sh on Unix).",
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": { "type": "string" },
                    "cwd": { "type": "string" },
                    "timeout_secs": { "type": "integer" }
                },
                "required": ["command"]
            }
        }
    ])
}

/// Converts an MCP `tools/call` name + arguments into a typed [`WorkspaceOp`] and call timeout.
pub fn parse_tool_op(name: &str, args: &Value) -> AppResult<(WorkspaceOp, Duration)> {
    let req_str = |key: &str| -> AppResult<String> {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| AppError::Invalid(crate::tr!("argument manquant : {key}", "missing string argument: {key}")))
    };
    let opt_str = |key: &str| args.get(key).and_then(Value::as_str).map(str::to_string);
    let opt_usize = |key: &str| args.get(key).and_then(Value::as_u64).and_then(|v| usize::try_from(v).ok());
    let opt_u64 = |key: &str| args.get(key).and_then(Value::as_u64);
    let opt_bool = |key: &str| args.get(key).and_then(Value::as_bool);

    match name {
        TOOL_READ => {
            let paths = args.get("paths").and_then(Value::as_array).map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            });
            Ok((
                WorkspaceOp::Read {
                    path: opt_str("path").unwrap_or_else(|| ".".into()),
                    paths,
                    offset: opt_usize("offset"),
                    limit: opt_usize("limit"),
                },
                Duration::from_secs(90),
            ))
        }
        TOOL_WRITE => {
            Ok((WorkspaceOp::Write { path: req_str("path")?, content: req_str("content")? }, Duration::from_secs(90)))
        }
        TOOL_EDIT => Ok((
            WorkspaceOp::Edit {
                path: req_str("path")?,
                old_text: req_str("old_text")?,
                new_text: req_str("new_text")?,
                replace_all: opt_bool("replace_all"),
            },
            Duration::from_secs(90),
        )),
        TOOL_SEARCH => {
            let mode = match req_str("mode")?.as_str() {
                "glob" => SearchMode::Glob,
                "grep" => SearchMode::Grep,
                other => {
                    return Err(AppError::Invalid(crate::tr!(
                        "mode de recherche invalide : {other}",
                        "invalid search mode: {other}"
                    )));
                }
            };
            Ok((
                WorkspaceOp::Search {
                    mode,
                    pattern: req_str("pattern")?,
                    path: opt_str("path"),
                    case_insensitive: opt_bool("case_insensitive"),
                    max_results: opt_usize("max_results"),
                    regex: opt_bool("regex"),
                    include_hidden: opt_bool("include_hidden"),
                    file_glob: opt_str("file_glob"),
                },
                Duration::from_secs(90),
            ))
        }
        TOOL_GIT => {
            let git_op = match req_str("op")?.as_str() {
                "status" => GitOp::Status,
                "diff" => GitOp::Diff,
                "log" => GitOp::Log,
                "branch" => GitOp::Branch,
                other => {
                    return Err(AppError::Invalid(crate::tr!(
                        "opération git invalide : {other}",
                        "invalid git op: {other}"
                    )));
                }
            };
            Ok((
                WorkspaceOp::Git {
                    git_op,
                    path: opt_str("path"),
                    staged: opt_bool("staged"),
                    limit: opt_usize("limit"),
                },
                Duration::from_secs(45),
            ))
        }
        TOOL_RUN => {
            let timeout_secs = opt_u64("timeout_secs");
            // Stay above iroh's `timeout_secs + 15` so the remote timeout result propagates cleanly.
            let wait = Duration::from_secs(timeout_secs.unwrap_or(60).clamp(1, 300) + 35);
            Ok((WorkspaceOp::Run { command: req_str("command")?, cwd: opt_str("cwd"), timeout_secs }, wait))
        }
        other => Err(AppError::Invalid(crate::tr!("outil inconnu : {other}", "unknown tool: {other}"))),
    }
}

async fn call_tool_async(data_dir: &Path, thread_id: &str, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let (op, timeout) = match parse_tool_op(name, &args) {
        Ok(parsed) => parsed,
        Err(err) => return text_result(err.to_string(), true),
    };
    let payload = json!({ "threadId": thread_id, "op": op });
    let token = std::env::var(crate::control::MCP_TOKEN_ENV).ok().filter(|s| !s.is_empty());
    match crate::control::request_with_token(data_dir, "remote_workspace_op", payload, token, timeout).await {
        Ok(val) => {
            let text = val.get("text").and_then(Value::as_str).unwrap_or_default().to_string();
            let is_error = val.get("isError").and_then(Value::as_bool).unwrap_or(false);
            text_result(text, is_error)
        }
        Err(err) => text_result(err.to_string(), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_and_list_tools() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let init =
            handle(&rt, Path::new("."), "t1", &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" })).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], SERVER_NAME);

        let list =
            handle(&rt, Path::new("."), "t1", &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
        let names: Vec<&str> =
            list["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(names, ALL_TOOLS);
    }

    #[test]
    fn parses_tool_operations() {
        let (op, _) = parse_tool_op(TOOL_READ, &json!({ "path": "src/main.rs", "offset": 5, "limit": 20 })).unwrap();
        assert!(matches!(
            op,
            WorkspaceOp::Read { path, paths: None, offset: Some(5), limit: Some(20) } if path == "src/main.rs"
        ));

        let (op, _) = parse_tool_op(TOOL_READ, &json!({ "paths": ["a.rs", "b.rs"] })).unwrap();
        assert!(matches!(op, WorkspaceOp::Read { paths: Some(p), .. } if p == ["a.rs", "b.rs"]));

        let (op, _) = parse_tool_op(TOOL_GIT, &json!({ "op": "diff", "staged": true, "path": "src" })).unwrap();
        assert!(matches!(op, WorkspaceOp::Git { git_op: GitOp::Diff, staged: Some(true), .. }));
        assert!(parse_tool_op(TOOL_GIT, &json!({ "op": "push" })).is_err());

        let (op, wait) = parse_tool_op(TOOL_RUN, &json!({ "command": "cargo test", "timeout_secs": 120 })).unwrap();
        assert!(matches!(op, WorkspaceOp::Run { command, timeout_secs: Some(120), .. } if command == "cargo test"));
        assert_eq!(wait, Duration::from_secs(155));

        assert!(parse_tool_op(TOOL_SEARCH, &json!({ "mode": "nope", "pattern": "x" })).is_err());
        assert!(parse_tool_op("unknown_tool", &json!({})).is_err());
    }
}
