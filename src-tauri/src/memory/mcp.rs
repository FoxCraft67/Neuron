//! Embedded MCP server exposing Neuron to agents (stdio, JSON-RPC 2.0, one message per line): the global memory
//! (read, search, save, update, delete), the project's `.neuron/context.md` (read, rewrite), and read-only access
//! to the user's other Neuron chats (`neuron_chats`).
//!
//! Agents launch it as `neuron --mcp-memory --db <neuron.db> --memory-file <memory.md> [--agent <kind>]
//! [--project <dir>] [--thread <id>]`: the same executable as the app, so nothing else has to be installed. It opens
//! the shared SQLite database (WAL + busy timeout make it safe next to the running app) and keeps `memory.md` in sync.
//! Without `--project` (Antigravity registers it once, globally), the project is the server's working directory
//! when it holds a `.neuron/context.md`.

use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::{Memory, MemoryCategory, MemoryPaths, export, import_if_changed};
use crate::agents::events::{AgentKind, PlanTaskStatus, SubagentStatus, ThreadStatus};
use crate::agents::summary;
use crate::app_settings::{InterChatMode, InterChatScope, InterChatSettings};
use crate::db::{Db, chat, memories, projects, providers, subagents, threads, usage};
use crate::error::{AppError, AppResult};
use crate::interchat::{
    ChatsSendReply, ChatsStartReply, ChatsStopReply, ChatsWaitMultiReply, ChatsWaitReply, DEFAULT_WAIT_TIMEOUT_SEC,
    MAX_WAIT_MULTI_IDS, MAX_WAIT_TIMEOUT_SEC,
};
use crate::util::now_ms;

/// Name under which agents see the server (tools appear as `mcp__neuron__…` in Claude Code).
pub const SERVER_NAME: &str = "neuron";
/// Every pre-approved tool for the agents Neuron launches. Grouped tools with an `action` rather than one per
/// operation: their definitions sit in every request of every chat. `CHATS_SEND_TOOL` is deliberately excluded
/// so Claude Code asks the user for approval before sending messages to another chat.
pub const TOOL_NAMES: [&str; 5] = [MEMORY_TOOL, CONTEXT_TOOL, CHATS_TOOL, WORKSPACE_TOOL, GROUP_TOOL];
pub const MEMORY_TOOL: &str = "neuron_memory";
pub const CONTEXT_TOOL: &str = "neuron_project_context";
pub const CHATS_TOOL: &str = "neuron_chats";
pub const CHATS_SEND_TOOL: &str = "neuron_chats_send";
pub const WORKSPACE_TOOL: &str = "neuron_workspace";
/// Conversation and shared tasks of a group chat; only offered to its participants.
pub const GROUP_TOOL: &str = "neuron_group";
const FLAG: &str = "--mcp-memory";
const DEFAULT_PROTOCOL: &str = "2025-06-18";
/// Short ids shown to agents (UUID prefix, resolved back when unique).
const SHORT_ID: usize = 8;
const MAX_CONTEXT_BYTES: usize = 100 * 1024;
const MAX_CHAT_READ_CHARS: usize = 8_000;
const MAX_DIFF_CHARS: usize = 12_000;
const MAX_TOOL_OUTPUT_CHARS: usize = 12_000;

/// How an agent process launches the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpLaunch {
    pub command: PathBuf,
    pub args: Vec<String>,
}

impl McpLaunch {
    /// `project`: root of the chat's project (its `.neuron/context.md` becomes editable through the server).
    /// `thread`: calling chat's id (marked as "(this chat)" in `neuron_chats`).
    pub fn new(exe: PathBuf, paths: &MemoryPaths, agent: &str, project: Option<&Path>, thread: Option<&str>) -> Self {
        let mut args = vec![
            FLAG.into(),
            "--db".into(),
            paths.db_path.display().to_string(),
            "--memory-file".into(),
            paths.file_path.display().to_string(),
            "--agent".into(),
            agent.into(),
        ];
        if let Some(dir) = project {
            args.extend(["--project".into(), dir.display().to_string()]);
        }
        if let Some(id) = thread.filter(|s| !s.is_empty()) {
            args.extend(["--thread".into(), id.into()]);
        }
        Self { command: exe, args }
    }

    pub fn display(&self) -> String {
        let mut parts = vec![format!("\"{}\"", self.command.display())];
        parts.extend(self.args.iter().map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a.clone() }));
        parts.join(" ")
    }
}

/// What a server instance serves.
pub struct Server {
    pub paths: MemoryPaths,
    pub agent: String,
    /// Project root whose `.neuron/context.md` the tools read and write.
    pub project: Option<PathBuf>,
    /// Calling chat id (`--thread`), if launched for a specific chat.
    pub thread: Option<String>,
}

/// `main` hook: runs the MCP server when launched with `--mcp-memory`, returning the exit code.
pub fn entry_from_args() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == FLAG) {
        return None;
    }
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let (Some(db), Some(file)) = (value("--db"), value("--memory-file")) else {
        eprintln!(
            "usage: neuron --mcp-memory --db <neuron.db> --memory-file <memory.md> [--agent <kind>] [--project <dir>] [--thread <id>]"
        );
        return Some(2);
    };
    // Logs go to stderr: stdout is the protocol channel.
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_env_filter(tracing_subscriber::EnvFilter::new("warn,neuron_lib=info"))
        .try_init();
    let project = value("--project")
        .or_else(|| std::env::var(crate::agents::process::PROJECT_DIR_ENV).ok())
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok().filter(|d| d.join(crate::context::CONTEXT_REL).is_file()));
    let thread = value("--thread")
        .or_else(|| std::env::var(crate::agents::process::THREAD_ID_ENV).ok())
        .filter(|s| !s.trim().is_empty());
    let mut server = Server {
        paths: MemoryPaths { db_path: PathBuf::from(db), file_path: PathBuf::from(file) },
        agent: value("--agent").unwrap_or_else(|| "agent".into()),
        project,
        thread,
    };
    let db = match Db::open(&server.paths.db_path) {
        Ok(db) => db,
        Err(err) => {
            tracing::error!(%err, "mcp memory server failed to open db");
            return Some(1);
        }
    };
    let lang = db.blocking(|c| crate::app_settings::load(c)).ok().and_then(|s| s.language);
    crate::i18n::set(lang.unwrap_or_else(crate::i18n::detect));
    // Global MCP servers (Antigravity) may start without `--project` or `.neuron/context.md`: resolve cwd against
    // registered projects in SQLite so `neuron_project_context` and `InterChatScope::Project` still bind cleanly.
    if server.project.is_none()
        && let Ok(cwd) = std::env::current_dir()
    {
        let cwd_check = cwd.clone();
        if db.blocking(move |c| projects::id_by_path(c, &cwd_check)).ok().flatten().is_some() {
            server.project = Some(cwd);
        }
    }
    let Ok(rt) = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build() else {
        eprintln!("failed to start async runtime");
        return Some(1);
    };
    match rt.block_on(serve_stdio_concurrent(db, Arc::new(server))) {
        Ok(()) => Some(0),
        Err(err) => {
            tracing::error!(%err, "mcp memory server failed");
            Some(1)
        }
    }
}

/// Concurrent stdio JSON-RPC loop: `tools/call` runs in parallel blocking tasks so a long `wait` never blocks
/// `neuron_memory` or `neuron_chats`; stdout writes are serialized through an unbounded `mpsc` channel.
async fn serve_stdio_concurrent(db: Db, server: Arc<Server>) -> AppResult<()> {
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
            let db = db.clone();
            let srv = Arc::clone(&server);
            let tx = tx.clone();
            tasks.spawn(async move {
                let res = tokio::task::spawn_blocking(move || call_tool(&db, &srv, &params))
                    .await
                    .unwrap_or_else(|e| text_result(crate::tr!("Erreur : {e}", "Error: {e}"), true));
                let _ = tx.send(json!({ "jsonrpc": "2.0", "id": id, "result": res }));
            });
        } else if let Some(response) = handle(&db, &server, &message) {
            let _ = tx.send(response);
        }
    }
    while tasks.join_next().await.is_some() {}
    drop(tx);
    let _ = writer.await;
    Ok(())
}

/// Serve requests until stdin closes.
pub fn serve(server: &Server, input: impl BufRead, mut output: impl Write) -> AppResult<()> {
    let db = Db::open(&server.paths.db_path)?;
    // Same language as the app (memory.md headings, messages to the agent).
    #[cfg(not(test))]
    {
        let lang = db.blocking(|c| crate::app_settings::load(c)).ok().and_then(|s| s.language);
        crate::i18n::set(lang.unwrap_or_else(crate::i18n::detect));
    }
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(message) => handle(&db, server, &message),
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

/// One JSON-RPC message → optional response (notifications get none).
pub fn handle(db: &Db, server: &Server, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let id = id?; // notifications (initialized, cancelled…) need no answer
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(DEFAULT_PROTOCOL),
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": SERVER_NAME, "title": crate::i18n::pick("Neuron — mémoire et contexte de projet", "Neuron — memory and project context"), "version": env!("CARGO_PKG_VERSION") },
            // One line: agents launched by Neuron get the full explanation in their instructions.
            "instructions": crate::i18n::pick(
                "Mémoire globale de l'utilisateur (partagée par ses agents IA) et contexte de projet Neuron.",
                "The user's global memory (shared by their AI agents) and Neuron project context.",
            ),
        })),
        "ping" => Ok(json!({})),
        "tools/list" => {
            let inter_chat = db.blocking(|c| crate::app_settings::load(c)).map(|s| s.inter_chat).unwrap_or_default();
            let with_chats = inter_chat.mode != InterChatMode::Off;
            let with_chats_send = allows_chats_send(&inter_chat, &server.agent);
            let thread = server.thread.clone().unwrap_or_default();
            let in_group = db.blocking(|c| crate::db::groups::group_of(c, &thread)).ok().flatten().is_some();
            let mut tools = tool_definitions(server.project.is_some(), with_chats, with_chats_send);
            if let Some(list) = tools.as_array_mut().filter(|_| in_group) {
                list.push(group_tool_definition());
            }
            Ok(json!({ "tools": tools }))
        }
        "tools/call" => Ok(call_tool(db, server, &params)),
        _ => Err((-32601, crate::tr!("méthode inconnue : {method}", "unknown method: {method}"))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, msg)) => error_response(id, code, &msg),
    })
}

/// Whether `neuron_chats_send` is exposed to `agent` under `inter_chat` settings.
pub(crate) fn allows_chats_send(inter_chat: &InterChatSettings, agent: &str) -> bool {
    inter_chat.mode == InterChatMode::Send
        && (agent == AgentKind::ClaudeCode.as_str()
            || agent == AgentKind::Antigravity.as_str()
            || inter_chat.auto_send_cli)
}

/// Tool list; the project tool only when the server knows the project, `neuron_chats` when inter-chat is enabled,
/// and `neuron_chats_send` when sending is allowed for this agent.
pub fn tool_definitions(with_project: bool, with_chats: bool, with_chats_send: bool) -> Value {
    let categories: Vec<&str> = MemoryCategory::ALL.iter().map(|c| c.as_db()).collect();
    let statuses: Vec<&str> = ThreadStatus::ALL.iter().map(|s| s.as_str()).collect();
    let mut tools = vec![json!({
        "name": MEMORY_TOOL,
        "description": crate::i18n::pick(
            "Mémoire globale partagée. action : read (category?), search (query, limit?), save (category + content, \
             préférence/règle durable uniquement, jamais de secret), update (id + content?/category?), delete (id).",
            "Shared global memory. action: read (category?), search (query, limit?), save (category + content, \
             lasting preference/rule only, never secrets), update (id + content?/category?), delete (id).",
        ),
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["read", "search", "save", "update", "delete"] },
                "category": { "type": "string", "enum": categories },
                "query": { "type": "string" },
                "content": { "type": "string" },
                "id": { "type": "string" },
                "limit": { "type": "integer" },
            },
            "required": ["action"],
        },
    })];
    if with_project {
        tools.push(json!({
            "name": CONTEXT_TOOL,
            "description": crate::i18n::pick(
                "Fichier .neuron/context.md du projet. action : read, write (content complet), patch (old_text + \
                 new_text, replace_all?), append (content).",
                "Project .neuron/context.md file. action: read, write (full content), patch (old_text + new_text, \
                 replace_all?), append (content).",
            ),
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["read", "write", "patch", "append"] },
                    "content": { "type": "string" },
                    "old_text": { "type": "string" },
                    "new_text": { "type": "string" },
                    "replace_all": { "type": "boolean" },
                },
                "required": ["action"],
            },
        }));
    }
    if with_chats {
        tools.push(json!({
            "name": CHATS_TOOL,
            "description": crate::i18n::pick(
                "Consulte les autres chats Neuron (lecture seule). action : list (project?, agent?, status?, query?, \
                 limit?), read (id, turns?), search (query, limit?), diffs (id, path?), plan (id), subagents (id), \
                 tool_output (id, toolId), devices. Optionnel : device (appareil appairé).",
                "Inspects other Neuron chats (read-only). action: list (project?, agent?, status?, query?, limit?), \
                 read (id, turns?), search (query, limit?), diffs (id, path?), plan (id), subagents (id), \
                 tool_output (id, toolId), devices. Optional: device (paired device).",
            ),
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "read", "search", "diffs", "plan", "subagents", "tool_output", "devices"] },
                    "device": { "type": "string" },
                    "query": { "type": "string" },
                    "id": { "type": "string" },
                    "path": { "type": "string" },
                    "toolId": { "type": "string" },
                    "project": { "type": "string" },
                    "agent": { "type": "string", "enum": ["claude_code", "antigravity", "codex", "generic"] },
                    "status": { "type": "string", "enum": statuses },
                    "turns": { "type": "integer" },
                    "limit": { "type": "integer" },
                },
                "required": ["action"],
            },
        }));
    }
    if with_chats_send {
        tools.push(json!({
            "name": CHATS_SEND_TOOL,
            "description": crate::i18n::pick(
                "Pilote d'autres chats Neuron. action : send (id + text), start (agent + prompt, project?, title?, \
                 model?, permissionMode?, effort?), stop (id), wait (id ou ids + mode any|all, timeoutSec?). \
                 Optionnel : device (appareil appairé).",
                "Drives other Neuron chats. action: send (id + text), start (agent + prompt, project?, title?, \
                 model?, permissionMode?, effort?), stop (id), wait (id or ids + mode any|all, timeoutSec?). \
                 Optional: device (paired device).",
            ),
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["send", "start", "stop", "wait"] },
                    "device": { "type": "string" },
                    "id": { "type": "string" },
                    "ids": { "type": "array", "items": { "type": "string" } },
                    "mode": { "type": "string", "enum": ["any", "all"] },
                    "text": { "type": "string" },
                    "agent": { "type": "string", "enum": ["claude_code", "antigravity", "codex", "generic"] },
                    "prompt": { "type": "string" },
                    "project": { "type": "string" },
                    "title": { "type": "string" },
                    "model": { "type": "string" },
                    "permissionMode": { "type": "string", "enum": ["plan", "manual", "acceptEdits"] },
                    "effort": { "type": "string", "enum": ["minimal", "low", "medium", "high", "xhigh", "max", "ultra"] },
                    "timeoutSec": { "type": "integer" },
                },
                "required": ["action"],
            },
        }));
    }
    tools.push(json!({
        "name": WORKSPACE_TOOL,
        "description": crate::i18n::pick(
            "Vue d'ensemble Neuron (lecture seule). action : projects, active (chats en cours), usage (range? \
             day|week|month, thread?), overview (project? : git + fichiers récents).",
            "Neuron workspace overview (read-only). action: projects, active (running chats), usage (range? \
             day|week|month, thread?), overview (project?: git + recent files).",
        ),
        "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["projects", "active", "usage", "overview"] },
                "project": { "type": "string" },
                "range": { "type": "string", "enum": ["day", "week", "month"] },
                "thread": { "type": "string" },
            },
            "required": ["action"],
        },
    }));
    Value::Array(tools)
}

