//! Embedded MCP server exposing Neuron to agents (stdio, JSON-RPC 2.0, one message per line): the global memory
//! (read, search, save, update, delete), the project's `.neuron/context.md` (read, rewrite), and read-only access
//! to the user's other Neuron chats (`neuron_chats`).
//!
//! Agents launch it as `neuron --mcp-memory --db <neuron.db> --memory-file <memory.md> [--agent <kind>]
//! [--project <dir>] [--thread <id>]`: the same executable as the app, so nothing else has to be installed. It opens
//! the shared SQLite database (WAL + busy timeout make it safe next to the running app) and keeps `memory.md` in sync.
//! Without `--project` (Antigravity registers it once, globally), the project is the server's working directory
//! when it holds a `.neuron/context.md`.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::{Memory, MemoryCategory, MemoryPaths, export, import_if_changed};
use crate::agents::events::{AgentKind, ThreadStatus};
use crate::agents::summary;
use crate::app_settings::{InterChatMode, InterChatScope, InterChatSettings};
use crate::db::{Db, chat, memories, projects, threads};
use crate::error::{AppError, AppResult};
use crate::interchat::{
    ChatsSendReply, ChatsStartReply, ChatsWaitReply, DEFAULT_WAIT_TIMEOUT_SEC, MAX_WAIT_TIMEOUT_SEC,
};
use crate::util::now_ms;

/// Name under which agents see the server (tools appear as `mcp__neuron__…` in Claude Code).
pub const SERVER_NAME: &str = "neuron";
/// Every pre-approved tool for the agents Neuron launches. Grouped tools with an `action` rather than one per
/// operation: their definitions sit in every request of every chat. `CHATS_SEND_TOOL` is deliberately excluded
/// so Claude Code asks the user for approval before sending messages to another chat.
pub const TOOL_NAMES: [&str; 3] = [MEMORY_TOOL, CONTEXT_TOOL, CHATS_TOOL];
pub const MEMORY_TOOL: &str = "neuron_memory";
pub const CONTEXT_TOOL: &str = "neuron_project_context";
pub const CHATS_TOOL: &str = "neuron_chats";
pub const CHATS_SEND_TOOL: &str = "neuron_chats_send";
const FLAG: &str = "--mcp-memory";
const DEFAULT_PROTOCOL: &str = "2025-06-18";
/// Short ids shown to agents (UUID prefix, resolved back when unique).
const SHORT_ID: usize = 8;
const MAX_CONTEXT_BYTES: usize = 100 * 1024;
const MAX_CHAT_READ_CHARS: usize = 8_000;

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
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok().filter(|d| d.join(crate::context::CONTEXT_REL).is_file()));
    let server = Server {
        paths: MemoryPaths { db_path: PathBuf::from(db), file_path: PathBuf::from(file) },
        agent: value("--agent").unwrap_or_else(|| "agent".into()),
        project,
        thread: value("--thread").filter(|s| !s.is_empty()),
    };
    match serve(&server, std::io::stdin().lock(), std::io::stdout().lock()) {
        Ok(()) => Some(0),
        Err(err) => {
            tracing::error!(%err, "mcp memory server failed");
            Some(1)
        }
    }
}