fn group_tool_definition() -> Value {
    json!({
        "name": GROUP_TOOL,
        "description": crate::i18n::pick(
            "Ton chat de groupe et ses tâches partagées. action : tasks, add_task (title, assignee?, files?), claim \
             (id, ou title pour une nouvelle tâche ; files = fichiers ou dossiers réservés), complete (id), release \
             (id), post (text : message immédiat), read (limit?).",
            "Your group chat and its shared tasks. action: tasks, add_task (title, assignee?, files?), claim (id, or \
             title for a new task; files = reserved files or folders), complete (id), release (id), post (text: \
             message right now), read (limit?).",
        ),
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["tasks", "add_task", "claim", "complete", "release", "post", "read"] },
                "id": { "type": "integer" },
                "title": { "type": "string" },
                "assignee": { "type": "string" },
                "files": { "type": "array", "items": { "type": "string" } },
                "text": { "type": "string" },
                "limit": { "type": "integer" },
            },
            "required": ["action"],
        },
    })
}

/// Runs in the app, which knows the caller from its session token.
fn group_tool(server: &Server, args: &Value) -> AppResult<String> {
    let data_dir = server
        .paths
        .db_path
        .parent()
        .ok_or_else(|| AppError::Other(crate::tr!("dossier de données introuvable", "data directory not found")))?;
    let answer = relay_control(data_dir, "group_op", args.clone(), Duration::from_secs(30))?;
    Ok(answer.as_str().unwrap_or_default().to_string())
}

/// `(tool, action)` → the operation. The former one-tool-per-operation names are still accepted.
fn operation(name: &str, args: &Value) -> Option<&'static str> {
    let action = args.get("action").and_then(Value::as_str).unwrap_or_default();
    Some(match (name, action) {
        (MEMORY_TOOL, "read") | ("neuron_memory_read", _) => "read",
        (MEMORY_TOOL, "search") | ("neuron_memory_search", _) => "search",
        (MEMORY_TOOL, "save") | ("neuron_memory_save", _) => "save",
        (MEMORY_TOOL, "update") | ("neuron_memory_update", _) => "update",
        (MEMORY_TOOL, "delete") | ("neuron_memory_delete", _) => "delete",
        (CONTEXT_TOOL, "read") | ("neuron_project_context_read", _) => "context_read",
        (CONTEXT_TOOL, "write" | "update") | ("neuron_project_context_update", _) => "context_write",
        (CONTEXT_TOOL, "patch") => "context_patch",
        (CONTEXT_TOOL, "append") => "context_append",
        (CHATS_TOOL, "list") => "chats_list",
        (CHATS_TOOL, "read") => "chats_read",
        (CHATS_TOOL, "search") => "chats_search",
        (CHATS_TOOL, "diffs") => "chats_diffs",
        (CHATS_TOOL, "plan") => "chats_plan",
        (CHATS_TOOL, "subagents") => "chats_subagents",
        (CHATS_TOOL, "tool_output") => "chats_tool_output",
        (CHATS_TOOL, "devices") => "chats_devices",
        (CHATS_SEND_TOOL, "send") => "chats_send",
        (CHATS_SEND_TOOL, "start") => "chats_start",
        (CHATS_SEND_TOOL, "stop") => "chats_stop",
        (CHATS_SEND_TOOL, "wait") => "chats_wait",
        (GROUP_TOOL, _) => "group",
        (WORKSPACE_TOOL, "projects") => "workspace_projects",
        (WORKSPACE_TOOL, "active") => "workspace_active",
        (WORKSPACE_TOOL, "usage") => "workspace_usage",
        (WORKSPACE_TOOL, "overview") => "workspace_overview",
        _ => return None,
    })
}

fn text_result(text: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

pub(crate) fn short(id: &str) -> &str {
    id.get(..SHORT_ID).unwrap_or(id)
}

/// Full id of a memory from its (short) id.
fn resolve_id(conn: &Connection, id: &str) -> AppResult<String> {
    let id = id.trim().trim_matches(['[', ']']);
    if id.is_empty() {
        return Err(AppError::Invalid(crate::tr!("identifiant manquant", "missing id")));
    }
    let matches: Vec<String> = memories::list(conn)?.into_iter().map(|m| m.id).filter(|m| m.starts_with(id)).collect();
    match matches.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(AppError::NotFound(crate::tr!("aucun souvenir avec l'identifiant {id}", "no memory with id {id}"))),
        _ => Err(AppError::Invalid(crate::tr!("identifiant ambigu : {id}", "ambiguous id: {id}"))),
    }
}

/// Memories by category, each with its short id.
fn render_with_ids(items: &[Memory]) -> String {
    let mut out = String::new();
    for category in MemoryCategory::ALL {
        let in_cat: Vec<&Memory> = items.iter().filter(|m| m.category == category).collect();
        if in_cat.is_empty() {
            continue;
        }
        out.push_str(&format!("## {}\n\n", category.label()));
        for m in in_cat {
            out.push_str(&format!("- [{}] {}\n", short(&m.id), m.content.replace('\n', "\n  ")));
        }
        out.push('\n');
    }
    out.trim_end().to_string()
}

fn err_result(err: AppError) -> Value {
    text_result(crate::tr!("Erreur : {err}", "Error: {err}"), true)
}

fn parse_category_arg(args: &Value) -> AppResult<Option<MemoryCategory>> {
    let Some(raw) = args.get("category").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    MemoryCategory::try_from_db(raw).map(Some).ok_or_else(|| {
        let valid: Vec<&str> = MemoryCategory::ALL.iter().map(|c| c.as_db()).collect();
        AppError::Invalid(crate::tr!(
            "catégorie invalide : « {raw} » (valides : {})",
            "invalid category: “{raw}” (valid: {})",
            valid.join(", ")
        ))
    })
}

fn call_tool(db: &Db, server: &Server, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let Some(op) = operation(name, &args) else {
        let action = args.get("action").and_then(Value::as_str).unwrap_or_default();
        return text_result(
            crate::tr!(
                "Erreur : outil ou action inconnus ({name} {action})",
                "Error: unknown tool or action ({name} {action})"
            ),
            true,
        );
    };
    if op == "group" {
        return match group_tool(server, &args) {
            Ok(text) => text_result(text, false),
            Err(err) => err_result(err),
        };
    }
    if op.starts_with("context_") {
        return match project_tool(server.project.as_deref(), op, &args) {
            Ok(text) => text_result(text, false),
            Err(err) => err_result(err),
        };
    }
    if op.starts_with("workspace_") {
        return match workspace_tool(db, server, op, &args) {
            Ok(text) => text_result(text, false),
            Err(err) => err_result(err),
        };
    }
    if op == "chats_devices" {
        return match chats_devices(db) {
            Ok(text) => text_result(text, false),
            Err(err) => err_result(err),
        };
    }
    if op.starts_with("chats_") && args.get("device").and_then(Value::as_str).is_some_and(|d| !d.trim().is_empty()) {
        return match remote_chats_tool(db, server, op, &args) {
            Ok(text) => text_result(text, false),
            Err(err) => err_result(err),
        };
    }
    if matches!(op, "chats_send" | "chats_start" | "chats_stop" | "chats_wait") {
        return match chats_send_tool(db, server, op, &args) {
            Ok(text) => text_result(text, false),
            Err(err) => err_result(err),
        };
    }
    if op.starts_with("chats_") {
        return match chats_tool(db, server, op, &args) {
            Ok(text) => text_result(text, false),
            Err(err) => err_result(err),
        };
    }
    let file = server.paths.file_path.clone();
    let source = format!("agent:{}", server.agent);
    let outcome: AppResult<String> = db.blocking(move |c| {
        if matches!(op, "save" | "update" | "delete") {
            return super::with_write_tx(c, |tx| {
                // Edits made in memory.md since the last sync are seen before mutating.
                super::import_if_changed_in_tx(tx, &file, now_ms())?;
                match op {
                    "save" => {
                        let category = parse_category_arg(&args)?.unwrap_or(MemoryCategory::Other);
                        let content = args.get("content").and_then(Value::as_str).unwrap_or_default();
                        // `content` is no longer required by the schema (one tool for every action).
                        if content.trim().is_empty() {
                            return Err(AppError::Invalid(crate::tr!("content manquant", "missing content")));
                        }
                        let duplicate = memories::list(tx)?
                            .into_iter()
                            .any(|m| m.content.trim().eq_ignore_ascii_case(content.trim()));
                        if duplicate {
                            return Ok(crate::tr!(
                                "Déjà en mémoire, rien à ajouter.",
                                "Already in memory, nothing to add."
                            ));
                        }
                        let saved = memories::insert(tx, category, content, &source, now_ms())?;
                        export(tx, &file)?;
                        Ok(crate::tr!(
                            "Enregistré [{}] dans « {} » : {}",
                            "Saved [{}] in “{}”: {}",
                            short(&saved.id),
                            saved.category.label(),
                            saved.content
                        ))
                    }
                    "update" => {
                        let id = resolve_id(tx, args.get("id").and_then(Value::as_str).unwrap_or_default())?;
                        let current = memories::get(tx, &id)?.ok_or_else(|| AppError::NotFound(id.clone()))?;
                        let category = parse_category_arg(&args)?.unwrap_or(current.category);
                        let content =
                            args.get("content").and_then(Value::as_str).unwrap_or(&current.content).to_string();
                        let saved = memories::update(tx, &id, category, &content, now_ms())?;
                        export(tx, &file)?;
                        Ok(crate::tr!(
                            "Modifié [{}] dans « {} » : {}",
                            "Updated [{}] in “{}”: {}",
                            short(&saved.id),
                            saved.category.label(),
                            saved.content
                        ))
                    }
                    "delete" => {
                        let id = resolve_id(tx, args.get("id").and_then(Value::as_str).unwrap_or_default())?;
                        let current = memories::get(tx, &id)?.ok_or_else(|| AppError::NotFound(id.clone()))?;
                        memories::delete(tx, &id)?;
                        export(tx, &file)?;
                        Ok(crate::tr!("Supprimé : {}", "Deleted: {}", current.content))
                    }
                    _ => unreachable!(),
                }
            });
        }
        // Edits made in memory.md since the last sync are seen by the agent.
        import_if_changed(c, &file, now_ms())?;
        match op {
            "read" => {
                let wanted = parse_category_arg(&args)?;
                let all = memories::list(c)?;
                let filtered: Vec<_> = match wanted {
                    Some(cat) => all.into_iter().filter(|m| m.category == cat).collect(),
                    None => all,
                };
                if filtered.is_empty() {
                    return Ok(crate::tr!("La mémoire est vide pour l'instant.", "The memory is empty for now."));
                }
                Ok(render_with_ids(&filtered))
            }
            "search" => {
                let query = args.get("query").and_then(Value::as_str).unwrap_or_default();
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10).clamp(1, 50);
                let hits = memories::search(c, query, usize::try_from(limit).unwrap_or(10))?;
                if hits.is_empty() {
                    return Ok(crate::tr!(
                        "Aucun souvenir ne correspond à « {query} ».",
                        "No memory matches “{query}”."
                    ));
                }
                Ok(hits
                    .iter()
                    .map(|h| {
                        format!(
                            "- [{}] ({}) {}",
                            short(&h.memory.id),
                            h.memory.category.label(),
                            h.memory.content.replace('\n', " ")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            other => Err(AppError::Invalid(crate::tr!("outil inconnu : {other}", "unknown tool: {other}"))),
        }
    });
    match outcome {
        Ok(text) => text_result(text, false),
        Err(err) => err_result(err),
    }
}

fn project_tool(project: Option<&Path>, name: &str, args: &Value) -> AppResult<String> {
    let root = project.ok_or_else(|| {
        AppError::Invalid(crate::tr!(
            "ce chat n'est pas rattaché à un projet Neuron",
            "this chat is not attached to a Neuron project"
        ))
    })?;
    match name {
        "context_read" => {
            Ok(crate::context::read_context(root)?.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
                crate::tr!(
                    "Le fichier .neuron/context.md est vide ou absent.",
                    "The .neuron/context.md file is empty or missing."
                )
            }))
        }
        "context_write" => {
            let content = args.get("content").and_then(Value::as_str).unwrap_or_default();
            if content.trim().is_empty() {
                return Err(AppError::Invalid(crate::tr!(
                    "contenu vide : le fichier n'a pas été modifié",
                    "empty content: the file was not changed"
                )));
            }
            if content.len() > MAX_CONTEXT_BYTES {
                return Err(AppError::Invalid(crate::tr!(
                    "contenu trop long (100 Ko max)",
                    "content too long (100 KB max)"
                )));
            }
            crate::context::write_context(root, content)?;
            Ok(crate::tr!(
                "{} mis à jour ({} lignes).",
                "{} updated ({} lines).",
                crate::context::CONTEXT_REL,
                content.lines().count()
            ))
        }
        "context_patch" => {
            let old_text = args.get("old_text").and_then(Value::as_str).unwrap_or_default();
            let new_text = args
                .get("new_text")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::Invalid(crate::tr!("new_text manquant", "missing new_text")))?;
            if old_text.is_empty() {
                return Err(AppError::Invalid(crate::tr!("old_text manquant", "missing old_text")));
            }
            let replace_all = args.get("replace_all").and_then(Value::as_bool).unwrap_or(false);
            let before = crate::context::read_context(root)?.ok_or_else(|| {
                AppError::NotFound(crate::tr!(
                    "le fichier .neuron/context.md n'existe pas encore",
                    ".neuron/context.md does not exist yet"
                ))
            })?;
            let count = before.matches(old_text).count();
            if count == 0 {
                return Err(AppError::Invalid(crate::tr!(
                    "old_text introuvable dans .neuron/context.md",
                    "old_text not found in .neuron/context.md"
                )));
            }
            if count > 1 && !replace_all {
                return Err(AppError::Invalid(crate::tr!(
                    "{count} occurrences trouvées : fournis plus de contexte ou passe replace_all: true",
                    "{count} matches found: provide more context or set replace_all: true"
                )));
            }
            let after =
                if replace_all { before.replace(old_text, new_text) } else { before.replacen(old_text, new_text, 1) };
            if after.len() > MAX_CONTEXT_BYTES {
                return Err(AppError::Invalid(crate::tr!(
                    "contenu résultant trop long (100 Ko max)",
                    "resulting content too long (100 KB max)"
                )));
            }
            crate::context::write_context(root, &after)?;
            let n = if replace_all { count } else { 1 };
            Ok(crate::tr!(
                "{} patché ({n} remplacement(s), {} lignes).",
                "{} patched ({n} replacement(s), {} lines).",
                crate::context::CONTEXT_REL,
                after.lines().count()
            ))
        }
        "context_append" => {
            let addition = args.get("content").and_then(Value::as_str).unwrap_or_default();
            if addition.trim().is_empty() {
                return Err(AppError::Invalid(crate::tr!(
                    "contenu vide : rien à ajouter",
                    "empty content: nothing to append"
                )));
            }
            let existing = crate::context::read_context(root)?.unwrap_or_default();
            let mut next = existing;
            if !next.is_empty() && !next.ends_with('\n') {
                next.push('\n');
            }
            if !next.is_empty() && !next.ends_with("\n\n") && !addition.starts_with('\n') {
                next.push('\n');
            }
            next.push_str(addition);
            if !next.ends_with('\n') {
                next.push('\n');
            }
            if next.len() > MAX_CONTEXT_BYTES {
                return Err(AppError::Invalid(crate::tr!(
                    "contenu résultant trop long (100 Ko max)",
                    "resulting content too long (100 KB max)"
                )));
            }
            crate::context::write_context(root, &next)?;
            Ok(crate::tr!(
                "{} complété ({} lignes au total).",
                "{} appended ({} lines total).",
                crate::context::CONTEXT_REL,
                next.lines().count()
            ))
        }
        other => Err(AppError::Invalid(crate::tr!("outil inconnu : {other}", "unknown tool: {other}"))),
    }
}

/// Pure-Rust civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

/// Current local timezone offset from UTC in seconds, queried once per call.
fn local_tz_offset_secs(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT CAST(strftime('%s', 'now', 'localtime') AS INTEGER) - CAST(strftime('%s', 'now') AS INTEGER)",
        [],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
}

/// Formats Unix ms into `YYYY-MM-DD HH:MM` in pure Rust using `tz_offset_secs`.
fn format_timestamp_ms(ms: i64, tz_offset_secs: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let local_secs = (ms / 1000).saturating_add(tz_offset_secs);
    let days = local_secs.div_euclid(86_400);
    let secs_of_day = local_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}")
}

fn format_tokens_short(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn workspace_tool(db: &Db, server: &Server, op: &str, args: &Value) -> AppResult<String> {
    let server_project = server.project.clone();
    match op {
        "workspace_projects" => db.blocking(move |c| {
            let settings = crate::app_settings::load(c)?;
            let mut list = projects::list(c)?;
            if settings.inter_chat.mode == InterChatMode::Off || settings.inter_chat.scope == InterChatScope::Project {
                let scope = resolve_scope(c, InterChatScope::Project, server_project.as_deref())?;
                list.retain(|p| scope.allows(Some(&p.id)));
            }
            if list.is_empty() {
                return Ok(crate::tr!("Aucun projet enregistré.", "No registered projects."));
            }
            let lines: Vec<String> = list
                .iter()
                .map(|p| {
                    let active = if p.active_count > 0 {
                        crate::tr!(", {} actif(s)", ", {} active", p.active_count)
                    } else {
                        String::new()
                    };
                    format!("- [{}] {} — {} ({} chat(s){})", short(&p.id), p.name, p.path, p.thread_count, active)
                })
                .collect();
            Ok(lines.join("\n"))
        }),
        "workspace_active" => db.blocking(move |c| {
            let settings = crate::app_settings::load(c)?;
            if settings.inter_chat.mode == InterChatMode::Off {
                return Err(AppError::Invalid(crate::tr!(
                    "accès aux autres chats désactivé dans les paramètres de Neuron",
                    "inter-chat disabled in Neuron's settings"
                )));
            }
            let scope = resolve_scope(c, settings.inter_chat.scope, server_project.as_deref())?;
            let active: Vec<_> =
                threads::list_active(c)?.into_iter().filter(|t| scope.allows(t.project_id.as_deref())).collect();
            if active.is_empty() {
                return Ok(crate::tr!("Aucun chat actif en ce moment.", "No active chats right now."));
            }
            let tz = local_tz_offset_secs(c);
            let lines: Vec<String> = active
                .iter()
                .map(|t| {
                    let mut meta = vec![agent_label(t.agent).to_string()];
                    if let Some(proj) = &t.project_name {
                        meta.push(crate::tr!("projet {proj}", "project {proj}"));
                    }
                    meta.push(status_label(t.status).to_string());
                    let dt = format_timestamp_ms(t.updated_at, tz);
                    if !dt.is_empty() {
                        meta.push(dt);
                    }
                    format!("[{}] {} — {}", short(&t.id), display_title(&t.title), meta.join(" · "))
                })
                .collect();
            Ok(lines.join("\n"))
        }),
        "workspace_usage" => {
            let args = args.clone();
            db.blocking(move |c| {
                let settings = crate::app_settings::load(c)?;
                if let Some(raw_tid) =
                    args.get("thread").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                {
                    if settings.inter_chat.mode == InterChatMode::Off {
                        return Err(AppError::Invalid(crate::tr!(
                            "accès aux autres chats désactivé dans les paramètres de Neuron",
                            "inter-chat disabled in Neuron's settings"
                        )));
                    }
                    let scope = resolve_scope(c, settings.inter_chat.scope, server_project.as_deref())?;
                    let tid = resolve_thread_id(c, raw_tid, &scope)?;
                    let t = threads::get(c, &tid)?.ok_or_else(|| {
                        AppError::NotFound(crate::tr!("chat introuvable : {tid}", "chat not found: {tid}"))
                    })?;
                    let mut out = vec![format!(
                        "[{}] {} — {} · {}",
                        short(&t.id),
                        display_title(&t.title),
                        agent_label(t.agent),
                        t.model.as_deref().unwrap_or("-")
                    )];
                    out.push(crate::tr!(
                        "Tokens : {} · Coût : ${:.4}",
                        "Tokens: {} · Cost: ${:.4}",
                        format_tokens_short(t.tokens),
                        t.cost_usd
                    ));
                    if let Some(ctx) = t.context_tokens {
                        let win =
                            t.context_window.map(|w| format!(" / {}", format_tokens_short(w))).unwrap_or_default();
                        out.push(crate::tr!("Contexte : {}{win}", "Context: {}{win}", format_tokens_short(ctx)));
                    }
                    return Ok(out.join("\n"));
                }

                let range = match args.get("range").and_then(Value::as_str).map(str::trim).unwrap_or("week") {
                    "day" => usage::UsageRange::Day,
                    "week" => usage::UsageRange::Week,
                    "month" => usage::UsageRange::Month,
                    other => {
                        return Err(AppError::Invalid(crate::tr!(
                            "période invalide : « {other} » (day, week, month)",
                            "invalid range: “{other}” (day, week, month)"
                        )));
                    }
                };
                let now = now_ms();
                let rep = usage::report(c, range, now)?;
                let mut out = Vec::new();
                let total_tok = rep.totals.input + rep.totals.output;
                out.push(crate::tr!(
                    "Consommation ({:?}) : {} tokens (in {}, out {}, cache {}), ${:.4}, {} tours",
                    "Usage ({:?}): {} tokens (in {}, out {}, cache {}), ${:.4}, {} turns",
                    range,
                    format_tokens_short(total_tok),
                    format_tokens_short(rep.totals.input),
                    format_tokens_short(rep.totals.output),
                    format_tokens_short(rep.totals.cache_read),
                    rep.totals.cost_usd,
                    rep.totals.turns
                ));
                if !rep.by_agent.is_empty() {
                    out.push(crate::tr!("\nPar agent :", "\nBy agent:"));
                    for a in &rep.by_agent {
                        out.push(format!(
                            "- {} : {} tokens · ${:.4} · {} tours",
                            agent_label(a.agent),
                            format_tokens_short(a.sums.input + a.sums.output),
                            a.sums.cost_usd,
                            a.sums.turns
                        ));
                    }
                }
                let proj_scope = if settings.inter_chat.mode == InterChatMode::Off
                    || settings.inter_chat.scope == InterChatScope::Project
                {
                    Some(resolve_scope(c, InterChatScope::Project, server_project.as_deref())?)
                } else {
                    None
                };
                let visible_projects: Vec<_> = rep
                    .by_project
                    .iter()
                    .filter(|p| proj_scope.as_ref().is_none_or(|sc| sc.allows(p.project_id.as_deref())))
                    .take(5)
                    .collect();
                if !visible_projects.is_empty() {
                    out.push(crate::tr!("\nTop projets :", "\nTop projects:"));
                    for p in visible_projects {
                        out.push(format!(
                            "- {} : {} tokens · ${:.4}",
                            p.name,
                            format_tokens_short(p.sums.input + p.sums.output),
                            p.sums.cost_usd
                        ));
                    }
                }
                let quotas = providers::list_with_usage(c, now)?;
                let live_lines: Vec<String> = quotas
                    .iter()
                    .filter_map(|q| {
                        let live = q.live.as_ref()?;
                        let pct = (live.utilization * 100.0).round() as i64;
                        Some(format!("- {} ({}) : {}%", q.provider.label, q.provider.window_kind.as_str(), pct))
                    })
                    .collect();
                if !live_lines.is_empty() {
                    out.push(crate::tr!("\nQuotas live :", "\nLive quotas:"));
                    out.extend(live_lines);
                }
                Ok(out.join("\n"))
            })
        }
        "workspace_overview" => {
            let raw_proj = args.get("project").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            let (name, root) = if let Some(needle) = raw_proj {
                let needle_owned = needle.to_string();
                db.blocking(move |c| {
                    let settings = crate::app_settings::load(c)?;
                    let pid = resolve_project_filter(c, &needle_owned)?.ok_or_else(|| {
                        AppError::NotFound(crate::tr!(
                            "projet introuvable : {needle_owned}",
                            "project not found: {needle_owned}"
                        ))
                    })?;
                    if settings.inter_chat.mode == InterChatMode::Off
                        || settings.inter_chat.scope == InterChatScope::Project
                    {
                        let scope = resolve_scope(c, InterChatScope::Project, server_project.as_deref())?;
                        if !scope.allows(Some(&pid)) {
                            return Err(AppError::NotFound(crate::tr!(
                                "projet introuvable : {needle_owned}",
                                "project not found: {needle_owned}"
                            )));
                        }
                    }
                    let proj = projects::get(c, &pid)?.ok_or_else(|| {
                        AppError::NotFound(crate::tr!(
                            "projet introuvable : {needle_owned}",
                            "project not found: {needle_owned}"
                        ))
                    })?;
                    Ok((proj.name, PathBuf::from(proj.path)))
                })?
            } else if let Some(dir) = server.project.as_ref() {
                let n = dir.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| "project".into());
                (n, dir.clone())
            } else {
                return Err(AppError::Invalid(crate::tr!(
                    "argument project requis hors d'un projet",
                    "project argument required outside a project"
                )));
            };
            if !root.is_dir() {
                return Err(AppError::NotFound(crate::tr!(
                    "dossier introuvable : {}",
                    "folder not found: {}",
                    root.display()
                )));
            }
            let mut out = vec![format!("{name} — {}", root.display())];
            if let Some(git) = crate::context::git_snapshot(&root) {
                if let Some(branch) = git.branch {
                    out.push(crate::tr!("Branche : {branch}", "Branch: {branch}"));
                }
                if git.changed.is_empty() {
                    out.push(crate::tr!("Git : arbre propre", "Git: clean working tree"));
                } else {
                    out.push(crate::tr!("Modifications ({}) :", "Uncommitted changes ({}):", git.changed.len()));
                    for line in git.changed.iter().take(20) {
                        out.push(format!("  {line}"));
                    }
                }
                if !git.recent_commits.is_empty() {
                    out.push(crate::tr!("Derniers commits :", "Recent commits:"));
                    for line in &git.recent_commits {
                        out.push(format!("  {line}"));
                    }
                }
            }
            let recent = crate::context::recent_files(&root);
            if !recent.is_empty() {
                out.push(crate::tr!("Fichiers récents :", "Recent files:"));
                for f in &recent {
                    out.push(format!("  {}", f.path));
                }
            }
            Ok(out.join("\n"))
        }
        other => Err(AppError::Invalid(crate::tr!("outil inconnu : {other}", "unknown tool: {other}"))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChatScope {
    All,
    Project(String),
    WithoutProject,
    Empty,
}

impl ChatScope {
    fn allows(&self, project_id: Option<&str>) -> bool {
        match self {
            ChatScope::All => true,
            ChatScope::Project(pid) => project_id == Some(pid.as_str()),
            ChatScope::WithoutProject => project_id.is_none(),
            ChatScope::Empty => false,
        }
    }
}

fn resolve_scope(conn: &Connection, scope: InterChatScope, project: Option<&Path>) -> AppResult<ChatScope> {
    match scope {
        InterChatScope::All => Ok(ChatScope::All),
        InterChatScope::Project => match project {
            Some(path) => match projects::id_by_path(conn, path)? {
                Some(id) => Ok(ChatScope::Project(id)),
                None => Ok(ChatScope::Empty),
            },
            None => Ok(ChatScope::WithoutProject),
        },
    }
}

pub(crate) fn agent_label(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::ClaudeCode => "Claude Code",
        AgentKind::Antigravity => "Antigravity",
        AgentKind::Codex => "Codex",
        AgentKind::Generic => crate::i18n::pick("CLI générique", "Generic CLI"),
    }
}

fn status_label(status: ThreadStatus) -> &'static str {
    match status {
        ThreadStatus::Idle => crate::i18n::pick("inactif", "idle"),
        ThreadStatus::Starting => crate::i18n::pick("démarrage", "starting"),
        ThreadStatus::Thinking => crate::i18n::pick("réflexion", "thinking"),
        ThreadStatus::Reading => crate::i18n::pick("lecture", "reading"),
        ThreadStatus::Editing => crate::i18n::pick("édition", "editing"),
        ThreadStatus::Running => crate::i18n::pick("exécution", "running"),
        ThreadStatus::AwaitingApproval => crate::i18n::pick("en attente d'approbation", "awaiting approval"),
        ThreadStatus::Done => crate::i18n::pick("terminé", "done"),
        ThreadStatus::Error => crate::i18n::pick("erreur", "error"),
        ThreadStatus::Cancelled => crate::i18n::pick("annulé", "cancelled"),
    }
}

pub(crate) fn display_title(title: &str) -> &str {
    let t = title.trim();
    if t.is_empty() { crate::i18n::pick("Chat sans titre", "Untitled chat") } else { t }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cap_tail(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let prefix = "[…]\n";
    let keep = max_chars.saturating_sub(prefix.chars().count());
    let skip = count - keep;
    let start = text.char_indices().nth(skip).map_or(text.len(), |(i, _)| i);
    format!("{prefix}{}", &text[start..])
}

/// Full id of a chat from its (short) id, constrained by the active scope.
pub(crate) fn resolve_thread_id(conn: &Connection, raw: &str, scope: &ChatScope) -> AppResult<String> {
    let id = raw.trim().trim_matches(['[', ']']);
    if id.is_empty() {
        return Err(AppError::Invalid(crate::tr!("identifiant manquant", "missing id")));
    }
    let mut stmt =
        conn.prepare_cached("SELECT id, project_id FROM threads WHERE deleted_at IS NULL AND group_id IS NULL")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?;
    let mut matches = Vec::new();
    for row in rows {
        let (tid, pid) = row?;
        if !scope.allows(pid.as_deref()) {
            continue;
        }
        if tid == id {
            return Ok(tid);
        }
        if tid.starts_with(id) {
            matches.push(tid);
        }
    }
    match matches.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(AppError::NotFound(crate::tr!("aucun chat avec l'identifiant {id}", "no chat with id {id}"))),
        _ => Err(AppError::Invalid(crate::tr!("identifiant ambigu : {id}", "ambiguous id: {id}"))),
    }
}

/// Resolve a `project` filter (exact name, case-insensitive, or unique id prefix).
pub(crate) fn resolve_project_filter(conn: &Connection, raw: &str) -> AppResult<Option<String>> {
    let needle = raw.trim().trim_matches(['[', ']']);
    if needle.is_empty() {
        return Ok(None);
    }
    let all = projects::list(conn)?;
    if let Some(p) = all.iter().find(|p| p.name == needle) {
        return Ok(Some(p.id.clone()));
    }
    let lower = needle.to_lowercase();
    if let Some(p) = all.iter().find(|p| p.name.to_lowercase() == lower) {
        return Ok(Some(p.id.clone()));
    }
    let by_id: Vec<&projects::ProjectSummary> = all.iter().filter(|p| p.id.starts_with(needle)).collect();
    match by_id.as_slice() {
        [one] => Ok(Some(one.id.clone())),
        [] => Ok(None),
        _ => Err(AppError::Invalid(crate::tr!("projet ambigu : {needle}", "ambiguous project: {needle}"))),
    }
}

fn chats_tool(db: &Db, server: &Server, op: &str, args: &Value) -> AppResult<String> {
    let project = server.project.clone();
    let calling_thread = server.thread.clone();
    let op = op.to_string();
    let args = args.clone();
    db.blocking(move |c| {
        let settings = crate::app_settings::load(c)?;
        if settings.inter_chat.mode == InterChatMode::Off {
            return Err(AppError::Invalid(crate::tr!(
                "accès aux autres chats désactivé dans les paramètres de Neuron",
                "inter-chat disabled in Neuron's settings"
            )));
        }
        let scope = resolve_scope(c, settings.inter_chat.scope, project.as_deref())?;
        match op.as_str() {
            "chats_list" => chats_list(c, &scope, calling_thread.as_deref(), &args),
            "chats_read" => chats_read(c, &scope, calling_thread.as_deref(), &args),
            "chats_search" => chats_search(c, &scope, &args),
            "chats_diffs" => chats_diffs(c, &scope, &args),
            "chats_plan" => chats_plan(c, &scope, &args),
            "chats_subagents" => chats_subagents(c, &scope, &args),
            "chats_tool_output" => chats_tool_output(c, &scope, &args),
            other => Err(AppError::Invalid(crate::tr!("outil inconnu : {other}", "unknown tool: {other}"))),
        }
    })
}

pub(crate) fn chats_list(
    conn: &Connection,
    scope: &ChatScope,
    calling_thread: Option<&str>,
    args: &Value,
) -> AppResult<String> {
    let empty_msg = || Ok(crate::tr!("Aucun chat trouvé.", "No chats found."));
    let limit = args.get("limit").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(20).min(50);
    if limit == 0 {
        return empty_msg();
    }

    let agent_filter =
        if let Some(raw_agent) = args.get("agent").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            let parsed = AgentKind::ALL.into_iter().find(|k| k.as_str() == raw_agent).ok_or_else(|| {
                AppError::Invalid(crate::tr!("agent inconnu : {raw_agent}", "unknown agent: {raw_agent}"))
            })?;
            Some(parsed)
        } else {
            None
        };
    let status_filter =
        if let Some(raw_status) = args.get("status").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            let parsed = ThreadStatus::ALL.into_iter().find(|s| s.as_str() == raw_status).ok_or_else(|| {
                AppError::Invalid(crate::tr!("statut inconnu : {raw_status}", "unknown status: {raw_status}"))
            })?;
            Some(parsed)
        } else {
            None
        };

    let mut project_id: Option<String> = None;
    let mut only_without_project = false;
    if let Some(raw_proj) = args.get("project").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        let Some(pid) = resolve_project_filter(conn, raw_proj)? else {
            return empty_msg();
        };
        if !scope.allows(Some(&pid)) {
            return empty_msg();
        }
        project_id = Some(pid);
    } else {
        match scope {
            ChatScope::All => {}
            ChatScope::Project(pid) => project_id = Some(pid.clone()),
            ChatScope::WithoutProject => only_without_project = true,
            ChatScope::Empty => return empty_msg(),
        }
    }

    let needle =
        args.get("query").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);

    // Single lightweight query: no `token_usage` table aggregation and no per-row N+1 queries.
    let mut sql = String::from(
        "SELECT t.id, p.name, t.agent, t.title, t.status, t.updated_at,
                (SELECT m.content FROM messages m
                  WHERE m.thread_id = t.id AND m.role = 'assistant' AND TRIM(m.content) != ''
                  ORDER BY m.seq DESC LIMIT 1)
         FROM threads t
         LEFT JOIN projects p ON p.id = t.project_id
         WHERE t.deleted_at IS NULL AND t.group_id IS NULL AND t.archived_at IS NULL",
    );
    let mut params: Vec<rusqlite::types::Value> = Vec::new();
    if only_without_project {
        sql.push_str(" AND t.project_id IS NULL");
    } else if let Some(pid) = project_id {
        params.push(rusqlite::types::Value::Text(pid));
        sql.push_str(&format!(" AND t.project_id = ?{}", params.len()));
    }
    if let Some(agent) = agent_filter {
        params.push(rusqlite::types::Value::Text(agent.as_str().to_string()));
        sql.push_str(&format!(" AND t.agent = ?{}", params.len()));
    }
    if let Some(status) = status_filter {
        params.push(rusqlite::types::Value::Text(status.as_str().to_string()));
        sql.push_str(&format!(" AND t.status = ?{}", params.len()));
    }
    if let Some(ref q) = needle
        && q.is_ascii()
    {
        let escaped = q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        params.push(rusqlite::types::Value::Text(format!("%{escaped}%")));
        sql.push_str(&format!(" AND LOWER(t.title) LIKE ?{} ESCAPE '\\'", params.len()));
    }
    sql.push_str(" ORDER BY t.updated_at DESC");
    if needle.as_ref().is_none_or(|q| q.is_ascii()) {
        params.push(rusqlite::types::Value::Integer(i64::from(limit)));
        sql.push_str(&format!(" LIMIT ?{}", params.len()));
    }

    struct RowItem {
        id: String,
        project_name: Option<String>,
        agent: AgentKind,
        title: String,
        status: ThreadStatus,
        updated_at: i64,
        last_assistant: Option<String>,
    }
    let mut stmt = conn.prepare(&sql)?;
    let mut items: Vec<RowItem> = stmt
        .query_map(rusqlite::params_from_iter(params), |r| {
            Ok(RowItem {
                id: r.get(0)?,
                project_name: r.get(1)?,
                agent: r.get(2)?,
                title: r.get(3)?,
                status: r.get(4)?,
                updated_at: r.get(5)?,
                last_assistant: r.get(6)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    if let Some(q) = needle.filter(|s| !s.is_ascii()) {
        items.retain(|t| t.title.to_lowercase().contains(&q));
        items.truncate(limit as usize);
    }
    if items.is_empty() {
        return empty_msg();
    }
    let tz = local_tz_offset_secs(conn);
    let mut lines = Vec::with_capacity(items.len());
    for t in &items {
        let this_chat =
            if calling_thread == Some(t.id.as_str()) { crate::i18n::pick(" (ce chat)", " (this chat)") } else { "" };
        let mut meta = vec![agent_label(t.agent).to_string()];
        if let Some(proj) = &t.project_name {
            meta.push(crate::tr!("projet {proj}", "project {proj}"));
        }
        meta.push(status_label(t.status).to_string());
        let date = format_timestamp_ms(t.updated_at, tz);
        if !date.is_empty() {
            meta.push(date);
        }
        let summary_suffix = match t.last_assistant.as_deref() {
            Some(text) => {
                let (_, sum) = summary::turn_summary(text);
                if sum.is_empty() { String::new() } else { crate::tr!(" — résumé : {sum}", " — summary: {sum}") }
            }
            None => String::new(),
        };
        lines.push(format!(
            "[{}] {}{} — {}{}",
            short(&t.id),
            display_title(&t.title),
            this_chat,
            meta.join(" · "),
            summary_suffix
        ));
    }
    Ok(lines.join("\n"))
}

pub(crate) fn chats_read(
    conn: &Connection,
    scope: &ChatScope,
    calling_thread: Option<&str>,
    args: &Value,
) -> AppResult<String> {
    let raw_id = args.get("id").and_then(Value::as_str).unwrap_or_default();
    let id = resolve_thread_id(conn, raw_id, scope)?;
    let thread = threads::get(conn, &id)?
        .ok_or_else(|| AppError::NotFound(crate::tr!("chat introuvable : {id}", "chat not found: {id}")))?;
    let turns =
        args.get("turns").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(3).clamp(1, 20);

    let this_chat =
        if calling_thread == Some(thread.id.as_str()) { crate::i18n::pick(" (ce chat)", " (this chat)") } else { "" };
    let mut meta = vec![agent_label(thread.agent).to_string()];
    if let Some(proj) = &thread.project_name {
        meta.push(crate::tr!("projet {proj}", "project {proj}"));
    }
    meta.push(status_label(thread.status).to_string());
    if let Some(cwd) = thread.cwd.as_deref().filter(|s| !s.is_empty()) {
        meta.push(cwd.to_string());
    }
    let header =
        format!("[{}] {}{} — {}", short(&thread.id), display_title(&thread.title), this_chat, meta.join(" · "));

    let items = chat::history(conn, &id)?;
    let user_positions: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| matches!(item, chat::ChatItem::User { .. }).then_some(i))
        .collect();
    let start = if user_positions.len() > turns { user_positions[user_positions.len() - turns] } else { 0 };

    let mut blocks = Vec::new();
    let mut has_body = false;
    for item in &items[start..] {
        match item {
            chat::ChatItem::User { text, attachments, from, .. } => {
                has_body = true;
                let mut body = text.trim().to_string();
                if !attachments.is_empty() {
                    let names: Vec<&str> = attachments.iter().map(|a| a.name.as_str()).collect();
                    let note = crate::tr!("[pièces jointes : {}]", "[attachments: {}]", names.join(", "));
                    if body.is_empty() {
                        body = note;
                    } else {
                        body.push(' ');
                        body.push_str(&note);
                    }
                }
                if let Some(origin) = from {
                    let src = match origin.from_device.as_deref() {
                        Some(dev) if !origin.from_thread_id.is_empty() => {
                            format!("{dev} · [{}] {}", short(&origin.from_thread_id), display_title(&origin.from_title))
                        }
                        Some(dev) => format!("{dev} · {}", display_title(&origin.from_title)),
                        None if !origin.from_thread_id.is_empty() => {
                            format!("[{}] {}", short(&origin.from_thread_id), display_title(&origin.from_title))
                        }
                        None => display_title(&origin.from_title).to_string(),
                    };
                    let ag = agent_label(origin.from_agent);
                    blocks.push(crate::tr!(
                        "\nUtilisateur (depuis {src}, {ag}) : {body}",
                        "\nUser (from {src}, {ag}): {body}"
                    ));
                } else {
                    blocks.push(crate::tr!("\nUtilisateur : {body}", "\nUser: {body}"));
                }
            }
            chat::ChatItem::Text { text, .. } => {
                let clean = summary::strip_marker(text);
                let clean = clean.trim();
                if !clean.is_empty() {
                    has_body = true;
                    blocks.push(crate::tr!("Assistant : {clean}", "Assistant: {clean}"));
                }
            }
            chat::ChatItem::Tool { id: tool_id, name, activity, status, .. } => {
                has_body = true;
                let detail = activity.as_deref().map(one_line).filter(|a| !a.is_empty() && a != name);
                let state = match status {
                    chat::ToolStatus::Error => crate::i18n::pick(" (erreur)", " (error)"),
                    chat::ToolStatus::Denied => crate::i18n::pick(" (refusé)", " (denied)"),
                    _ => "",
                };
                let tid = short(tool_id);
                match detail {
                    Some(d) => blocks.push(format!("• {name}: {d}{state} [{tid}]")),
                    None => blocks.push(format!("• {name}{state} [{tid}]")),
                }
            }
            chat::ChatItem::Error { message, .. } => {
                has_body = true;
                let flat = one_line(message);
                blocks.push(crate::tr!("Erreur : {flat}", "Error: {flat}"));
            }
            chat::ChatItem::Command { name, .. } => {
                has_body = true;
                blocks.push(format!("• /{name}"));
            }
            chat::ChatItem::TaskNotification { summary, .. } => {
                has_body = true;
                let flat = one_line(summary);
                blocks.push(crate::tr!(
                    "• Tâche en arrière-plan terminée : {flat}",
                    "• Background task finished: {flat}"
                ));
            }
            chat::ChatItem::GroupPost { author, text, .. } => {
                has_body = true;
                blocks.push(format!("{} : {}", author.handle, text.trim()));
            }
            chat::ChatItem::GroupNotice { text, .. } => {
                has_body = true;
                blocks.push(format!("• {}", one_line(text)));
            }
            chat::ChatItem::Thinking { .. }
            | chat::ChatItem::Turn { .. }
            | chat::ChatItem::Permission { .. }
            | chat::ChatItem::TaskPlan { .. } => {}
        }
    }
    if !has_body {
        blocks.push(crate::tr!("(aucun message)", "(no messages)"));
    }
    // Preserve the metadata header even when a long conversation is tail-capped.
    let body_budget = MAX_CHAT_READ_CHARS.saturating_sub(header.chars().count() + 1).max(256);
    let body = cap_tail(&blocks.join("\n"), body_budget);
    Ok(format!("{header}\n{body}"))
}

pub(crate) fn chats_search(conn: &Connection, scope: &ChatScope, args: &Value) -> AppResult<String> {
    let query = args.get("query").and_then(Value::as_str).map(str::trim).unwrap_or_default();
    if query.is_empty() {
        return Err(AppError::Invalid(crate::tr!("query manquant", "missing query")));
    }
    let limit =
        args.get("limit").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(15).clamp(1, 30);
    if matches!(scope, ChatScope::Empty) {
        return Ok(crate::tr!("Aucun résultat pour « {query} ».", "No results for “{query}”."));
    }

    let mut lines = Vec::new();
    let mut seen_threads: HashSet<String> = HashSet::new();

    // Chats whose title matches (within scope).
    let mut title_filter = threads::ThreadFilter {
        title_query: Some(query.to_string()),
        include_archived: true,
        limit: limit as u32,
        ..Default::default()
    };
    let sql_project_scope = match scope {
        ChatScope::All => None,
        ChatScope::Project(pid) => {
            title_filter.project_id = Some(pid.clone());
            Some(Some(pid.as_str()))
        }
        ChatScope::WithoutProject => {
            title_filter.only_without_project = true;
            Some(None)
        }
        ChatScope::Empty => return Ok(crate::tr!("Aucun résultat pour « {query} ».", "No results for “{query}”.")),
    };
    for t in threads::list_filtered(conn, &title_filter)? {
        let kind = crate::i18n::pick("titre", "title");
        seen_threads.insert(t.id.clone());
        lines.push(format!(
            "[{}] {} ({kind}) — {} · {}",
            short(&t.id),
            display_title(&t.title),
            agent_label(t.agent),
            status_label(t.status),
        ));
    }

    // Full-text message hits (project scope pushed directly into SQL before LIMIT; deduplicated per thread).
    let msg_hits = chat::search_messages_scoped(conn, query, sql_project_scope, (limit * 3).min(100) as u32)?;
    let mut added_msg = 0usize;
    for h in msg_hits {
        if !seen_threads.insert(h.thread_id.clone()) {
            continue;
        }
        let snippet = one_line(&h.snippet).replace('\u{2}', "«").replace('\u{3}', "»");
        let role = if h.role == "user" {
            crate::i18n::pick("utilisateur", "user")
        } else {
            crate::i18n::pick("assistant", "assistant")
        };
        lines.push(format!("[{}] {} ({role}) : {}", short(&h.thread_id), display_title(&h.thread_title), snippet));
        added_msg += 1;
        if added_msg >= limit {
            break;
        }
    }

    if lines.is_empty() {
        return Ok(crate::tr!("Aucun résultat pour « {query} ».", "No results for “{query}”."));
    }
    Ok(lines.join("\n"))
}

pub(crate) fn chats_diffs(conn: &Connection, scope: &ChatScope, args: &Value) -> AppResult<String> {
    let raw_id = args.get("id").and_then(Value::as_str).unwrap_or_default();
    let id = resolve_thread_id(conn, raw_id, scope)?;
    let path_filter = args.get("path").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let mut stmt = conn.prepare_cached(
        "SELECT changes_json FROM tool_calls
          WHERE thread_id = ?1 AND changes_json IS NOT NULL
          ORDER BY seq ASC",
    )?;
    let raw_rows: Vec<String> = stmt.query_map([&id], |r| r.get::<_, String>(0))?.collect::<Result<_, _>>()?;
    let mut sections = Vec::new();
    let mut total_chars = 0usize;
    let mut truncated = false;
    for raw in raw_rows {
        let Ok(changes) = serde_json::from_str::<Vec<crate::agents::file_changes::FileChange>>(&raw) else {
            continue;
        };
        for ch in changes {
            if let Some(needle) = path_filter {
                let norm_path = ch.path.replace('\\', "/");
                let norm_needle = needle.replace('\\', "/");
                if !norm_path.contains(&norm_needle) {
                    continue;
                }
            }
            let block =
                format!("### {} ({}, +{} -{}) \n{}", ch.path, ch.kind, ch.added, ch.removed, ch.diff.trim_end());
            let len = block.chars().count();
            if total_chars + len > MAX_DIFF_CHARS {
                truncated = true;
                break;
            }
            total_chars += len + 2;
            sections.push(block);
        }
        if truncated {
            break;
        }
    }
    if sections.is_empty() {
        return Ok(crate::tr!("Aucun diff enregistré pour ce chat.", "No diffs recorded for this chat."));
    }
    let mut out = sections.join("\n\n");
    if truncated {
        out.push_str(&crate::tr!(
            "\n\n[… diffs tronqués — passe path pour filtrer un fichier]",
            "\n\n[… diffs truncated — pass path to filter a file]"
        ));
    }
    Ok(out)
}

pub(crate) fn chats_plan(conn: &Connection, scope: &ChatScope, args: &Value) -> AppResult<String> {
    let raw_id = args.get("id").and_then(Value::as_str).unwrap_or_default();
    let id = resolve_thread_id(conn, raw_id, scope)?;
    let tasks = threads::get_task_plan(conn, &id)?;
    if tasks.is_empty() {
        return Ok(crate::tr!("Aucun plan enregistré pour ce chat.", "No task plan recorded for this chat."));
    }
    let lines: Vec<String> = tasks
        .iter()
        .enumerate()
        .map(|(idx, t)| {
            let mark = match t.status {
                PlanTaskStatus::Completed => "[x]",
                PlanTaskStatus::InProgress => "[~]",
                PlanTaskStatus::Pending => "[ ]",
                PlanTaskStatus::Cancelled => "[-]",
            };
            let active = t
                .active_label
                .as_deref()
                .filter(|s| !s.is_empty() && t.status == PlanTaskStatus::InProgress)
                .map(|s| format!(" ({s})"))
                .unwrap_or_default();
            format!("{}. {mark} {}{active}", idx + 1, t.title)
        })
        .collect();
    Ok(lines.join("\n"))
}

pub(crate) fn chats_subagents(conn: &Connection, scope: &ChatScope, args: &Value) -> AppResult<String> {
    let raw_id = args.get("id").and_then(Value::as_str).unwrap_or_default();
    let id = resolve_thread_id(conn, raw_id, scope)?;
    let nodes = subagents::list_for_thread(conn, &id)?;
    if nodes.is_empty() {
        return Ok(crate::tr!("Aucun sous-agent enregistré pour ce chat.", "No sub-agents recorded for this chat."));
    }
    let lines: Vec<String> = nodes
        .iter()
        .map(|n| {
            let st = match n.status {
                SubagentStatus::Running => crate::i18n::pick("en cours", "running"),
                SubagentStatus::Completed => crate::i18n::pick("terminé", "completed"),
                SubagentStatus::Failed => crate::i18n::pick("erreur", "failed"),
            };
            let mut meta = vec![st.to_string()];
            if let Some(ag) = n.agent.as_deref().filter(|s| !s.is_empty()) {
                meta.push(ag.to_string());
            }
            if let Some(m) = n.model.as_deref().filter(|s| !s.is_empty()) {
                meta.push(m.to_string());
            }
            if let Some(tok) = n.tokens {
                meta.push(format!("{} tok", format_tokens_short(tok as i64)));
            }
            if let Some(uses) = n.tool_uses {
                meta.push(crate::tr!("{uses} outils", "{uses} tools"));
            }
            if let Some(parent) = n.parent_node_id.as_deref() {
                meta.push(format!("parent {}", short(parent)));
            }
            format!("- [{}] {} — {}", short(&n.id), n.role, meta.join(" · "))
        })
        .collect();
    Ok(lines.join("\n"))
}

pub(crate) fn chats_tool_output(conn: &Connection, scope: &ChatScope, args: &Value) -> AppResult<String> {
    let raw_id = args.get("id").and_then(Value::as_str).unwrap_or_default();
    let id = resolve_thread_id(conn, raw_id, scope)?;
    let raw_tool = args
        .get("toolId")
        .or_else(|| args.get("tool_id"))
        .and_then(Value::as_str)
        .map(|s| s.trim().trim_matches(['[', ']']))
        .unwrap_or_default();
    if raw_tool.is_empty() {
        return Err(AppError::Invalid(crate::tr!("toolId manquant", "missing toolId")));
    }
    let mut stmt =
        conn.prepare_cached("SELECT id, name, status, output FROM tool_calls WHERE thread_id = ?1 ORDER BY seq ASC")?;
    let rows: Vec<(String, String, String, Option<String>)> =
        stmt.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
    let mut matches = Vec::new();
    for row in rows {
        if row.0 == raw_tool {
            matches = vec![row];
            break;
        }
        if row.0.starts_with(raw_tool) {
            matches.push(row);
        }
    }
    let (tool_id, name, status, output) = match matches.as_slice() {
        [one] => one.clone(),
        [] => {
            return Err(AppError::NotFound(crate::tr!(
                "aucun appel d'outil avec l'identifiant {raw_tool}",
                "no tool call with id {raw_tool}"
            )));
        }
        _ => {
            return Err(AppError::Invalid(crate::tr!(
                "identifiant d'outil ambigu : {raw_tool}",
                "ambiguous tool id: {raw_tool}"
            )));
        }
    };
    let header = format!("[{}] {name} ({status})", short(&tool_id));
    let body = output
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| cap_tail(s, MAX_TOOL_OUTPUT_CHARS))
        .unwrap_or_else(|| crate::tr!("(aucune sortie enregistrée)", "(no output recorded)"));
    Ok(format!("{header}\n{body}"))
}

fn control_rt() -> AppResult<&'static tokio::runtime::Runtime> {
    static RT: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    match RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e| e.to_string())
    }) {
        Ok(rt) => Ok(rt),
        Err(err) => Err(AppError::Other(err.clone())),
    }
}