/// Serve requests until stdin closes.
pub fn serve(server: &Server, input: impl BufRead, mut output: impl Write) -> AppResult<()> {
    let db = Db::open(&server.paths.db_path)?;
    // Same language as the app (memory.md headings, messages to the agent).
    if let Ok(Some(lang)) = db.blocking(|c| crate::app_settings::load(c)).map(|s| s.language) {
        crate::i18n::set(lang);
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
            Ok(json!({ "tools": tool_definitions(server.project.is_some(), with_chats, with_chats_send) }))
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
fn allows_chats_send(inter_chat: &InterChatSettings, agent: &str) -> bool {
    inter_chat.mode == InterChatMode::Send && (agent == AgentKind::ClaudeCode.as_str() || inter_chat.auto_send_cli)
}

/// Tool list; the project tool only when the server knows the project, `neuron_chats` when inter-chat is enabled,
/// and `neuron_chats_send` when sending is allowed for this agent.
pub fn tool_definitions(with_project: bool, with_chats: bool, with_chats_send: bool) -> Value {
    let categories: Vec<&str> = MemoryCategory::ALL.iter().map(|c| c.as_db()).collect();
    let mut tools = vec![json!({
        "name": MEMORY_TOOL,
        "description": crate::i18n::pick(
            "Mémoire globale de l'utilisateur, partagée par tous ses agents. action : read (tout, ou une category), \
             search (query), save (category + content : une info courte et autonome, seulement si l'utilisateur le \
             demande ou exprime une préférence/règle durable ; jamais de secret), update (id + content et/ou \
             category), delete (id). Les souvenirs sont listés avec leur [id].",
            "The user's global memory, shared by all their agents. action: read (all, or one category), search \
             (query), save (category + content: one short self-contained fact, only when the user asks or states a \
             lasting preference/rule; never secrets), update (id + content and/or category), delete (id). Memories \
             are listed with their [id].",
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["read", "search", "save", "update", "delete"] },
                "category": { "type": "string", "enum": categories },
                "query": { "type": "string" },
                "content": { "type": "string" },
                "id": { "type": "string" },
            },
            "required": ["action"],
        },
    })];
    if with_project {
        tools.push(json!({
            "name": CONTEXT_TOOL,
            "description": crate::i18n::pick(
                "Fichier .neuron/context.md du projet, injecté dans chaque nouveau chat. action : read, ou write \
                 (content = fichier Markdown COMPLET ; lis-le d'abord, garde ce qui reste vrai, reste concis).",
                "The project's .neuron/context.md, injected into every new chat. action: read, or write (content = \
                 the COMPLETE Markdown file; read it first, keep what is still true, stay concise).",
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["read", "write"] },
                    "content": { "type": "string" },
                },
                "required": ["action"],
            },
        }));
    }
    if with_chats {
        tools.push(json!({
            "name": CHATS_TOOL,
            "description": crate::i18n::pick(
                "Liste, lit et cherche dans les autres chats Neuron de l'utilisateur (tous agents, tous projets) \
                 pour réutiliser leur travail ; lecture seule. action : list (filtres optionnels project, agent, \
                 status, query, limit), read (id requis, turns optionnel), search (query requis, limit optionnel), \
                 devices (appareils appairés). device (optionnel, nom d'un appareil appairé) : agit sur les chats de \
                 cet appareil.",
                "Lists, reads and searches the user's other Neuron chats (all agents, all projects) to reuse their \
                 work; read only. action: list (optional filters project, agent, status, query, limit), read (id \
                 required, optional turns), search (query required, optional limit), devices (paired devices). \
                 device (optional, name of a paired device): acts on that device's chats.",
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "read", "search", "devices"] },
                    "device": { "type": "string" },
                    "query": { "type": "string" },
                    "id": { "type": "string" },
                    "project": { "type": "string" },
                    "agent": { "type": "string", "enum": ["claude_code", "antigravity", "codex", "generic"] },
                    "status": { "type": "string" },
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
                "Envoie un message à un autre chat Neuron, en démarre un nouveau ou attend sa réponse. \
                 action : send (id + text : envoie un message et rend la main aussitôt), \
                 start (agent + prompt, optionnels project, title, model : crée un chat et lance le prompt), \
                 wait (id, optionnel timeoutSec par défaut 120, max 600 : attend la fin du tour et renvoie statut, résumé et dernière réponse). \
                 device (optionnel, nom d'un appareil appairé, voir neuron_chats action devices) : chat de cet appareil.",
                "Sends a message to another Neuron chat, starts a new one or waits for its answer. \
                 action: send (id + text: posts a message and returns right away), \
                 start (agent + prompt, optional project, title, model: creates a chat and sends the prompt), \
                 wait (id, optional timeoutSec default 120, max 600: blocks until the turn ends and returns status, summary and last answer). \
                 device (optional, name of a paired device, see neuron_chats action devices): a chat of that device.",
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["send", "start", "wait"] },
                    "device": { "type": "string" },
                    "id": { "type": "string" },
                    "text": { "type": "string" },
                    "agent": { "type": "string", "enum": ["claude_code", "antigravity", "codex", "generic"] },
                    "prompt": { "type": "string" },
                    "project": { "type": "string" },
                    "title": { "type": "string" },
                    "model": { "type": "string" },
                    "timeoutSec": { "type": "integer" },
                },
                "required": ["action"],
            },
        }));
    }
    Value::Array(tools)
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
        (CHATS_TOOL, "list") => "chats_list",
        (CHATS_TOOL, "read") => "chats_read",
        (CHATS_TOOL, "search") => "chats_search",
        (CHATS_TOOL, "devices") => "chats_devices",
        (CHATS_SEND_TOOL, "send") => "chats_send",
        (CHATS_SEND_TOOL, "start") => "chats_start",
        (CHATS_SEND_TOOL, "wait") => "chats_wait",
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
    if op.starts_with("context_") {
        return match project_tool(server.project.as_deref(), op, &args) {
            Ok(text) => text_result(text, false),
            Err(err) => text_result(format!("Erreur : {err}"), true),
        };
    }
    if op == "chats_devices" {
        return match chats_devices(db) {
            Ok(text) => text_result(text, false),
            Err(err) => text_result(format!("Erreur : {err}"), true),
        };
    }
    if op.starts_with("chats_") && args.get("device").and_then(Value::as_str).is_some_and(|d| !d.trim().is_empty()) {
        return match remote_chats_tool(db, server, op, &args) {
            Ok(text) => text_result(text, false),
            Err(err) => text_result(format!("Erreur : {err}"), true),
        };
    }
    if matches!(op, "chats_send" | "chats_start" | "chats_wait") {
        return match chats_send_tool(db, server, op, &args) {
            Ok(text) => text_result(text, false),
            Err(err) => text_result(format!("Erreur : {err}"), true),
        };
    }
    if op.starts_with("chats_") {
        return match chats_tool(db, server, op, &args) {
            Ok(text) => text_result(text, false),
            Err(err) => text_result(format!("Erreur : {err}"), true),
        };
    }
    let file = server.paths.file_path.clone();
    let source = format!("agent:{}", server.agent);
    let outcome: AppResult<String> = db.blocking(move |c| {
        // Edits made in memory.md since the last sync are seen by the agent.
        import_if_changed(c, &file, now_ms())?;
        match op {
            "read" => {
                let all = memories::list(c)?;
                let filtered: Vec<_> = match args.get("category").and_then(Value::as_str) {
                    Some(cat) => all.into_iter().filter(|m| m.category.as_db() == cat).collect(),
                    None => all,
                };
                if filtered.is_empty() {
                    return Ok(crate::tr!("La mémoire est vide pour l'instant.", "The memory is empty for now."));
                }
                Ok(render_with_ids(&filtered))
            }
            "search" => {
                let query = args.get("query").and_then(Value::as_str).unwrap_or_default();
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10);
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
            "save" => {
                let category = args
                    .get("category")
                    .and_then(Value::as_str)
                    .map(MemoryCategory::from_db)
                    .unwrap_or(MemoryCategory::Other);
                let content = args.get("content").and_then(Value::as_str).unwrap_or_default();
                // `content` is no longer required by the schema (one tool for every action).
                if content.trim().is_empty() {
                    return Err(AppError::Invalid(crate::tr!("content manquant", "missing content")));
                }
                let duplicate =
                    memories::list(c)?.into_iter().any(|m| m.content.trim().eq_ignore_ascii_case(content.trim()));
                if duplicate {
                    return Ok(crate::tr!("Déjà en mémoire, rien à ajouter.", "Already in memory, nothing to add."));
                }
                let saved = memories::insert(c, category, content, &source, now_ms())?;
                export(c, &file)?;
                Ok(crate::tr!(
                    "Enregistré [{}] dans « {} » : {}",
                    "Saved [{}] in “{}”: {}",
                    short(&saved.id),
                    saved.category.label(),
                    saved.content
                ))
            }
            "update" => {
                let id = resolve_id(c, args.get("id").and_then(Value::as_str).unwrap_or_default())?;
                let current = memories::get(c, &id)?.ok_or_else(|| AppError::NotFound(id.clone()))?;
                let category = args
                    .get("category")
                    .and_then(Value::as_str)
                    .map(MemoryCategory::from_db)
                    .unwrap_or(current.category);
                let content = args.get("content").and_then(Value::as_str).unwrap_or(&current.content).to_string();
                let saved = memories::update(c, &id, category, &content, now_ms())?;
                export(c, &file)?;
                Ok(crate::tr!(
                    "Modifié [{}] dans « {} » : {}",
                    "Updated [{}] in “{}”: {}",
                    short(&saved.id),
                    saved.category.label(),
                    saved.content
                ))
            }
            "delete" => {
                let id = resolve_id(c, args.get("id").and_then(Value::as_str).unwrap_or_default())?;
                let current = memories::get(c, &id)?.ok_or_else(|| AppError::NotFound(id.clone()))?;
                memories::delete(c, &id)?;
                export(c, &file)?;
                Ok(crate::tr!("Supprimé : {}", "Deleted: {}", current.content))
            }
            other => Err(AppError::Invalid(crate::tr!("outil inconnu : {other}", "unknown tool: {other}"))),
        }
    });
    match outcome {
        Ok(text) => text_result(text, false),
        Err(err) => text_result(format!("Erreur : {err}"), true),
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

fn format_timestamp(conn: &Connection, ms: i64) -> String {
    let secs = ms / 1000;
    conn.query_row("SELECT strftime('%Y-%m-%d %H:%M', ?1, 'unixepoch', 'localtime')", [secs], |r| {
        r.get::<_, Option<String>>(0)
    })
    .ok()
    .flatten()
    .unwrap_or_default()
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
    let mut stmt = conn.prepare_cached("SELECT id, project_id FROM threads WHERE deleted_at IS NULL")?;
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
    let mut filter = threads::ThreadFilter {
        limit: args.get("limit").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(20).min(50),
        title_query: args.get("query").and_then(Value::as_str).map(str::to_string),
        ..Default::default()
    };

    if let Some(raw_agent) = args.get("agent").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        let parsed = AgentKind::ALL.into_iter().find(|k| k.as_str() == raw_agent).ok_or_else(|| {
            AppError::Invalid(crate::tr!("agent inconnu : {raw_agent}", "unknown agent: {raw_agent}"))
        })?;
        filter.agent = Some(parsed);
    }
    if let Some(raw_status) = args.get("status").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        let parsed = ThreadStatus::ALL.into_iter().find(|s| s.as_str() == raw_status).ok_or_else(|| {
            AppError::Invalid(crate::tr!("statut inconnu : {raw_status}", "unknown status: {raw_status}"))
        })?;
        filter.status = Some(parsed);
    }

    if let Some(raw_proj) = args.get("project").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        let Some(pid) = resolve_project_filter(conn, raw_proj)? else {
            return empty_msg();
        };
        if !scope.allows(Some(&pid)) {
            return empty_msg();
        }
        filter.project_id = Some(pid);
    } else {
        match scope {
            ChatScope::All => {}
            ChatScope::Project(pid) => filter.project_id = Some(pid.clone()),
            ChatScope::WithoutProject => filter.only_without_project = true,
            ChatScope::Empty => return empty_msg(),
        }
    }

    let items = threads::list_filtered(conn, &filter)?;
    if items.is_empty() {
        return empty_msg();
    }
    let mut lines = Vec::with_capacity(items.len());
    for t in &items {
        let this_chat =
            if calling_thread == Some(t.id.as_str()) { crate::i18n::pick(" (ce chat)", " (this chat)") } else { "" };
        let mut meta = vec![agent_label(t.agent).to_string()];
        if let Some(proj) = &t.project_name {
            meta.push(crate::tr!("projet {proj}", "project {proj}"));
        }
        meta.push(status_label(t.status).to_string());
        let date = format_timestamp(conn, t.updated_at);
        if !date.is_empty() {
            meta.push(date);
        }
        let summary_suffix = match threads::last_assistant_text(conn, &t.id)? {
            Some(text) => {
                let (_, sum) = summary::turn_summary(&text);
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
    let mut blocks =
        vec![format!("[{}] {}{} — {}", short(&thread.id), display_title(&thread.title), this_chat, meta.join(" · "))];

    let items = chat::history(conn, &id)?;
    let user_positions: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| matches!(item, chat::ChatItem::User { .. }).then_some(i))
        .collect();
    let start = if user_positions.len() > turns { user_positions[user_positions.len() - turns] } else { 0 };

    let mut has_body = false;
    for item in &items[start..] {
        match item {
            chat::ChatItem::User { text, attachments, .. } => {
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
                blocks.push(crate::tr!("\nUtilisateur : {body}", "\nUser: {body}"));
            }
            chat::ChatItem::Text { text, .. } => {
                let clean = summary::strip_marker(text);
                let clean = clean.trim();
                if !clean.is_empty() {
                    has_body = true;
                    blocks.push(crate::tr!("Assistant : {clean}", "Assistant: {clean}"));
                }
            }
            chat::ChatItem::Tool { name, activity, status, .. } => {
                has_body = true;
                let detail = activity.as_deref().map(one_line).filter(|a| !a.is_empty() && a != name);
                let state = match status {
                    chat::ToolStatus::Error => crate::i18n::pick(" (erreur)", " (error)"),
                    chat::ToolStatus::Denied => crate::i18n::pick(" (refusé)", " (denied)"),
                    _ => "",
                };
                match detail {
                    Some(d) => blocks.push(format!("• {name}: {d}{state}")),
                    None => blocks.push(format!("• {name}{state}")),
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
            chat::ChatItem::Thinking { .. } | chat::ChatItem::Turn { .. } | chat::ChatItem::Permission { .. } => {}
        }
    }
    if !has_body {
        blocks.push(crate::tr!("(aucun message)", "(no messages)"));
    }
    Ok(cap_tail(&blocks.join("\n"), MAX_CHAT_READ_CHARS))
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

    // Chats whose title matches (within scope).
    let mut title_filter = threads::ThreadFilter {
        title_query: Some(query.to_string()),
        include_archived: true,
        limit: limit as u32,
        ..Default::default()
    };
    match scope {
        ChatScope::All => {}
        ChatScope::Project(pid) => title_filter.project_id = Some(pid.clone()),
        ChatScope::WithoutProject => title_filter.only_without_project = true,
        ChatScope::Empty => {}
    }
    for t in threads::list_filtered(conn, &title_filter)? {
        let kind = crate::i18n::pick("titre", "title");
        lines.push(format!(
            "[{}] {} ({kind}) — {} · {}",
            short(&t.id),
            display_title(&t.title),
            agent_label(t.agent),
            status_label(t.status),
        ));
    }

    // Full-text message hits (within scope).
    let msg_hits = chat::search_messages(conn, query, 100)?;
    for h in msg_hits.into_iter().filter(|h| scope.allows(h.project_id.as_deref())).take(limit) {
        let snippet = one_line(&h.snippet).replace('\u{2}', "«").replace('\u{3}', "»");
        let role = if h.role == "user" {
            crate::i18n::pick("utilisateur", "user")
        } else {
            crate::i18n::pick("assistant", "assistant")
        };
        lines.push(format!("[{}] {} ({role}) : {}", short(&h.thread_id), display_title(&h.thread_title), snippet));
    }

    if lines.is_empty() {
        return Ok(crate::tr!("Aucun résultat pour « {query} ».", "No results for “{query}”."));
    }
    Ok(lines.join("\n"))
}

fn control_rt() -> AppResult<&'static tokio::runtime::Runtime> {
    static RT: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    match RT
        .get_or_init(|| tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string()))
    {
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
                        }),
                        Duration::from_secs(60),
                    ))
                }
                "chats_wait" => {
                    let raw_id = args.get("id").and_then(Value::as_str).unwrap_or_default();
                    let id = resolve_thread_id(c, raw_id, &scope)?;
                    let timeout_sec = args
                        .get("timeoutSec")
                        .or_else(|| args.get("timeout_sec"))
                        .and_then(Value::as_u64)
                        .unwrap_or(DEFAULT_WAIT_TIMEOUT_SEC)
                        .clamp(1, MAX_WAIT_TIMEOUT_SEC);
                    Ok((
                        "chats_wait",
                        json!({ "threadId": id, "timeoutSec": timeout_sec }),
                        Duration::from_secs(timeout_sec + 30),
                    ))
                }
                other => Err(AppError::Invalid(crate::tr!("outil inconnu : {other}", "unknown tool: {other}"))),
            }
        })?
    };

    let response = relay_control(data_dir, method, payload, timeout)?;
    format_send_reply(method, response, None)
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
        "chats_wait" => {
            let reply: ChatsWaitReply = serde_json::from_value(response)?;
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
            if let Some(ans) = reply.answer.as_deref().filter(|s| !s.is_empty()) {
                out.push(crate::tr!("\nRéponse :\n{ans}", "\nAnswer:\n{ans}"));
            } else if reply.summary.is_none() {
                out.push(crate::tr!("(aucune réponse pour l'instant)", "(no answer yet)"));
            }
            Ok(out.join("\n"))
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
        let mut lines = Vec::with_capacity(hosts.len() + 1);
        for h in &hosts {
            let seen = h.last_seen.map(|ms| format_timestamp(c, ms)).filter(|d| !d.is_empty());
            let id = h.node_id.get(..10).unwrap_or(&h.node_id);
            match seen {
                Some(date) => lines.push(crate::tr!("- {} [{id}] — vu le {date}", "- {} [{id}] — seen {date}", h.name)),
                None => lines.push(format!("- {} [{id}]", h.name)),
            }
        }
        lines.push(crate::tr!(
            "\nPasse device: \"<nom>\" à neuron_chats (list, read, search) ou neuron_chats_send pour agir sur ses chats.",
            "\nPass device: \"<name>\" to neuron_chats (list, read, search) or neuron_chats_send to act on its chats."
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
    let remote_op = op.trim_start_matches("chats_").to_string();
    let sending = matches!(remote_op.as_str(), "send" | "start" | "wait");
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
    let timeout = if remote_op == "wait" {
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
        "list" | "read" | "search" => {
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
            2,
            "memory + chats tools outside a project (default mode Read)"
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
        assert_eq!(replies[0]["result"]["tools"].as_array().unwrap().len(), 3);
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

        // Send + auto_send_cli=false: Claude Code gets it, Codex & Antigravity do NOT.
        let claude = list_for(InterChatMode::Send, false, "claude_code");
        assert!(claude.contains(&CHATS_TOOL.to_string()));
        assert!(claude.contains(&CHATS_SEND_TOOL.to_string()));
        for agent in ["codex", "antigravity"] {
            let tools = list_for(InterChatMode::Send, false, agent);
            assert!(tools.contains(&CHATS_TOOL.to_string()));
            assert!(!tools.contains(&CHATS_SEND_TOOL.to_string()), "{agent} must not see send without autoSendCli");
        }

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
}