fn relay_control(data_dir: &Path, method: &str, payload: Value, timeout: Duration) -> AppResult<Value> {
    let rt = control_rt()?;
    let token = std::env::var(crate::control::MCP_TOKEN_ENV).ok().filter(|s| !s.is_empty());
    match rt.block_on(crate::control::request_with_token(data_dir, method, payload, token, timeout)) {
        Ok(val) => Ok(val),
        Err(AppError::NotRunning) => Err(AppError::Other(crate::tr!(
            "Neuron n'est pas en cours d'exécution : impossible d'envoyer un message ou d'attendre un autre chat.",
            "Neuron is not running: cannot send a message or wait for another chat."
        ))),
        Err(err) => Err(err),
    }
}

fn chats_send_tool(db: &Db, server: &Server, op: &str, args: &Value) -> AppResult<String> {
    let data_dir = server
        .paths
        .db_path
        .parent()
        .ok_or_else(|| AppError::Other(crate::tr!("dossier de données introuvable", "data directory not found")))?;
    let caller_agent = AgentKind::ALL.into_iter().find(|k| k.as_str() == server.agent);

    let (method, payload, timeout) = {
        let project = server.project.clone();
        let calling_thread = server.thread.clone();
        let agent_name = server.agent.clone();
        let op = op.to_string();
        let args = args.clone();
        db.blocking(move |c| {
            let settings = crate::app_settings::load(c)?;
            if settings.inter_chat.mode != InterChatMode::Send {
                return Err(AppError::Invalid(crate::tr!(
                    "l'envoi entre chats est désactivé dans les paramètres de Neuron",
                    "inter-chat sending is disabled in Neuron's settings"
                )));
            }
            if !allows_chats_send(&settings.inter_chat, &agent_name) {
                return Err(AppError::Invalid(crate::tr!(
                    "l'envoi entre chats sans confirmation est désactivé pour cet agent dans les paramètres de Neuron",
                    "auto-send between chats is disabled for this agent in Neuron's settings"
                )));
            }
            let scope = resolve_scope(c, settings.inter_chat.scope, project.as_deref())?;
            match op.as_str() {
                "chats_send" => {
                    let raw_id = args.get("id").and_then(Value::as_str).unwrap_or_default();
                    let id = resolve_thread_id(c, raw_id, &scope)?;
                    let text = args.get("text").and_then(Value::as_str).map(str::trim).unwrap_or_default();
                    if text.is_empty() {
                        return Err(AppError::Invalid(crate::tr!("text manquant", "missing text")));
                    }
                    Ok((
                        "chats_send",
                        json!({
                            "callerThreadId": calling_thread,
                            "callerAgent": caller_agent,
                            "threadId": id,
                            "text": text,
                        }),
                        Duration::from_secs(60),
                    ))
                }
                "chats_start" => {
                    let raw_agent = args.get("agent").and_then(Value::as_str).map(str::trim).unwrap_or_default();
                    if raw_agent.is_empty() {
                        return Err(AppError::Invalid(crate::tr!("agent manquant", "missing agent")));
                    }
                    let target_agent =
                        AgentKind::ALL.into_iter().find(|k| k.as_str() == raw_agent).ok_or_else(|| {
                            AppError::Invalid(crate::tr!("agent inconnu : {raw_agent}", "unknown agent: {raw_agent}"))
                        })?;
                    let prompt = args.get("prompt").and_then(Value::as_str).map(str::trim).unwrap_or_default();
                    if prompt.is_empty() {
                        return Err(AppError::Invalid(crate::tr!("prompt manquant", "missing prompt")));
                    }
                    let project_id: Option<String> = if let Some(raw_proj) =
                        args.get("project").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                    {
                        let pid = resolve_project_filter(c, raw_proj)?.ok_or_else(|| {
                            AppError::NotFound(crate::tr!(
                                "projet introuvable : {raw_proj}",
                                "project not found: {raw_proj}"
                            ))
                        })?;
                        if !scope.allows(Some(&pid)) {
                            return Err(AppError::NotFound(crate::tr!(
                                "projet introuvable : {raw_proj}",
                                "project not found: {raw_proj}"
                            )));
                        }
                        Some(pid)
                    } else if let Some(tid) = calling_thread.as_deref() {
                        match threads::get(c, tid)?.and_then(|t| t.project_id) {
                            Some(pid) => Some(pid),
                            None => match project.as_deref() {
                                Some(path) => projects::id_by_path(c, path)?,
                                None => None,
                            },
                        }
                    } else if let Some(path) = project.as_deref() {
                        projects::id_by_path(c, path)?
                    } else {
                        None
                    };
                    let title = args.get("title").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
                    let model = args.get("model").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
                    let permission_mode = crate::interchat::validate_start_permission_mode(
                        args.get("permissionMode").or_else(|| args.get("permission_mode")).and_then(Value::as_str),
                    )?;
                    let effort = crate::interchat::validate_start_effort(args.get("effort").and_then(Value::as_str))?;
                    Ok((
                        "chats_start",
                        json!({
                            "callerThreadId": calling_thread,
                            "callerAgent": caller_agent,
                            "agent": target_agent,
                            "prompt": prompt,
                            "projectId": project_id,
                            "title": title,
                            "model": model,
                            "permissionMode": permission_mode,
                            "effort": effort,
                        }),
                        Duration::from_secs(60),
                    ))
                }
                "chats_stop" => {
                    let raw_id = args.get("id").and_then(Value::as_str).unwrap_or_default();
                    let id = resolve_thread_id(c, raw_id, &scope)?;
                    Ok((
                        "chats_stop",
                        json!({
                            "callerThreadId": calling_thread,
                            "threadId": id,
                        }),
                        Duration::from_secs(60),
                    ))
                }
                "chats_wait" => {
                    let timeout_sec = args
                        .get("timeoutSec")
                        .or_else(|| args.get("timeout_sec"))
                        .and_then(Value::as_u64)
                        .unwrap_or(DEFAULT_WAIT_TIMEOUT_SEC)
                        .clamp(1, MAX_WAIT_TIMEOUT_SEC);
                    if let Some(arr) = args.get("ids").and_then(Value::as_array).filter(|a| !a.is_empty()) {
                        if arr.len() > MAX_WAIT_MULTI_IDS {
                            return Err(AppError::Invalid(crate::tr!(
                                "trop de chats attendus simultanément (max {MAX_WAIT_MULTI_IDS})",
                                "too many chats awaited together (max {MAX_WAIT_MULTI_IDS})"
                            )));
                        }
                        let mut resolved = Vec::with_capacity(arr.len());
                        for item in arr {
                            let raw = item.as_str().unwrap_or_default();
                            resolved.push(resolve_thread_id(c, raw, &scope)?);
                        }
                        let mode = args.get("mode").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
                        Ok((
                            "chats_wait_multi",
                            json!({
                                "callerThreadId": calling_thread,
                                "threadIds": resolved,
                                "mode": mode,
                                "timeoutSec": timeout_sec,
                            }),
                            Duration::from_secs(timeout_sec + 30),
                        ))
                    } else {
                        let raw_id = args.get("id").and_then(Value::as_str).unwrap_or_default();
                        let id = resolve_thread_id(c, raw_id, &scope)?;
                        Ok((
                            "chats_wait",
                            json!({
                                "callerThreadId": calling_thread,
                                "threadId": id,
                                "timeoutSec": timeout_sec,
                            }),
                            Duration::from_secs(timeout_sec + 30),
                        ))
                    }
                }
                other => Err(AppError::Invalid(crate::tr!("outil inconnu : {other}", "unknown tool: {other}"))),
            }
        })?
    };

    let response = relay_control(data_dir, method, payload, timeout)?;
    format_send_reply(method, response, None)
}

fn format_wait_one(reply: &ChatsWaitReply, on_device: &str) -> String {
    let sid = short(&reply.thread_id);
    let title = format!("{}{on_device}", display_title(&reply.title));
    let state = if reply.timed_out {
        let current = status_label(reply.status);
        crate::tr!("toujours en cours ({current})", "still running ({current})")
    } else if reply.awaiting_approval {
        crate::tr!(
            "en attente de l'approbation de l'utilisateur dans ce chat",
            "waiting for the user's approval in that chat"
        )
    } else {
        status_label(reply.status).to_string()
    };
    let mut out = vec![format!("[{sid}] {title} — {state}")];
    if let Some(sum) = reply.summary.as_deref().filter(|s| !s.is_empty()) {
        out.push(crate::tr!("Résumé : {sum}", "Summary: {sum}"));
    }
    if let Some(err) = reply.error.as_deref().filter(|s| !s.is_empty()) {
        out.push(crate::tr!("Erreur : {err}", "Error: {err}"));
    }
    if let Some(ans) = reply.answer.as_deref().filter(|s| !s.is_empty()) {
        out.push(crate::tr!("\nRéponse :\n{ans}", "\nAnswer:\n{ans}"));
    } else if reply.summary.is_none() && reply.error.is_none() {
        out.push(crate::tr!("(aucune réponse pour l'instant)", "(no answer yet)"));
    }
    out.join("\n")
}

/// Text answer of `neuron_chats_send`; `device`: the chat is on that paired device.
fn format_send_reply(method: &str, response: Value, device: Option<&str>) -> AppResult<String> {
    let on_device = device.map(|d| crate::tr!(" (sur {d})", " (on {d})")).unwrap_or_default();
    let device_arg = device.map(|d| format!(", device: \"{d}\"")).unwrap_or_default();
    match method {
        "chats_send" => {
            let reply: ChatsSendReply = serde_json::from_value(response)?;
            let sid = short(&reply.thread_id);
            let title = display_title(&reply.title);
            Ok(crate::tr!(
                "Message envoyé dans [{sid}] {title}{on_device}.\n\
                 Utilise neuron_chats_send (action: \"wait\"{device_arg}, id: \"{sid}\") pour attendre sa réponse.",
                "Message sent to [{sid}] {title}{on_device}.\n\
                 Use neuron_chats_send (action: \"wait\"{device_arg}, id: \"{sid}\") to wait for its answer."
            ))
        }
        "chats_start" => {
            let reply: ChatsStartReply = serde_json::from_value(response)?;
            let sid = short(&reply.thread_id);
            let title = display_title(&reply.title);
            let agent = agent_label(reply.agent);
            Ok(crate::tr!(
                "Chat démarré : [{sid}] {title} ({agent}){on_device}.\n\
                 Utilise neuron_chats_send (action: \"wait\"{device_arg}, id: \"{sid}\") pour attendre sa réponse.",
                "Chat started: [{sid}] {title} ({agent}){on_device}.\n\
                 Use neuron_chats_send (action: \"wait\"{device_arg}, id: \"{sid}\") to wait for its answer."
            ))
        }
        "chats_stop" => {
            let reply: ChatsStopReply = serde_json::from_value(response)?;
            let sid = short(&reply.thread_id);
            let title = display_title(&reply.title);
            if reply.was_running {
                Ok(crate::tr!("Chat arrêté : [{sid}] {title}{on_device}.", "Chat stopped: [{sid}] {title}{on_device}."))
            } else {
                Ok(crate::tr!(
                    "Chat [{sid}] {title}{on_device} n'était pas en cours d'exécution.",
                    "Chat [{sid}] {title}{on_device} was not running."
                ))
            }
        }
        "chats_wait" => {
            let reply: ChatsWaitReply = serde_json::from_value(response)?;
            Ok(format_wait_one(&reply, &on_device))
        }
        "chats_wait_multi" => {
            let reply: ChatsWaitMultiReply = serde_json::from_value(response)?;
            let sections: Vec<String> = reply.results.iter().map(|r| format_wait_one(r, &on_device)).collect();
            Ok(sections.join("\n\n---\n\n"))
        }
        other => Err(AppError::Invalid(crate::tr!("outil inconnu : {other}", "unknown tool: {other}"))),
    }
}

/// `neuron_chats` action `devices`: the paired devices whose chats this one can reach (devices it controls).
fn chats_devices(db: &Db) -> AppResult<String> {
    db.blocking(|c| {
        let settings = crate::app_settings::load(c)?;
        if settings.inter_chat.mode == InterChatMode::Off {
            return Err(AppError::Invalid(crate::tr!(
                "accès aux autres chats désactivé dans les paramètres de Neuron",
                "inter-chat disabled in Neuron's settings"
            )));
        }
        let hosts = crate::db::remote::list_hosts(c)?;
        if hosts.is_empty() {
            return Ok(crate::tr!(
                "Aucun appareil appairé : cet ordinateur ne pilote aucun autre appareil (Neuron › Paramètres › \
                 Appareils).",
                "No paired device: this computer controls no other device (Neuron › Settings › Devices)."
            ));
        }
        let tz = local_tz_offset_secs(c);
        let mut lines = Vec::with_capacity(hosts.len() + 1);
        for h in &hosts {
            let seen = h.last_seen.map(|ms| format_timestamp_ms(ms, tz)).filter(|d| !d.is_empty());
            let id = h.node_id.get(..10).unwrap_or(&h.node_id);
            match seen {
                Some(date) => lines.push(crate::tr!("- {} [{id}] — vu le {date}", "- {} [{id}] — seen {date}", h.name)),
                None => lines.push(format!("- {} [{id}]", h.name)),
            }
        }
        lines.push(crate::tr!(
            "\nPasse device: \"<nom>\" à neuron_chats (list, read, search, diffs, plan, subagents, tool_output) ou neuron_chats_send pour agir sur ses chats.",
            "\nPass device: \"<name>\" to neuron_chats (list, read, search, diffs, plan, subagents, tool_output) or neuron_chats_send to act on its chats."
        ));
        Ok(lines.join("\n"))
    })
}

/// `neuron_chats` / `neuron_chats_send` on a paired device: checked here against this device's settings, then relayed
/// by the running app (`chats_remote` on the control channel), which asks the device.
fn remote_chats_tool(db: &Db, server: &Server, op: &str, args: &Value) -> AppResult<String> {
    let data_dir = server
        .paths
        .db_path
        .parent()
        .ok_or_else(|| AppError::Other(crate::tr!("dossier de données introuvable", "data directory not found")))?;
    let device = args.get("device").and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    let mut remote_op = op.trim_start_matches("chats_").to_string();
    if remote_op == "wait" && args.get("ids").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) {
        remote_op = "wait_multi".into();
    }
    let sending = matches!(remote_op.as_str(), "send" | "start" | "stop" | "wait" | "wait_multi");
    let agent_name = server.agent.clone();
    db.blocking(move |c| {
        let settings = crate::app_settings::load(c)?;
        if settings.inter_chat.mode == InterChatMode::Off {
            return Err(AppError::Invalid(crate::tr!(
                "accès aux autres chats désactivé dans les paramètres de Neuron",
                "inter-chat disabled in Neuron's settings"
            )));
        }
        if sending && !allows_chats_send(&settings.inter_chat, &agent_name) {
            return Err(AppError::Invalid(crate::tr!(
                "l'envoi entre chats est désactivé pour cet agent dans les paramètres de Neuron",
                "inter-chat sending is disabled for this agent in Neuron's settings"
            )));
        }
        Ok(())
    })?;

    let mut forwarded = args.clone();
    if let Some(map) = forwarded.as_object_mut() {
        map.remove("action");
        map.remove("device");
    }
    let timeout = if matches!(remote_op.as_str(), "wait" | "wait_multi") {
        let secs = args
            .get("timeoutSec")
            .or_else(|| args.get("timeout_sec"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_WAIT_TIMEOUT_SEC)
            .clamp(1, MAX_WAIT_TIMEOUT_SEC);
        Duration::from_secs(secs + 60)
    } else {
        Duration::from_secs(90)
    };
    let caller_agent = AgentKind::ALL.into_iter().find(|k| k.as_str() == server.agent);
    let payload = json!({
        "device": device,
        "op": remote_op,
        "args": forwarded,
        "callerThreadId": server.thread,
        "callerAgent": caller_agent,
    });
    let response = relay_control(data_dir, "chats_remote", payload, timeout)?;
    let device_name = response.get("device").and_then(Value::as_str).unwrap_or(&device).to_string();
    let reply = response.get("reply").cloned().unwrap_or(Value::Null);
    match remote_op.as_str() {
        "list" | "read" | "search" | "diffs" | "plan" | "subagents" | "tool_output" => {
            let text = reply.get("text").and_then(Value::as_str).unwrap_or_default();
            Ok(crate::tr!("Appareil {device_name} :\n{text}", "Device {device_name}:\n{text}"))
        }
        other => format_send_reply(&format!("chats_{other}"), reply, Some(&device_name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: i64, name: &str, arguments: Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}})
    }

    fn run(server: &Server, messages: &[Value]) -> Vec<Value> {
        let input = messages.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        let mut out = Vec::new();
        serve(server, input.as_bytes(), &mut out).unwrap();
        String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn text(reply: &Value) -> &str {
        reply["result"]["content"][0]["text"].as_str().unwrap()
    }

    fn server(dir: &Path, project: Option<PathBuf>) -> Server {
        Server {
            paths: MemoryPaths { db_path: dir.join("neuron.db"), file_path: dir.join("memory.md") },
            agent: "claude_code".into(),
            project,
            thread: None,
        }
    }

    #[test]
    fn protocol_roundtrip_over_stdio() {
        let dir = std::env::temp_dir().join(format!("neuron-mcp-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = server(&dir, None);
        let replies = run(
            &s,
            &[
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
                call(
                    3,
                    "neuron_memory",
                    json!({"action":"save","category":"strict_rules","content":"Ne jamais pousser sans demande"}),
                ),
                call(4, "neuron_memory", json!({"action":"search","query":"pousser"})),
                call(5, "neuron_memory", json!({"action":"read"})),
                json!({"jsonrpc":"2.0","id":6,"method":"nope"}),
            ],
        );
        assert_eq!(replies.len(), 6, "no reply to the notification");
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(
            replies[1]["result"]["tools"].as_array().unwrap().len(),
            3,
            "memory + chats + workspace tools outside a project (default mode Read)"
        );
        assert_eq!(replies[2]["result"]["isError"], false);
        assert!(text(&replies[3]).contains("Ne jamais pousser"));
        assert!(text(&replies[4]).contains("## Règles strictes"));
        assert_eq!(replies[5]["error"]["code"], -32601);
        let file = std::fs::read_to_string(&s.paths.file_path).unwrap();
        assert!(file.contains("- Ne jamais pousser sans demande"), "memory.md exported");

        // Update and delete by the short id shown in the listing.
        let id = text(&replies[4]).split(['[', ']']).nth(1).unwrap().to_string();
        let replies = run(
            &s,
            &[
                call(
                    7,
                    "neuron_memory",
                    json!({"action":"update","id": id, "content": "Ne jamais pousser sans accord explicite"}),
                ),
                call(8, "neuron_memory", json!({"action":"read"})),
                // The former one-tool-per-operation names still work.
                call(9, "neuron_memory_delete", json!({"id": id})),
                call(10, "neuron_memory", json!({"action":"read"})),
                call(11, "neuron_memory", json!({"action":"delete","id": "zzzz"})),
                call(12, "neuron_memory", json!({"action":"save","category":"other"})),
                call(13, "neuron_memory", json!({"action":"fly"})),
            ],
        );
        assert_eq!(replies[5]["result"]["isError"], true, "save without content refused");
        assert_eq!(replies[6]["result"]["isError"], true, "unknown action");
        assert!(text(&replies[0]).starts_with("Modifié"), "{}", text(&replies[0]));
        assert!(text(&replies[1]).contains("accord explicite"));
        assert!(text(&replies[2]).starts_with("Supprimé"));
        assert_eq!(text(&replies[3]), "La mémoire est vide pour l'instant.");
        assert_eq!(replies[4]["result"]["isError"], true);
        assert!(!std::fs::read_to_string(&s.paths.file_path).unwrap().contains("pousser"), "memory.md follows");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn project_context_tools() {
        let dir = std::env::temp_dir().join(format!("neuron-mcp-{}", uuid::Uuid::new_v4().simple()));
        let project = dir.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        crate::context::ensure_context_file(&project, "proj").unwrap();
        let s = server(&dir, Some(project.clone()));
        let replies = run(
            &s,
            &[
                json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
                call(2, "neuron_project_context", json!({"action":"read"})),
                call(
                    3,
                    "neuron_project_context",
                    json!({"action":"write","content": "# proj\n\nArchitecture : Tauri.\n"}),
                ),
                call(4, "neuron_project_context", json!({"action":"write","content": "  "})),
            ],
        );
        assert_eq!(replies[0]["result"]["tools"].as_array().unwrap().len(), 4);
        assert!(text(&replies[1]).contains("proj"));
        assert_eq!(replies[2]["result"]["isError"], false);
        assert_eq!(replies[3]["result"]["isError"], true, "empty content refused");
        let written = std::fs::read_to_string(project.join(crate::context::CONTEXT_REL)).unwrap();
        assert_eq!(written, "# proj\n\nArchitecture : Tauri.\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn launch_args_include_thread_when_given() {
        let paths = MemoryPaths { db_path: PathBuf::from("a.db"), file_path: PathBuf::from("m.md") };
        let with = McpLaunch::new(PathBuf::from("neuron"), &paths, "claude_code", None, Some("t-123"));
        assert!(with.args.windows(2).any(|w| w == ["--thread", "t-123"]));
        let without = McpLaunch::new(PathBuf::from("neuron"), &paths, "antigravity", None, None);
        assert!(!without.args.iter().any(|a| a == "--thread"));
    }

    #[test]
    fn neuron_chats_list_read_search_scope_and_off_mode() {
        let dir = std::env::temp_dir().join(format!("neuron-mcp-chats-{}", uuid::Uuid::new_v4().simple()));
        let proj_a = dir.join("proj-a");
        let proj_b = dir.join("proj-b");
        std::fs::create_dir_all(&proj_a).unwrap();
        std::fs::create_dir_all(&proj_b).unwrap();

        let paths = MemoryPaths { db_path: dir.join("neuron.db"), file_path: dir.join("memory.md") };
        let db = Db::open(&paths.db_path).unwrap();
        let pa_str = proj_a.display().to_string();
        let pb_str = proj_b.display().to_string();
        db.blocking(|c| {
            let pa = projects::create(c, "Neuron", &pa_str, 1)?;
            let pb = projects::create(c, "Website", &pb_str, 2)?;
            c.execute(
                "INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at, cwd)
                 VALUES (?1, ?2, 'claude_code', 'Audit MCP', 'done', 1000, 1733144700000, ?3)",
                rusqlite::params!["aaaa1111-0000-0000-0000-000000000001", pa, pa_str],
            )?;
            c.execute(
                "INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at, cwd)
                 VALUES (?1, ?2, 'codex', 'Landing page', 'error', 1000, 1733144600000, ?3)",
                rusqlite::params!["bbbb2222-0000-0000-0000-000000000002", pb, pb_str],
            )?;
            c.execute(
                "INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at, cwd)
                 VALUES (?1, NULL, 'antigravity', 'Notes libres', 'done', 1000, 1733144500000, '.')",
                rusqlite::params!["cccc3333-0000-0000-0000-000000000003"],
            )?;

            // Populate multi-turn history on aaaa1111 (4 user turns + thinking + tool + error + marker).
            chat::insert_message(c, "u1", "aaaa1111-0000-0000-0000-000000000001", "user", "Tour un", None, 10)?;
            chat::insert_message(c, "a1", "aaaa1111-0000-0000-0000-000000000001", "assistant", "Réponse un", None, 11)?;
            chat::insert_message(c, "u2", "aaaa1111-0000-0000-0000-000000000001", "user", "Tour deux", None, 12)?;
            chat::insert_message(
                c,
                "t2",
                "aaaa1111-0000-0000-0000-000000000001",
                "thinking",
                "pensée secrète",
                None,
                13,
            )?;
            chat::insert_tool_call(
                c,
                "tc1",
                "aaaa1111-0000-0000-0000-000000000001",
                "Bash",
                &json!({"command": "cargo test"}),
                14,
            )?;
            chat::finish_tool_call(c, "tc1", "RAW_TOOL_OUTPUT_SECRET", chat::ToolStatus::Ok, &[], 15)?;
            chat::insert_message(
                c,
                "e2",
                "aaaa1111-0000-0000-0000-000000000001",
                "error",
                "Ligne erreur 1\nLigne erreur 2",
                None,
                16,
            )?;
            chat::insert_message(
                c,
                "a2",
                "aaaa1111-0000-0000-0000-000000000001",
                "assistant",
                "Le déploiement MCP fonctionne.\n\n<!-- neuron: ok | Audit MCP validé -->",
                None,
                17,
            )?;
            chat::insert_message(
                c,
                "u_b",
                "bbbb2222-0000-0000-0000-000000000002",
                "user",
                "Déploiement du site web",
                None,
                18,
            )?;
            chat::insert_message(
                c,
                "u_c",
                "cccc3333-0000-0000-0000-000000000003",
                "user",
                "Déploiement local libre",
                None,
                19,
            )?;
            Ok(())
        })
        .unwrap();
        drop(db);

        // 1. Default mode (Read) + scope All: tools/list includes neuron_chats, list/read/search work.
        let s = Server {
            paths: paths.clone(),
            agent: "claude_code".into(),
            project: Some(proj_a.clone()),
            thread: Some("aaaa1111-0000-0000-0000-000000000001".into()),
        };
        let replies = run(
            &s,
            &[
                json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
                call(2, CHATS_TOOL, json!({"action":"list"})),
                call(3, CHATS_TOOL, json!({"action":"list","agent":"codex","status":"error"})),
                call(4, CHATS_TOOL, json!({"action":"list","project":"Neuron"})),
                call(5, CHATS_TOOL, json!({"action":"list","query":"landing"})),
                call(6, CHATS_TOOL, json!({"action":"read","id":"aaaa1111","turns":1})),
                call(7, CHATS_TOOL, json!({"action":"search","query":"deploiement"})),
                call(8, CHATS_TOOL, json!({"action":"search","query":"Landing"})),
            ],
        );
        let tool_names: Vec<&str> =
            replies[0]["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(tool_names.contains(&CHATS_TOOL), "tools/list exposes neuron_chats in Read mode");

        let list_all = text(&replies[1]);
        assert!(list_all.contains("[aaaa1111] Audit MCP (ce chat)"), "{list_all}");
        assert!(list_all.contains("Claude Code · projet Neuron · terminé"), "{list_all}");
        assert!(list_all.contains("— résumé : Audit MCP validé"), "{list_all}");
        assert!(list_all.contains("[bbbb2222] Landing page"), "{list_all}");
        assert!(list_all.contains("[cccc3333] Notes libres"), "{list_all}");

        let list_codex = text(&replies[2]);
        assert!(list_codex.contains("[bbbb2222]") && !list_codex.contains("[aaaa1111]"), "{list_codex}");

        let list_proj = text(&replies[3]);
        assert!(list_proj.contains("[aaaa1111]") && !list_proj.contains("[bbbb2222]"), "{list_proj}");

        let list_query = text(&replies[4]);
        assert!(list_query.contains("[bbbb2222]") && !list_query.contains("[aaaa1111]"), "{list_query}");

        let read_out = text(&replies[5]);
        assert!(read_out.contains("[aaaa1111] Audit MCP (ce chat)"), "{read_out}");
        assert!(!read_out.contains("Tour un"), "turns=1 skips older turn: {read_out}");
        assert!(read_out.contains("Tour deux"), "{read_out}");
        assert!(!read_out.contains("pensée secrète"), "thinking skipped: {read_out}");
        assert!(read_out.contains("• Bash: cargo test"), "{read_out}");
        assert!(!read_out.contains("RAW_TOOL_OUTPUT_SECRET"), "raw tool output never included: {read_out}");
        assert!(read_out.contains("Erreur : Ligne erreur 1 Ligne erreur 2"), "error collapsed to one line: {read_out}");
        assert!(read_out.contains("Le déploiement MCP fonctionne."), "{read_out}");
        assert!(!read_out.contains("<!-- neuron:"), "hidden marker stripped: {read_out}");

        let search_msg = text(&replies[6]);
        assert!(
            search_msg.contains("[aaaa1111]") && search_msg.contains("«") && search_msg.contains("»"),
            "{search_msg}"
        );
        assert!(search_msg.contains("[bbbb2222]"), "{search_msg}");

        let search_title = text(&replies[7]);
        assert!(search_title.contains("[bbbb2222] Landing page (titre)"), "{search_title}");

        // 2. Scope = Project: only proj_a chats are visible for list, read, and search.
        let db = Db::open(&paths.db_path).unwrap();
        db.blocking(|c| {
            let mut st = crate::app_settings::load(c)?;
            st.inter_chat.scope = InterChatScope::Project;
            crate::app_settings::save(c, st)?;
            Ok(())
        })
        .unwrap();
        drop(db);

        let replies = run(
            &s,
            &[
                call(10, CHATS_TOOL, json!({"action":"list"})),
                call(11, CHATS_TOOL, json!({"action":"read","id":"bbbb2222"})),
                call(12, CHATS_TOOL, json!({"action":"search","query":"deploiement"})),
            ],
        );
        let scoped_list = text(&replies[0]);
        assert!(
            scoped_list.contains("[aaaa1111]")
                && !scoped_list.contains("[bbbb2222]")
                && !scoped_list.contains("[cccc3333]")
        );
        assert_eq!(replies[1]["result"]["isError"], true, "other project chat blocked in Project scope");
        let scoped_search = text(&replies[2]);
        assert!(
            scoped_search.contains("[aaaa1111]")
                && !scoped_search.contains("[bbbb2222]")
                && !scoped_search.contains("[cccc3333]")
        );

        // Without project in Project scope: only chats without project are visible.
        let s_no_proj = Server { paths: paths.clone(), agent: "claude_code".into(), project: None, thread: None };
        let replies = run(&s_no_proj, &[call(13, CHATS_TOOL, json!({"action":"list"}))]);
        let loose_list = text(&replies[0]);
        assert!(
            loose_list.contains("[cccc3333]")
                && !loose_list.contains("[aaaa1111]")
                && !loose_list.contains("[bbbb2222]")
        );

        // 3. Mode = Off: tools/list omits neuron_chats, and calling it returns isError.
        let db = Db::open(&paths.db_path).unwrap();
        db.blocking(|c| {
            let mut st = crate::app_settings::load(c)?;
            st.inter_chat.mode = InterChatMode::Off;
            crate::app_settings::save(c, st)?;
            Ok(())
        })
        .unwrap();
        drop(db);

        let replies = run(
            &s,
            &[json!({"jsonrpc":"2.0","id":20,"method":"tools/list"}), call(21, CHATS_TOOL, json!({"action":"list"}))],
        );
        let off_tools: Vec<&str> =
            replies[0]["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(!off_tools.contains(&CHATS_TOOL), "tools/list hides neuron_chats when Off");
        assert_eq!(replies[1]["result"]["isError"], true);
        assert!(text(&replies[1]).contains("désactivé"), "{}", text(&replies[1]));

        // 4. Tail cap helper keeps the end with […] prefix.
        let long = "a".repeat(9_000) + "TAIL";
        let capped = cap_tail(&long, MAX_CHAT_READ_CHARS);
        assert!(capped.starts_with("[…]"));
        assert!(capped.ends_with("TAIL"));
        assert_eq!(capped.chars().count(), MAX_CHAT_READ_CHARS);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn chats_send_tool_visibility_and_not_preapproved() {
        assert!(!TOOL_NAMES.contains(&CHATS_SEND_TOOL), "neuron_chats_send must never be pre-approved in TOOL_NAMES");
        assert!(TOOL_NAMES.contains(&CHATS_TOOL), "neuron_chats stays pre-approved");

        let dir = std::env::temp_dir().join(format!("neuron-mcp-send-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = MemoryPaths { db_path: dir.join("neuron.db"), file_path: dir.join("memory.md") };

        let list_for = |mode: InterChatMode, auto_send_cli: bool, agent: &str| -> Vec<String> {
            let db = Db::open(&paths.db_path).unwrap();
            db.blocking(|c| {
                let mut st = crate::app_settings::load(c)?;
                st.inter_chat.mode = mode;
                st.inter_chat.auto_send_cli = auto_send_cli;
                crate::app_settings::save(c, st)?;
                Ok(())
            })
            .unwrap();
            drop(db);
            let s = Server { paths: paths.clone(), agent: agent.into(), project: None, thread: None };
            let replies = run(&s, &[json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})]);
            replies[0]["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect()
        };

        // Off: neither neuron_chats nor neuron_chats_send.
        for agent in ["claude_code", "codex", "antigravity"] {
            let tools = list_for(InterChatMode::Off, true, agent);
            assert!(!tools.contains(&CHATS_TOOL.to_string()));
            assert!(!tools.contains(&CHATS_SEND_TOOL.to_string()));
        }

        // Read: neuron_chats only, never neuron_chats_send.
        for agent in ["claude_code", "codex", "antigravity"] {
            let tools = list_for(InterChatMode::Read, true, agent);
            assert!(tools.contains(&CHATS_TOOL.to_string()));
            assert!(!tools.contains(&CHATS_SEND_TOOL.to_string()));
        }

        // Send + auto_send_cli=false: Claude Code & Antigravity get it (interactive approval), Codex does NOT.
        for agent in ["claude_code", "antigravity"] {
            let tools = list_for(InterChatMode::Send, false, agent);
            assert!(tools.contains(&CHATS_TOOL.to_string()));
            assert!(tools.contains(&CHATS_SEND_TOOL.to_string()), "{agent} should see send via interactive approval");
        }
        let codex = list_for(InterChatMode::Send, false, "codex");
        assert!(codex.contains(&CHATS_TOOL.to_string()));
        assert!(!codex.contains(&CHATS_SEND_TOOL.to_string()), "codex must not see send without autoSendCli");

        // Send + auto_send_cli=true: all three agents see neuron_chats_send.
        for agent in ["claude_code", "codex", "antigravity"] {
            let tools = list_for(InterChatMode::Send, true, agent);
            assert!(tools.contains(&CHATS_SEND_TOOL.to_string()), "{agent} should see send with autoSendCli");
        }

        // Calling neuron_chats_send when the app isn't running returns a clear tool error (NotRunning).
        let db = Db::open(&paths.db_path).unwrap();
        db.blocking(|c| {
            c.execute(
                "INSERT INTO threads (id, agent, title, status, created_at, updated_at, cwd)
                 VALUES ('aaaa1111-0000-0000-0000-000000000001', 'claude_code', 'T', 'done', 1, 1, '.')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        drop(db);
        let s = Server { paths: paths.clone(), agent: "claude_code".into(), project: None, thread: None };
        let replies = run(&s, &[call(2, CHATS_SEND_TOOL, json!({"action":"send","id":"aaaa1111","text":"hi"}))]);
        assert_eq!(replies[0]["result"]["isError"], true);
        assert!(text(&replies[0]).contains("Neuron"), "{}", text(&replies[0]));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn paired_devices_listed_and_reached_through_the_app() {
        let dir = std::env::temp_dir().join(format!("neuron-mcp-devices-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = MemoryPaths { db_path: dir.join("neuron.db"), file_path: dir.join("memory.md") };
        let db = Db::open(&paths.db_path).unwrap();
        let set_mode = |mode: InterChatMode| {
            db.blocking(move |c| {
                let mut st = crate::app_settings::load(c)?;
                st.inter_chat.mode = mode;
                crate::app_settings::save(c, st)
            })
            .unwrap()
        };
        set_mode(InterChatMode::Send);
        let s = Server { paths: paths.clone(), agent: "claude_code".into(), project: None, thread: None };

        // Both tools take a `device`; `devices` is an action of neuron_chats.
        let defs = tool_definitions(false, true, true);
        let by_name = |n: &str| defs.as_array().unwrap().iter().find(|t| t["name"] == n).unwrap().clone();
        assert!(by_name(CHATS_TOOL)["inputSchema"]["properties"]["device"].is_object());
        assert!(by_name(CHATS_SEND_TOOL)["inputSchema"]["properties"]["device"].is_object());
        assert!(by_name(CHATS_TOOL)["inputSchema"]["properties"]["action"]["enum"].to_string().contains("devices"));

        let devices = || text(&run(&s, &[call(1, CHATS_TOOL, json!({"action": "devices"}))])[0]).to_string();
        assert!(devices().contains("Aucun appareil") || devices().contains("No paired device"));
        db.blocking(|c| crate::db::remote::upsert_host(c, "78bcd3cfcb11223344", "server-debian", 1_733_144_700_000))
            .unwrap();
        let listed = devices();
        assert!(listed.contains("server-debian") && listed.contains("[78bcd3cfcb]"), "{listed}");

        // With a device, the request goes through the running app: a clear error when it is not running.
        let replies = run(&s, &[call(2, CHATS_TOOL, json!({"action": "list", "device": "server-debian"}))]);
        assert_eq!(replies[0]["result"]["isError"], true);
        assert!(text(&replies[0]).contains("Neuron"), "{}", text(&replies[0]));

        // Sending to a device follows the local rules: refused in Read mode before reaching the app.
        set_mode(InterChatMode::Read);
        let replies = run(
            &s,
            &[call(3, CHATS_SEND_TOOL, json!({"action": "send", "device": "server-debian", "id": "x", "text": "hi"}))],
        );
        assert_eq!(replies[0]["result"]["isError"], true);
        assert!(
            !text(&replies[0]).contains("Neuron n'est pas") && !text(&replies[0]).contains("Neuron is not running")
        );
        // Off: not even the list of devices.
        set_mode(InterChatMode::Off);
        assert_eq!(run(&s, &[call(4, CHATS_TOOL, json!({"action": "devices"}))])[0]["result"]["isError"], true);

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn memory_strict_category_and_project_context_patch_append() {
        let dir = std::env::temp_dir().join(format!("neuron-mcp-b2-{}", uuid::Uuid::new_v4().simple()));
        let project = dir.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        crate::context::ensure_context_file(&project, "proj").unwrap();
        let s = server(&dir, Some(project.clone()));

        let replies = run(
            &s,
            &[
                call(1, MEMORY_TOOL, json!({"action":"save","category":"invalid_cat","content":"x"})),
                call(2, MEMORY_TOOL, json!({"action":"read","category":"typo"})),
                call(3, CONTEXT_TOOL, json!({"action":"write","content":"# proj\n\nAlpha\n"})),
                call(4, CONTEXT_TOOL, json!({"action":"patch","old_text":"Alpha","new_text":"Beta"})),
                call(5, CONTEXT_TOOL, json!({"action":"patch","old_text":"Missing","new_text":"X"})),
                call(6, CONTEXT_TOOL, json!({"action":"append","content":"## Notes\n- OK"})),
                call(7, CONTEXT_TOOL, json!({"action":"read"})),
            ],
        );
        assert_eq!(replies[0]["result"]["isError"], true, "invalid category on save rejected");
        assert_eq!(replies[1]["result"]["isError"], true, "invalid category on read rejected");
        assert_eq!(replies[2]["result"]["isError"], false);
        assert_eq!(replies[3]["result"]["isError"], false);
        assert_eq!(replies[4]["result"]["isError"], true, "missing old_text rejected");
        assert_eq!(replies[5]["result"]["isError"], false);
        let final_ctx = text(&replies[6]);
        assert!(final_ctx.contains("Beta") && !final_ctx.contains("Alpha"));
        assert!(final_ctx.contains("## Notes\n- OK"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn chats_diffs_plan_subagents_tool_output_header_and_workspace_tool() {
        let dir = std::env::temp_dir().join(format!("neuron-mcp-ws-{}", uuid::Uuid::new_v4().simple()));
        let proj = dir.join("myproj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("README.md"), "# hi\n").unwrap();

        let paths = MemoryPaths { db_path: dir.join("neuron.db"), file_path: dir.join("memory.md") };
        let db = Db::open(&paths.db_path).unwrap();
        let proj_str = proj.display().to_string();
        db.blocking(|c| {
            let pid = projects::create(c, "MyProj", &proj_str, 1)?;
            c.execute(
                "INSERT INTO threads (id, project_id, agent, model, title, status, created_at, updated_at, cwd)
                 VALUES ('11112222-0000-0000-0000-000000000001', ?1, 'claude_code', 'claude-opus-5', 'Deep Audit', 'running', 1000, 1733144700000, ?2)",
                rusqlite::params![pid, proj_str],
            )?;
            let origin = chat::InterChatOrigin {
                from_thread_id: "99998888-0000-0000-0000-000000000009".into(),
                from_title: "Lead".into(),
                from_agent: AgentKind::Codex,
                depth: 1,
                from_device: Some("Laptop".into()),
            };
            chat::insert_message(
                c,
                "u1",
                "11112222-0000-0000-0000-000000000001",
                "user",
                "Lance les tests",
                Some(&json!({"interChat": origin})),
                10,
            )?;
            // Huge assistant body so `cap_tail` triggers and we verify the header survives.
            let huge = format!("{}FINAL_TAIL_TOKEN", "z".repeat(10_000));
            chat::insert_message(c, "a1", "11112222-0000-0000-0000-000000000001", "assistant", &huge, None, 11)?;
            chat::insert_tool_call(
                c,
                "tool-9999-abc",
                "11112222-0000-0000-0000-000000000001",
                "Edit",
                &json!({"file_path": "src/lib.rs"}),
                12,
            )?;
            let ch = crate::agents::file_changes::FileChange {
                path: "src/lib.rs".into(),
                kind: "update".into(),
                added: 1,
                removed: 1,
                diff: "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n".into(),
                truncated: false,
                content: None,
            };
            chat::finish_tool_call(
                c,
                "tool-9999-abc",
                "FULL_TOOL_OUTPUT_LINE",
                chat::ToolStatus::Ok,
                &[ch],
                13,
            )?;
            threads::set_task_plan(
                c,
                "11112222-0000-0000-0000-000000000001",
                &[
                    crate::agents::events::PlanTask {
                        id: "1".into(),
                        title: "Audit".into(),
                        active_label: None,
                        status: PlanTaskStatus::Completed,
                        started_at: Some(1),
                        ended_at: Some(2),
                    },
                    crate::agents::events::PlanTask {
                        id: "2".into(),
                        title: "Patch".into(),
                        active_label: Some("Patching".into()),
                        status: PlanTaskStatus::InProgress,
                        started_at: Some(3),
                        ended_at: None,
                    },
                ],
            )?;
            subagents::upsert(
                c,
                &subagents::SubagentUpsert {
                    thread_id: "11112222-0000-0000-0000-000000000001".into(),
                    node_id: "sub-1".into(),
                    parent_node_id: None,
                    source: crate::agents::events::SubagentSource::Task,
                    agent: Some("claude".into()),
                    model: Some("claude-haiku-4-5".into()),
                    role: Some("Code Researcher".into()),
                    subagent_type: Some("Explore".into()),
                    status: SubagentStatus::Completed,
                    prompt: None,
                    output: None,
                    command: None,
                    tool_uses: Some(4),
                    tokens: Some(2_500),
                    last_tool: None,
                    message_count: Some(1),
                    started_at: 1,
                    ended_at: Some(2),
                    updated_at: 2,
                },
            )?;
            c.execute(
                "INSERT INTO token_usage (thread_id, project_id, agent, model, input_tokens, output_tokens, cost_usd, ts)
                 VALUES ('11112222-0000-0000-0000-000000000001', ?1, 'claude_code', 'claude-opus-5', 1000, 500, 0.05, ?2)",
                rusqlite::params![pid, now_ms()],
            )?;
            // Second short chat to assert InterChatOrigin rendering in `chats_read`.
            c.execute(
                "INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at, cwd)
                 VALUES ('22223333-0000-0000-0000-000000000002', ?1, 'claude_code', 'Origin Check', 'done', 1000, 1733144700001, ?2)",
                rusqlite::params![pid, proj_str],
            )?;
            chat::insert_message(
                c,
                "u-orig",
                "22223333-0000-0000-0000-000000000002",
                "user",
                "Ping distant",
                Some(&json!({"interChat": origin})),
                14,
            )?;
            Ok(())
        })
        .unwrap();
        drop(db);

        let s = Server { paths, agent: "claude_code".into(), project: Some(proj.clone()), thread: None };
        let replies = run(
            &s,
            &[
                call(1, CHATS_TOOL, json!({"action":"read","id":"11112222"})),
                call(2, CHATS_TOOL, json!({"action":"diffs","id":"11112222","path":"lib.rs"})),
                call(3, CHATS_TOOL, json!({"action":"plan","id":"11112222"})),
                call(4, CHATS_TOOL, json!({"action":"subagents","id":"11112222"})),
                call(5, CHATS_TOOL, json!({"action":"tool_output","id":"11112222","toolId":"tool-999"})),
                call(6, WORKSPACE_TOOL, json!({"action":"projects"})),
                call(7, WORKSPACE_TOOL, json!({"action":"active"})),
                call(8, WORKSPACE_TOOL, json!({"action":"usage","range":"week"})),
                call(9, WORKSPACE_TOOL, json!({"action":"usage","thread":"11112222"})),
                call(10, WORKSPACE_TOOL, json!({"action":"overview","project":"MyProj"})),
                call(11, CHATS_TOOL, json!({"action":"read","id":"22223333"})),
            ],
        );
        // Header preserved even though body exceeded MAX_CHAT_READ_CHARS.
        let read = text(&replies[0]);
        assert!(read.starts_with("[11112222] Deep Audit"), "header lost: {read}");
        assert!(read.contains("FINAL_TAIL_TOKEN"));
        assert!(read.contains("[tool-999]"), "tool short id shown: {read}");

        let diffs = text(&replies[1]);
        assert!(diffs.contains("src/lib.rs") && diffs.contains("+new"), "{diffs}");

        let plan = text(&replies[2]);
        assert!(plan.contains("[x] Audit") && plan.contains("[~] Patch (Patching)"), "{plan}");

        let subs = text(&replies[3]);
        assert!(
            subs.contains("Code Researcher") && subs.contains("claude-haiku-4-5") && subs.contains("2.5k tok"),
            "{subs}"
        );

        let tout = text(&replies[4]);
        assert!(tout.contains("FULL_TOOL_OUTPUT_LINE"), "{tout}");

        assert!(text(&replies[5]).contains("MyProj"), "{}", text(&replies[5]));
        assert!(text(&replies[6]).contains("[11112222] Deep Audit"), "{}", text(&replies[6]));
        assert!(text(&replies[7]).contains("1.5k"), "{}", text(&replies[7]));
        assert!(
            text(&replies[8]).contains("claude-opus-5") && text(&replies[8]).contains("1.5k"),
            "{}",
            text(&replies[8])
        );
        assert!(text(&replies[9]).contains("README.md"), "{}", text(&replies[9]));
        let orig_read = text(&replies[10]);
        assert!(orig_read.contains("Laptop · [99998888] Lead, Codex"), "origin missing: {orig_read}");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn workspace_tool_respects_inter_chat_mode_and_project_scope() {
        let dir = std::env::temp_dir().join(format!("neuron-mcp-ws-scope-{}", uuid::Uuid::new_v4().simple()));
        let proj_a = dir.join("proj-a");
        let proj_b = dir.join("proj-b");
        std::fs::create_dir_all(&proj_a).unwrap();
        std::fs::create_dir_all(&proj_b).unwrap();
        std::fs::write(proj_a.join("a.txt"), "a").unwrap();
        std::fs::write(proj_b.join("b.txt"), "b").unwrap();

        let paths = MemoryPaths { db_path: dir.join("neuron.db"), file_path: dir.join("memory.md") };
        let db = Db::open(&paths.db_path).unwrap();
        let pa_str = proj_a.display().to_string();
        let pb_str = proj_b.display().to_string();
        db.blocking(|c| {
            let pa = projects::create(c, "Alpha", &pa_str, 1)?;
            let pb = projects::create(c, "Beta", &pb_str, 2)?;
            c.execute(
                "INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at, cwd)
                 VALUES ('aaaa1111-0000-0000-0000-000000000001', ?1, 'claude_code', 'Alpha Active', 'running', 10, 20, ?2)",
                rusqlite::params![pa, pa_str],
            )?;
            c.execute(
                "INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at, cwd)
                 VALUES ('bbbb2222-0000-0000-0000-000000000002', ?1, 'codex', 'Beta Secret', 'running', 10, 30, ?2)",
                rusqlite::params![pb, pb_str],
            )?;
            c.execute(
                "INSERT INTO token_usage (thread_id, project_id, agent, model, input_tokens, output_tokens, cost_usd, ts)
                 VALUES ('bbbb2222-0000-0000-0000-000000000002', ?1, 'codex', 'gpt-6', 500, 500, 0.02, ?2)",
                rusqlite::params![pb, now_ms()],
            )?;
            Ok(())
        })
        .unwrap();

        let set_inter = |mode: InterChatMode, scope: InterChatScope| {
            db.blocking(move |c| {
                let mut st = crate::app_settings::load(c)?;
                st.inter_chat.mode = mode;
                st.inter_chat.scope = scope;
                crate::app_settings::save(c, st)
            })
            .unwrap();
        };

        let s = Server {
            paths: paths.clone(),
            agent: "claude_code".into(),
            project: Some(proj_a.clone()),
            thread: Some("aaaa1111-0000-0000-0000-000000000001".into()),
        };

        // 1. Scope = Project (mode Read): restricted strictly to Alpha.
        set_inter(InterChatMode::Read, InterChatScope::Project);
        let replies = run(
            &s,
            &[
                call(1, WORKSPACE_TOOL, json!({"action": "projects"})),
                call(2, WORKSPACE_TOOL, json!({"action": "active"})),
                call(3, WORKSPACE_TOOL, json!({"action": "usage", "thread": "bbbb2222"})),
                call(4, WORKSPACE_TOOL, json!({"action": "usage", "thread": "aaaa1111"})),
                call(5, WORKSPACE_TOOL, json!({"action": "overview", "project": "Beta"})),
                call(6, WORKSPACE_TOOL, json!({"action": "overview", "project": "Alpha"})),
                call(7, WORKSPACE_TOOL, json!({"action": "usage", "range": "week"})),
            ],
        );
        assert!(text(&replies[0]).contains("Alpha") && !text(&replies[0]).contains("Beta"), "{}", text(&replies[0]));
        assert!(
            text(&replies[1]).contains("Alpha Active") && !text(&replies[1]).contains("Beta Secret"),
            "{}",
            text(&replies[1])
        );
        assert_eq!(replies[2]["result"]["isError"], true, "other project thread usage blocked in Project scope");
        assert_eq!(replies[3]["result"]["isError"], false, "current project thread usage allowed");
        assert_eq!(replies[4]["result"]["isError"], true, "other project overview blocked in Project scope");
        assert_eq!(replies[5]["result"]["isError"], false, "current project overview allowed");
        assert!(!text(&replies[6]).contains("Beta"), "global usage hides other project names in Project scope");

        // 2. Mode = Off: active & per-thread usage refused; projects & overview still limited to current project.
        set_inter(InterChatMode::Off, InterChatScope::All);
        let replies = run(
            &s,
            &[
                call(10, WORKSPACE_TOOL, json!({"action": "active"})),
                call(11, WORKSPACE_TOOL, json!({"action": "usage", "thread": "aaaa1111"})),
                call(12, WORKSPACE_TOOL, json!({"action": "projects"})),
                call(13, WORKSPACE_TOOL, json!({"action": "overview", "project": "Beta"})),
                call(14, WORKSPACE_TOOL, json!({"action": "usage", "range": "week"})),
            ],
        );
        assert_eq!(replies[0]["result"]["isError"], true, "active refused when inter_chat is Off");
        assert_eq!(replies[1]["result"]["isError"], true, "thread usage refused when inter_chat is Off");
        assert!(text(&replies[2]).contains("Alpha") && !text(&replies[2]).contains("Beta"));
        assert_eq!(replies[3]["result"]["isError"], true, "other project overview refused when Off");
        assert_eq!(replies[4]["result"]["isError"], false, "aggregate usage still works when Off");
        assert!(!text(&replies[4]).contains("Beta"), "aggregate usage hides other project names when Off");

        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
