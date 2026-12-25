//! Running agent sessions (one per thread) and their event pumps.
//!
//! Each session runs in background tasks: opening another thread or switching project never blocks or
//! stops a running one. The pump persists adapter events to SQLite and emits normalized events.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::agents::access;
use crate::agents::activity::tool_activity;
use crate::agents::antigravity::AntigravityAdapter;
use crate::agents::claude::ClaudeCodeAdapter;
use crate::agents::codex::CodexAdapter;
use crate::agents::events::{
    AGENT_EVENT_CHANNEL, AgentEvent, AgentEventEnvelope, AgentKind, SubagentSource, SubagentStatus, ThreadStatus,
    TokenUsage,
};
use crate::agents::generic::GenericAdapter;
use crate::agents::subagents::{self, ProcAgent, SubagentTracker, TrackerUpdate};
use crate::agents::task_plan::TaskPlanTracker;
use crate::agents::{
    AdapterEvent, AgentAdapter, PermissionDecision, SessionCommand, SessionSpec, TurnPid, kill_process_tree,
};
use crate::db::Db;
use crate::db::chat::{self, ToolStatus};
use crate::db::threads::{self, ThreadRuntime};
use crate::error::{AppError, AppResult};
use crate::events::{self, EventSink};
use crate::state::Shared;
use crate::util::now_ms;

/// How long a stop request may take before the process tree is killed.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// Coalesce consecutive `TextDelta` chunks for the same `(item_id, channel)` before emitting over IPC.
const DELTA_COALESCE_WINDOW: Duration = Duration::from_millis(20);
const DELTA_COALESCE_MAX_BYTES: usize = 4096;

struct PendingDelta {
    item_id: String,
    channel: crate::agents::events::DeltaChannel,
    text: String,
    flush_at: tokio::time::Instant,
}

fn flush_pending_delta(pending: &mut Option<PendingDelta>, sink: &dyn EventSink, thread_id: &str) {
    if let Some(d) = pending.take()
        && !d.text.is_empty()
    {
        emit(sink, thread_id, AgentEvent::MessageDelta { message_id: d.item_id, channel: d.channel, text: d.text });
    }
}

fn push_pending_delta(
    pending: &mut Option<PendingDelta>,
    sink: &dyn EventSink,
    thread_id: &str,
    item_id: String,
    channel: crate::agents::events::DeltaChannel,
    text: String,
) {
    if text.is_empty() {
        return;
    }
    if let Some(d) = pending.as_mut()
        && d.item_id == item_id
        && d.channel == channel
    {
        d.text.push_str(&text);
        if d.text.len() >= DELTA_COALESCE_MAX_BYTES {
            flush_pending_delta(pending, sink, thread_id);
        }
        return;
    }
    flush_pending_delta(pending, sink, thread_id);
    if text.len() >= DELTA_COALESCE_MAX_BYTES {
        emit(sink, thread_id, AgentEvent::MessageDelta { message_id: item_id, channel, text });
    } else {
        *pending = Some(PendingDelta {
            item_id,
            channel,
            text,
            flush_at: tokio::time::Instant::now() + DELTA_COALESCE_WINDOW,
        });
    }
}

/// One background task currently running under a live session (Claude Code `run_in_background: true`).
#[derive(Debug, Clone)]
struct BackgroundTask {
    task_id: Option<String>,
}

struct PendingPermission {
    tool_name: String,
    description: String,
    input: Value,
    seq: u64,
}

/// Earlier `/btw` exchanges sent with a new one.
const SIDE_HISTORY: u32 = 10;
const SIDE_TIMEOUT: Duration = Duration::from_secs(180);

struct ActiveSession {
    commands: mpsc::UnboundedSender<SessionCommand>,
    pid: Option<u32>,
    /// Current per-turn process (Codex, generic CLIs).
    turn_pid: Option<TurnPid>,
    /// Agent CLIs this session started (commands, process tree).
    subagents: SubagentTracker,
    /// Running background tasks launched by this session: `tool_call_id` → task metadata.
    bg_tasks: HashMap<String, BackgroundTask>,
    /// Unique per spawn, so a late `Exited` from an old process never removes a newer session.
    generation: u64,
    /// Pending permission requests: request id → live approval details (included in history while unanswered).
    pending: HashMap<String, PendingPermission>,
    /// Monotonic sequence for ordering live pending permissions deterministically in history.
    pending_seq: u64,
    /// Events Neuron itself feeds into the pump, in order with the CLI's (status after an approval).
    inject: mpsc::UnboundedSender<AdapterEvent>,
    stop_requested: bool,
    shutdown_requested: bool,
    /// Model/effort/permissions changed: restart (with --resume) before the next prompt.
    stale: bool,
    /// A turn is in progress (from the prompt until TurnComplete).
    busy: bool,
    /// When the current turn's first prompt was sent (total time shown under the turn).
    turn_started: Option<Instant>,
    /// Effective permission mode of the current turn (`"plan"` only if the turn stayed in Plan mode).
    turn_permission_mode: Option<String>,
    /// Last time the session became idle (idle-shutdown reaper).
    idle_since: Instant,
    /// Cross-device workspace target when this session operates on another paired device.
    workspace: Option<crate::db::threads::WorkspaceRuntime>,
    /// Current permission mode (kept in sync for remote MCP `read_only` enforcement).
    permission_mode: String,
    /// When `permission_mode == "plan"`, auto-approve non-interactive inspection tools (e.g. Bash, MCP).
    plan_auto_approve: bool,
    /// Unified diffs returned by remote `Write`/`Edit` tool calls, drained when `ToolCallResult` arrives.
    remote_changes: Vec<crate::agents::file_changes::FileChange>,
    /// Side questions (`/btw`) waiting for their answer, by request id. Dropped with the session.
    side_questions: HashMap<String, tokio::sync::oneshot::Sender<Result<String, String>>>,
    /// Live task plan / steps reported by the agent for this chat.
    task_plan: TaskPlanTracker,
    /// Scoped MCP session token issued for this active session (revoked on shutdown/exit).
    mcp_token: Option<String>,
}

impl ActiveSession {
    fn pids(&self) -> Vec<u32> {
        let mut pids: Vec<u32> = self.pid.into_iter().collect();
        if let Some(turn) = &self.turn_pid {
            let pid = turn.load(std::sync::atomic::Ordering::Acquire);
            if pid != 0 && !pids.contains(&pid) {
                pids.push(pid);
            }
        }
        pids
    }
}

pub struct AgentRegistry {
    sessions: Mutex<HashMap<String, ActiveSession>>,
    adapters: HashMap<AgentKind, Arc<dyn AgentAdapter>>,
    /// Serializes session spawning (avoids double spawn on fast double-send).
    spawn_lock: tokio::sync::Mutex<u64>,
    /// Chats stopped while their process was still being started: their prompt is never sent.
    pending_stops: Mutex<std::collections::HashSet<String>>,
    /// Neuron executable + memory paths: every session gets the memory MCP server (None in tests).
    mcp: Option<(PathBuf, crate::memory::MemoryPaths)>,
    /// Local control channel auth manager (issues and revokes per-session MCP tokens).
    control_auth: Arc<crate::control::ControlAuth>,
}

impl Default for AgentRegistry {
    fn default() -> Self {
        Self::new(None, Arc::new(crate::control::ControlAuth::new()))
    }
}

/// Run an Antigravity local command (`/quota`…) for a chat: its output becomes a command card.
/// Runs a local Neuron slash command (`/skills`, `/plugin`, `/doctor`, `/quota`, `/status`, `/cost`…) outside the
/// model session and persists its output as a `command` card (or an `error` card on failure).
async fn run_local_command(
    events: Arc<dyn EventSink>,
    db: Db,
    rt: ThreadRuntime,
    cmd: crate::agents::local_commands::LocalCommand,
    track_status: bool,
) {
    let outcome = crate::agents::local_commands::run(&db, &events, &rt, &cmd).await.map_err(|e| e.to_string());
    let meta = json!({ "name": &cmd.name });
    finish_local_command(events, db, rt.id, cmd.name, meta, outcome, track_status).await;
}

/// Saves and shows the outcome of a command run outside the turn (`meta`: stored with the output, has its `name`).
async fn finish_local_command(
    events: Arc<dyn EventSink>,
    db: Db,
    id: String,
    name: String,
    meta: Value,
    outcome: Result<String, String>,
    track_status: bool,
) {
    let status = if outcome.is_ok() { ThreadStatus::Done } else { ThreadStatus::Error };
    let item_id = uuid::Uuid::new_v4().to_string();
    let saved = {
        let (tid, mid, outcome) = (id.clone(), item_id.clone(), outcome.clone());
        db.call(move |c| {
            let now = now_ms();
            match &outcome {
                Ok(text) => chat::insert_message(c, &mid, &tid, "command", text, Some(&meta), now)?,
                Err(message) => {
                    let meta = access::error_meta(access::classify_error(message));
                    chat::insert_message(c, &mid, &tid, "error", message, meta.as_ref(), now)?
                }
            }
            if track_status {
                threads::set_status(c, &tid, status, now)?;
            }
            Ok(())
        })
        .await
    };
    if let Err(err) = saved {
        tracing::warn!(thread = %id, command = %name, %err, "local command not saved");
    }
    match outcome {
        Ok(text) => emit(events.as_ref(), &id, AgentEvent::CommandOutput { message_id: item_id, name, text }),
        Err(message) => {
            let issue = access::classify_error(&message);
            emit(events.as_ref(), &id, AgentEvent::ThreadError { message, fatal: false, issue })
        }
    }
    if track_status {
        emit(events.as_ref(), &id, AgentEvent::ThreadStatusChanged { status, detail: None });
    }
}

pub(crate) fn emit_event(events: &dyn EventSink, thread_id: &str, event: AgentEvent) {
    emit(events, thread_id, event);
}

/// CLI error when a resumed conversation/session id no longer exists on disk (Antigravity, Claude Code, Codex).
fn is_missing_session_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    if lower.contains("no conversation found with session id") || lower.contains("no rollout found") {
        return true;
    }
    lower.contains("not found")
        && (lower.contains("conversation") || lower.contains("session") || lower.contains("thread"))
}

fn stale_session_reset_message() -> String {
    crate::tr!(
        "L'ancienne session de l'agent est introuvable (expirée ou supprimée) et a été réinitialisée. Clique sur « Renvoyer » pour continuer ce chat sur une nouvelle session.",
        "The agent's previous session could not be found (expired or deleted) and was reset. Click “Resend” to continue this chat on a fresh session."
    )
}

/// A sub-agent event for an agent CLI started by the chat's agent (fields not given: unknown / unchanged).
fn cli_subagent_event(tool_call_id: String, status: SubagentStatus, source: SubagentSource) -> AgentEvent {
    AgentEvent::SubagentUpdate {
        tool_call_id,
        description: None,
        subagent_type: None,
        status,
        tool_uses: None,
        tokens: None,
        last_tool: None,
        source,
        agent: None,
        model: None,
        command: None,
        pid: None,
        output: None,
        parent_tool_call_id: None,
        parent_node_id: None,
        prompt: None,
        message_count: None,
        started_at: None,
        ended_at: None,
    }
}

/// Emit finished updates for any sub-agents still tracked when a turn ends or a chat stops / exits.
fn finish_subagents(
    events: &dyn EventSink,
    thread_id: &str,
    entries: Vec<(String, SubagentSource)>,
    status: SubagentStatus,
) {
    let now = now_ms();
    for (id, source) in entries {
        let mut ev = cli_subagent_event(id, status, source);
        if let AgentEvent::SubagentUpdate { ended_at, .. } = &mut ev {
            *ended_at = Some(now);
        }
        emit(events, thread_id, ev);
    }
}

/// Command lines shown in the UI are cut to this many characters.
const COMMAND_SHOWN: usize = 400;

fn shorten(text: &str) -> String {
    if text.chars().count() <= COMMAND_SHOWN {
        return text.to_string();
    }
    format!("{}…", text.chars().take(COMMAND_SHOWN - 1).collect::<String>())
}

fn emit(events: &dyn EventSink, thread_id: &str, event: AgentEvent) {
    let envelope = AgentEventEnvelope { thread_id: thread_id.to_string(), ts: now_ms(), event };
    events::emit(events, AGENT_EVENT_CHANNEL, &envelope);
}

/// A message could not reach its agent: the chat must not stay « starting » (the caller reports the error itself).
async fn start_failed(db: &Db, events: &dyn EventSink, thread_id: &str) {
    let id = thread_id.to_string();
    if let Err(err) = db.call(move |c| threads::set_status(c, &id, ThreadStatus::Error, now_ms())).await {
        tracing::warn!(%err, thread = %thread_id, "could not record the failed start");
    }
    emit(events, thread_id, AgentEvent::ThreadStatusChanged { status: ThreadStatus::Error, detail: None });
}

/// "Corrige le bug de login\n…" → "Corrige le bug de login" (≤ 60 chars).
pub fn title_from_prompt(prompt: &str) -> String {
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Nouveau thread");
    if line.chars().count() > 60 {
        format!("{}…", line.chars().take(59).collect::<String>().trim_end())
    } else {
        line.to_string()
    }
}

/// Root of the chat's project (its working directory), when the chat belongs to one.
fn project_root(runtime: &ThreadRuntime) -> Option<&std::path::Path> {
    runtime.project_id.as_ref().and(runtime.cwd.as_deref()).map(std::path::Path::new)
}

/// Last context usage emitted for a chat: (used tokens, window, compaction %, compaction time).
type ContextSnapshot = (i64, Option<i64>, Option<u8>, Option<i64>);

/// Events that mean the agent is working on a turn (as opposed to bookkeeping or the end of a turn).
fn marks_agent_working(event: &AdapterEvent) -> bool {
    match event {
        AdapterEvent::Status { status, .. } => status.is_active(),
        AdapterEvent::TextDelta { .. }
        | AdapterEvent::BlockCompleted { .. }
        | AdapterEvent::ToolCallStart { .. }
        | AdapterEvent::PermissionRequest { .. } => true,
        _ => false,
    }
}

/// Tools that always require an explicit interactive response from the user and must never be auto-approved.
fn is_interactive_permission_tool(tool_name: &str) -> bool {
    matches!(tool_name, "ExitPlanMode" | "AskUserQuestion" | "ask_question")
}

/// Direct file-editing tools that Plan mode must never auto-approve silently.
fn is_plan_protected_edit_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "Edit"
            | "Write"
            | "NotebookEdit"
            | "MultiEdit"
            | "edit_file"
            | "write_file"
            | "write_to_file"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "mcp__neuron_remote__remote_write"
            | "mcp__neuron_remote__remote_edit"
            | "mcp__neuron_remote__remote_run"
            | "neuron_remote.remote_write"
            | "neuron_remote.remote_edit"
            | "neuron_remote.remote_run"
            | "mcp__neuron__neuron_chats_send"
            | "neuron.neuron_chats_send"
    )
}

/// Whether Neuron should auto-approve a `PermissionRequest` for the session's current permission state.
fn should_auto_approve_permission(permission_mode: &str, plan_auto_approve: bool, tool_name: &str) -> bool {
    if is_interactive_permission_tool(tool_name) {
        return false;
    }
    if permission_mode == "bypassPermissions" {
        return true;
    }
    permission_mode == "plan" && plan_auto_approve && !is_plan_protected_edit_tool(tool_name)
}

impl AgentRegistry {
    /// What the agent is told about Neuron (memory, inter-chat, project context, remote workspace). None for generic CLIs.
    async fn intro(&self, db: &Db, runtime: &ThreadRuntime) -> Option<String> {
        if runtime.agent == AgentKind::Generic {
            return None;
        }
        let inter_chat = db.call(|c| crate::app_settings::load(c)).await.map(|s| s.inter_chat).unwrap_or_default();
        let allows_send = crate::memory::mcp::allows_chats_send(&inter_chat, runtime.agent.as_str());
        let memory_file = self.mcp.as_ref().map(|(_, paths)| paths.file_path.as_path());
        let mut intro = crate::context::neuron_intro(
            memory_file,
            project_root(runtime),
            runtime.workspace.as_ref().map(|w| &w.target),
            inter_chat.mode,
            allows_send,
        );
        let id = runtime.id.clone();
        let group = db
            .call(move |c| {
                let Some(group) = crate::db::groups::group_of(c, &id)? else { return Ok(None) };
                let handles: Vec<String> =
                    crate::db::groups::member_rows(c, &group)?.into_iter().map(|m| m.handle).collect();
                Ok(Some((crate::db::groups::author(c, &id)?.handle, handles)))
            })
            .await;
        if let Ok(Some((handle, handles))) = group {
            intro.push_str(&crate::group::intro(&handle, &handles));
        }
        Some(intro)
    }

    pub fn new(
        mcp: Option<(PathBuf, crate::memory::MemoryPaths)>,
        control_auth: Arc<crate::control::ControlAuth>,
    ) -> Self {
        let mut adapters: HashMap<AgentKind, Arc<dyn AgentAdapter>> = HashMap::new();
        adapters.insert(AgentKind::ClaudeCode, Arc::new(ClaudeCodeAdapter::default()));
        adapters.insert(AgentKind::Antigravity, Arc::new(AntigravityAdapter::default()));
        adapters.insert(AgentKind::Codex, Arc::new(CodexAdapter::default()));
        adapters.insert(AgentKind::Generic, Arc::new(GenericAdapter));
        Self {
            sessions: Mutex::new(HashMap::new()),
            adapters,
            spawn_lock: tokio::sync::Mutex::new(0),
            pending_stops: Mutex::new(std::collections::HashSet::new()),
            mcp,
            control_auth,
        }
    }

    /// Replaces the CLIs with scripted agents.
    #[cfg(test)]
    pub fn with_adapters(control_auth: Arc<crate::control::ControlAuth>, adapters: Vec<Arc<dyn AgentAdapter>>) -> Self {
        let adapters = adapters.into_iter().map(|a| (a.kind(), a)).collect();
        Self { adapters, ..Self::new(None, control_auth) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, ActiveSession>> {
        // A poisoned map only means a panic happened while holding it; the data is still usable.
        self.sessions.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn supports(&self, agent: AgentKind) -> bool {
        self.adapters.contains_key(&agent)
    }

    pub fn is_running(&self, thread_id: &str) -> bool {
        self.lock().contains_key(thread_id)
    }

    pub fn running_ids(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }

    /// Active cross-device workspace target + permission mode for a running thread (used by `control.rs`).
    pub fn active_workspace(&self, thread_id: &str) -> Option<(crate::db::threads::WorkspaceRuntime, String)> {
        self.lock().get(thread_id).and_then(|s| s.workspace.clone().map(|ws| (ws, s.permission_mode.clone())))
    }

    /// Records a diff produced on a remote target device so the pump attaches it to the matching `ToolCallResult`.
    pub fn push_remote_change(&self, thread_id: &str, change: crate::agents::file_changes::FileChange) {
        if let Some(s) = self.lock().get_mut(thread_id) {
            s.remote_changes.push(change);
        }
    }

    fn take_remote_changes(
        &self,
        thread_id: &str,
        hint_path: Option<&str>,
    ) -> Vec<crate::agents::file_changes::FileChange> {
        let mut sessions = self.lock();
        let Some(s) = sessions.get_mut(thread_id) else { return Vec::new() };
        if s.remote_changes.is_empty() {
            return Vec::new();
        }
        if let Some(hint) = hint_path {
            let norm = hint.replace('\\', "/");
            if let Some(pos) = s.remote_changes.iter().position(|c| c.path == norm || norm.ends_with(&c.path)) {
                return vec![s.remote_changes.remove(pos)];
            }
        }
        vec![s.remote_changes.remove(0)]
    }

    /// Send a user turn, spawning (or resuming) the session if needed.
    pub async fn send_prompt(
        self: &Arc<Self>,
        state: &Shared,
        thread_id: &str,
        text: &str,
        attachments: Vec<crate::attachments::Attachment>,
        origin: Option<chat::InterChatOrigin>,
    ) -> AppResult<()> {
        let db = &state.db;
        let sink = state.events.as_ref();
        let text = text.trim().to_string();
        if text.is_empty() && attachments.is_empty() {
            return Err(AppError::Invalid(crate::tr!("message vide", "empty message")));
        }

        let runtime = {
            let id = thread_id.to_string();
            db.call(move |c| threads::runtime(c, &id)).await?
        }
        .ok_or_else(|| AppError::NotFound(format!("thread {thread_id}")))?;

        // Reject mutating slash commands injected from another chat / agent.
        if origin.is_some() && crate::agents::local_commands::is_mutating_slash(&text) {
            return Err(AppError::Invalid(crate::tr!(
                "les commandes modifiant la configuration sont interdites depuis un autre chat",
                "configuration-mutating slash commands are not allowed from another chat"
            )));
        }

        let side_question = crate::agents::local_commands::side_question(runtime.agent, &text);
        if side_question.as_deref() == Some("") {
            return Err(AppError::Invalid(crate::tr!("écris ta question après /btw", "type your question after /btw")));
        }
        if side_question.is_some() && !attachments.is_empty() {
            return Err(AppError::Invalid(crate::tr!(
                "/btw n'accepte pas de pièce jointe",
                "/btw does not accept attachments"
            )));
        }

        // Local slash commands handled by Neuron itself (/skills, /plugin, /doctor, /hooks, /quota, /status…).
        let busy = self.lock().get(thread_id).is_some_and(|s| s.busy);
        let local = attachments
            .is_empty()
            .then(|| {
                crate::agents::local_commands::match_command(runtime.agent, &text).or_else(|| {
                    busy.then(|| crate::agents::local_commands::match_while_busy(runtime.agent, &text)).flatten()
                })
            })
            .flatten();
        if local.is_none() && crate::agents::local_commands::native_command_invalidates_slash(&text) {
            crate::agents::slash::invalidate(Some(runtime.agent), None);
        }
        // A command typed while the agent works must not touch the turn's status.
        // A side question never does: a turn may start or end before its answer.
        let track_status = side_question.is_none() && (local.is_none() || !busy);

        // Persist the user message first so it is never lost, even if the spawn fails.
        let message_id = uuid::Uuid::new_v4().to_string();
        let first_message = {
            let (id, mid, t, project) =
                (thread_id.to_string(), message_id.clone(), text.clone(), runtime.project_id.clone());
            let mut meta_obj = serde_json::Map::new();
            if !attachments.is_empty() {
                if let Ok(val) = serde_json::to_value(&attachments) {
                    meta_obj.insert("attachments".into(), val);
                }
            }
            if let Some(ref from) = origin {
                if let Ok(val) = serde_json::to_value(from) {
                    meta_obj.insert("interChat".into(), val);
                }
            }
            let meta = (!meta_obj.is_empty()).then_some(Value::Object(meta_obj));
            let record_in_history = origin.is_none();
            let first_name = attachments.first().map(|a| a.name.clone());
            db.call(move |c| {
                let now = now_ms();
                let first = threads::user_message_count(c, &id)? == 0;
                chat::insert_message(c, &mid, &id, "user", &t, meta.as_ref(), now)?;
                if !t.is_empty() && record_in_history {
                    chat::record_prompt(c, project.as_deref(), &t, now)?;
                }
                let title = match (&t, first_name) {
                    (t, Some(name)) if t.is_empty() => name,
                    (t, _) => title_from_prompt(t),
                };
                threads::set_title_if_empty(c, &id, &title)?;
                if track_status {
                    threads::set_status(c, &id, ThreadStatus::Starting, now)?;
                }
                Ok(first)
            })
            .await?
        };
        emit(
            sink,
            thread_id,
            AgentEvent::UserMessage { message_id, text: text.clone(), attachments: attachments.clone(), from: origin },
        );
        if let Some(question) = side_question {
            let (registry, state) = (Arc::clone(self), Arc::clone(state));
            tauri::async_runtime::spawn(async move {
                let meta = json!({ "name": "btw", "question": &question });
                let outcome = registry.ask_side_question(&state, &runtime, question).await.map_err(|e| e.to_string());
                let (events, db) = (Arc::clone(&state.events), state.db.clone());
                finish_local_command(events, db, runtime.id, "btw".into(), meta, outcome, false).await;
            });
            return Ok(());
        }
        if let Some(cmd) = local {
            if track_status {
                emit(sink, thread_id, AgentEvent::ThreadStatusChanged { status: ThreadStatus::Starting, detail: None });
            }
            let (events, db, runtime) = (Arc::clone(&state.events), db.clone(), runtime.clone());
            tauri::async_runtime::spawn(async move { run_local_command(events, db, runtime, cmd, track_status).await });
            return Ok(());
        }
        // Agents without a system-prompt option get the Neuron intro + project context in front of the first
        // message (the stored message stays what the user typed).
        let supports_system = self.adapters.get(&runtime.agent).is_some_and(|a| a.supports_system_prompt());
        let text = if first_message && !supports_system {
            match (self.intro(db, &runtime).await, runtime.context.as_deref()) {
                (Some(intro), ctx) => {
                    crate::context::as_preamble(&crate::context::session_instructions(&intro, ctx), &text)
                }
                (None, Some(ctx)) => crate::context::as_preamble(ctx, &text),
                (None, None) => text,
            }
        } else if !supports_system && runtime.agent != AgentKind::Generic {
            // They only saw the intro once: keep the end-of-answer summary line alive.
            format!("{text}\n\n{}", crate::context::summary_reminder())
        } else {
            text
        };
        emit(sink, thread_id, AgentEvent::ThreadStatusChanged { status: ThreadStatus::Starting, detail: None });
        // A stop from before this message must not cancel it.
        self.pending_stops.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(thread_id);

        for attempt in 0..2 {
            let sender = match self.ensure_session(state, &runtime).await {
                Ok(sender) => sender,
                // CLI missing: a chat error with the « Installer » action rather than a failed send.
                Err(err @ AppError::AgentNotInstalled(_)) => {
                    let message = err.to_string();
                    let issue = Some(access::AccessIssue::NotInstalled);
                    let (tid, m) = (thread_id.to_string(), message.clone());
                    db.call(move |c| {
                        let now = now_ms();
                        let meta = access::error_meta(issue);
                        chat::insert_message(
                            c,
                            &uuid::Uuid::new_v4().to_string(),
                            &tid,
                            "error",
                            &m,
                            meta.as_ref(),
                            now,
                        )?;
                        threads::set_status(c, &tid, ThreadStatus::Error, now)
                    })
                    .await?;
                    emit(sink, thread_id, AgentEvent::ThreadError { message, fatal: false, issue });
                    emit(
                        sink,
                        thread_id,
                        AgentEvent::ThreadStatusChanged { status: ThreadStatus::Error, detail: None },
                    );
                    return Ok(());
                }
                Err(err) => {
                    start_failed(db, sink, thread_id).await;
                    return Err(err);
                }
            };
            // Stopped while the process was starting (or right after insertion): never send this prompt.
            let stopped_before_send =
                self.pending_stops.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(thread_id)
                    || self.lock().get(thread_id).is_some_and(|s| s.stop_requested);
            if stopped_before_send {
                tracing::info!(thread = %thread_id, "prompt dropped: stopped while the agent was starting");
                return Ok(());
            }
            let turn = crate::agents::UserTurn { text: text.clone(), attachments: attachments.clone() };
            let sent_ok = {
                let mut sessions = self.lock();
                if let Some(s) = sessions.get_mut(thread_id) {
                    if s.stop_requested {
                        tracing::info!(thread = %thread_id, "prompt dropped: session already stopping");
                        return Ok(());
                    }
                    if sender.send(SessionCommand::Prompt(turn)).is_ok() {
                        if !s.busy {
                            s.turn_started = Some(Instant::now());
                            s.turn_permission_mode = Some(s.permission_mode.clone());
                        }
                        s.busy = true;
                        s.task_plan.mark_new_turn();
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if sent_ok {
                return Ok(());
            }
            // The process died between spawn and send: drop it and retry once with a fresh one.
            self.lock().remove(thread_id);
            tracing::warn!(thread = %thread_id, attempt, "session gone, respawning");
        }
        start_failed(db, sink, thread_id).await;
        Err(AppError::Other(crate::tr!(
            "la session de l'agent s'est arrêtée immédiatement",
            "the agent session stopped right away"
        )))
    }

    /// `/btw`: asks the chat's session a question apart from its turn, which goes on. The CLI answers from the
    /// conversation, without tools, and keeps no trace of it.
    async fn ask_side_question(
        self: &Arc<Self>,
        state: &Shared,
        runtime: &ThreadRuntime,
        question: String,
    ) -> AppResult<String> {
        let tid = runtime.id.clone();
        let history = state.db.call(move |c| chat::side_exchanges(c, &tid, SIDE_HISTORY)).await?;
        // `ensure_session` restarts a session whose settings changed: never while it works.
        let working = self.lock().get(&runtime.id).is_some_and(|s| s.busy && !s.shutdown_requested);
        if !working {
            self.ensure_session(state, runtime).await?;
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let stopped = || {
            AppError::Other(crate::tr!(
                "la session de l'agent s'est arrêtée avant de répondre",
                "the agent session stopped before answering"
            ))
        };
        {
            let mut sessions = self.lock();
            let session = sessions.get_mut(&runtime.id).ok_or_else(stopped)?;
            let command = SessionCommand::SideQuestion { request_id: request_id.clone(), question, history };
            session.commands.send(command).map_err(|_| stopped())?;
            session.side_questions.insert(request_id.clone(), tx);
        }
        match tokio::time::timeout(SIDE_TIMEOUT, rx).await {
            Ok(Ok(Ok(answer))) if !answer.trim().is_empty() => Ok(answer),
            Ok(Ok(Ok(_))) => Err(AppError::Other(crate::tr!("réponse vide", "empty answer"))),
            Ok(Ok(Err(message))) => Err(AppError::Other(format!("/btw: {message}"))),
            Ok(Err(_)) => Err(stopped()),
            Err(_) => {
                if let Some(s) = self.lock().get_mut(&runtime.id) {
                    s.side_questions.remove(&request_id);
                }
                Err(AppError::Other(crate::tr!("pas de réponse à /btw", "no answer to /btw")))
            }
        }
    }

    async fn ensure_session(
        self: &Arc<Self>,
        state: &Shared,
        runtime: &ThreadRuntime,
    ) -> AppResult<mpsc::UnboundedSender<SessionCommand>> {
        let mut generation = self.spawn_lock.lock().await;
        let stale = self.lock().get(&runtime.id).map(|s| s.stale);
        match stale {
            Some(false) => {
                if let Some(s) = self.lock().get(&runtime.id) {
                    return Ok(s.commands.clone());
                }
            }
            // Settings changed since this process started: restart it, the conversation resumes.
            Some(true) => self.shutdown(&runtime.id),
            None => {}
        }
        let adapter = self.adapters.get(&runtime.agent).cloned().ok_or_else(|| {
            AppError::Invalid(crate::tr!("cet agent n'est pas encore disponible", "this agent is not available yet"))
        })?;
        let mut cwd = runtime.cwd.clone().map(PathBuf::from).ok_or_else(|| {
            AppError::Invalid(crate::tr!("aucun dossier de travail pour ce thread", "no working folder for this chat"))
        })?;
        // Cross-device workspace: always isolate the CLI process in an empty local scratch folder.
        let remote_mcp = if runtime.workspace.is_some() {
            let scratch = state.paths.data_dir.join("remote-scratch").join(&runtime.id);
            std::fs::create_dir_all(&scratch)?;
            cwd = scratch;
            let exe = self
                .mcp
                .as_ref()
                .map(|(exe, _)| exe.clone())
                .or_else(|| crate::util::neuron_exe().ok())
                .ok_or_else(|| AppError::Other("neuron executable path unavailable".into()))?;
            Some(crate::remote::mcp::RemoteMcpLaunch::new(exe, &state.paths.data_dir, &runtime.id))
        } else {
            None
        };
        let app_settings = state.db.call(|c| crate::app_settings::load(c)).await?;
        // Generic CLIs: the chat's model is the profile id, resolved from Paramètres at each spawn.
        let generic = if runtime.agent == AgentKind::Generic {
            let wanted = runtime.model.clone().unwrap_or_default();
            app_settings.generic_clis.into_iter().find(|p| p.id == wanted)
        } else {
            None
        };
        let claude_default_tools: Vec<String> = if runtime.agent == AgentKind::ClaudeCode {
            state
                .db
                .call(|c| crate::db::settings::claude_default_tools(c))
                .await
                .ok()
                .flatten()
                .map(|known| known.tools)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let initial_plan = {
            let tid = runtime.id.clone();
            state
                .db
                .call(move |c| {
                    if let Some((plan_id, tasks, has_user_after)) = chat::latest_task_plan(c, &tid)? {
                        Ok(Some((Some(plan_id), tasks, has_user_after)))
                    } else {
                        let legacy = threads::get_task_plan(c, &tid)?;
                        if legacy.is_empty() { Ok(None) } else { Ok(Some((None, legacy, true))) }
                    }
                })
                .await
                .unwrap_or(None)
        };

        let mcp_launch = self
            .mcp
            .as_ref()
            .map(|(exe, paths)| {
                crate::memory::mcp::McpLaunch::new(
                    exe.clone(),
                    paths,
                    runtime.agent.as_str(),
                    project_root(runtime),
                    Some(&runtime.id),
                )
            })
            .filter(|_| runtime.agent != AgentKind::Generic);
        let mcp_token = if mcp_launch.is_some() || remote_mcp.is_some() {
            Some(self.control_auth.issue_mcp(&runtime.id, remote_mcp.is_some()))
        } else {
            None
        };

        let spec = SessionSpec {
            thread_id: runtime.id.clone(),
            cwd,
            model: runtime.model.clone(),
            effort: runtime.effort.clone(),
            permission_mode: runtime.permission_mode.clone(),
            resume: runtime.session_ref.clone(),
            // Neuron intro + project context: system prompt when the CLI supports it (re-applied on every
            // restart/resume).
            append_system_prompt: if adapter.supports_system_prompt() {
                match self.intro(&state.db, runtime).await {
                    Some(intro) => Some(crate::context::session_instructions(&intro, runtime.context.as_deref())),
                    None => runtime.context.clone(),
                }
            } else {
                None
            },
            mcp: mcp_launch,
            remote_mcp,
            mcp_token: mcp_token.clone(),
            project_dir: (runtime.workspace.is_none())
                .then(|| project_root(runtime).map(std::path::Path::to_path_buf))
                .flatten(),
            attachments_dir: Some(crate::attachments::root(&state.paths.data_dir)),
            generic,
            claude_default_tools,
        };
        let handle = match adapter.start(&spec) {
            Ok(h) => h,
            Err(err) => {
                if let Some(tok) = mcp_token.as_deref() {
                    self.control_auth.revoke_token(tok);
                }
                return Err(err);
            }
        };
        *generation += 1;
        let gen_id = *generation;
        let commands = handle.commands.clone();
        let (inject, injected) = mpsc::unbounded_channel();
        self.lock().insert(
            runtime.id.clone(),
            ActiveSession {
                commands: handle.commands,
                pid: handle.pid,
                turn_pid: handle.turn_pid,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: gen_id,
                pending: HashMap::new(),
                pending_seq: 0,
                inject,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: false,
                turn_started: None,
                turn_permission_mode: None,
                idle_since: Instant::now(),
                workspace: runtime.workspace.clone(),
                permission_mode: runtime.permission_mode.clone(),
                plan_auto_approve: runtime.permission_mode == "plan" && runtime.plan_auto_approve,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: match initial_plan {
                    Some((plan_id, tasks, new_turn)) => TaskPlanTracker::from_persisted(plan_id, tasks, new_turn),
                    None => TaskPlanTracker::default(),
                },
                mcp_token: mcp_token.clone(),
            },
        );
        tracing::info!(thread = %runtime.id, pid = ?handle.pid, resume = spec.resume.is_some(), "agent session started");

        let registry = Arc::clone(self);
        let (state, rt) = (Arc::clone(state), runtime.clone());
        tauri::async_runtime::spawn(async move {
            registry.pump(state, rt, handle.events, injected, gen_id, mcp_token).await;
        });
        Ok(commands)
    }

    /// Active unanswered permission requests for `thread_id`, in arrival order (appended to thread history so
    /// reconnecting clients / mobile resume never lose a pending approval, plan-approval, or question card).
    pub fn pending_items(&self, thread_id: &str) -> Vec<crate::db::chat::ChatItem> {
        let sessions = self.lock();
        let Some(session) = sessions.get(thread_id) else {
            return Vec::new();
        };
        let mut entries: Vec<(&String, &PendingPermission)> = session.pending.iter().collect();
        entries.sort_by_key(|(_, entry)| entry.seq);
        entries
            .into_iter()
            .map(|(id, entry)| crate::db::chat::ChatItem::Permission {
                id: id.clone(),
                tool_name: entry.tool_name.clone(),
                description: entry.description.clone(),
                input: entry.input.clone(),
                state: crate::db::chat::PermissionState::Pending,
            })
            .collect()
    }

    /// `answers`: replies to Claude's `AskUserQuestion` (question text → chosen label(s) or custom text), added to
    /// the tool input on allow — that is how Claude Code receives them.
    pub fn respond_permission(
        &self,
        thread_id: &str,
        request_id: &str,
        allow: bool,
        mode: Option<String>,
        answers: Option<HashMap<String, String>>,
    ) -> AppResult<()> {
        let mut sessions = self.lock();
        let session = sessions.get_mut(thread_id).ok_or_else(|| {
            AppError::NotFound(crate::tr!("aucune session active pour ce thread", "no active session for this chat"))
        })?;
        let PendingPermission { tool_name, mut input, .. } = session.pending.remove(request_id).ok_or_else(|| {
            AppError::NotFound(crate::tr!("demande de permission expirée", "permission request expired"))
        })?;
        // Answered: the chat no longer waits on the user (the approved tool may run for a long time before the
        // CLI reports anything else). Other cards still pending keep it waiting.
        let resumed = session
            .pending
            .is_empty()
            .then(|| if allow { tool_activity(&tool_name, &input) } else { (ThreadStatus::Thinking, None) });
        if let (true, Some(answers), Some(obj)) = (allow, answers, input.as_object_mut()) {
            obj.insert("answers".into(), json!(answers));
        }
        session
            .commands
            .send(SessionCommand::Permission(PermissionDecision {
                request_id: request_id.to_string(),
                allow,
                input,
                // Plan refused from the plan card (a mode was offered): keep planning.
                message: (!allow && mode.is_some()).then(|| {
                    crate::tr!(
                        "L'utilisateur veut continuer à planifier : reste en mode Plan et attends ses précisions.",
                        "The user wants to keep planning: stay in Plan mode and wait for their details."
                    )
                }),
                mode: mode.filter(|_| allow),
            }))
            .map_err(|_| {
                AppError::Other(crate::tr!("la session de l'agent est arrêtée", "the agent session is stopped"))
            })?;
        if let Some((status, detail)) = resumed {
            let _ = session.inject.send(AdapterEvent::Status { status, detail });
        }
        Ok(())
    }

    /// Switch a running session's permission mode (and/or `plan_auto_approve`) without restarting it.
    pub fn set_mode_live(
        &self,
        events: &dyn EventSink,
        thread_id: &str,
        agent: AgentKind,
        mode: &str,
        plan_auto_approve: bool,
    ) -> bool {
        self.set_settings_live(events, thread_id, agent, false, true, None, None, mode, plan_auto_approve)
    }

    /// Switch a running session's settings without restarting it when supported:
    /// - Claude Code: permission mode & `plan_auto_approve` (local mode switches only; remote restarts on mode switch).
    /// - Antigravity (ACP): model, reasoning effort, permission mode, and `plan_auto_approve` (local & cross-device).
    ///
    /// Returns `false` when the caller should mark the session stale and restart before the next prompt.
    #[allow(clippy::too_many_arguments)]
    pub fn set_settings_live(
        &self,
        events: &dyn EventSink,
        thread_id: &str,
        agent: AgentKind,
        model_or_effort_changed: bool,
        perm_changed: bool,
        model: Option<String>,
        effort: Option<String>,
        mode: &str,
        plan_auto_approve: bool,
    ) -> bool {
        if !matches!(agent, AgentKind::ClaudeCode | AgentKind::Antigravity) {
            return false;
        }
        if agent == AgentKind::ClaudeCode && model_or_effort_changed {
            return false;
        }
        let plan_auto_approve = mode == "plan" && plan_auto_approve;
        let mut auto_resolved: Vec<String> = Vec::new();
        let applied = {
            let mut sessions = self.lock();
            match sessions.get_mut(thread_id) {
                Some(s) if !s.stale => {
                    if agent == AgentKind::Antigravity
                        && model_or_effort_changed
                        && s.commands.send(SessionCommand::SetConfig { model, effort }).is_err()
                    {
                        return false;
                    }
                    if perm_changed {
                        let mode_changed = s.permission_mode != mode;
                        // Claude cross-device chats compute `--allowedTools` from permission_mode at spawn:
                        // restart cleanly when permission_mode itself changes; toggling plan_auto_approve stays live.
                        if mode_changed {
                            if agent == AgentKind::ClaudeCode && s.workspace.is_some() {
                                return false;
                            }
                            if s.commands.send(SessionCommand::SetMode(mode.to_string())).is_err() {
                                return false;
                            }
                            s.permission_mode = mode.to_string();
                            // Leaving Plan mode mid-turn means the turn is no longer a pure Plan turn;
                            // entering Plan mode mid-turn must NOT retroactively mark an execution turn as `"plan"`.
                            if s.busy && mode != "plan" {
                                s.turn_permission_mode = Some(mode.to_string());
                            }
                        }
                        s.plan_auto_approve = plan_auto_approve;

                        // Auto-resolve pending non-interactive requests now covered by the updated mode.
                        let eligible_ids: Vec<String> = s
                            .pending
                            .iter()
                            .filter(|(_, entry)| {
                                should_auto_approve_permission(
                                    &s.permission_mode,
                                    s.plan_auto_approve,
                                    &entry.tool_name,
                                )
                            })
                            .map(|(req_id, _)| req_id.clone())
                            .collect();
                        let mut last_activity: Option<(ThreadStatus, Option<String>)> = None;
                        for req_id in eligible_ids {
                            if let Some(PendingPermission { tool_name, input, .. }) = s.pending.remove(&req_id) {
                                let activity = tool_activity(&tool_name, &input);
                                if s.commands
                                    .send(SessionCommand::Permission(PermissionDecision {
                                        request_id: req_id.clone(),
                                        allow: true,
                                        input,
                                        message: None,
                                        mode: None,
                                    }))
                                    .is_ok()
                                {
                                    last_activity = Some(activity);
                                    auto_resolved.push(req_id);
                                }
                            }
                        }
                        if !auto_resolved.is_empty()
                            && s.pending.is_empty()
                            && let Some((status, detail)) = last_activity
                        {
                            let _ = s.inject.send(AdapterEvent::Status { status, detail });
                        }
                    }
                    true
                }
                _ => false,
            }
        };
        for request_id in auto_resolved {
            emit_event(events, thread_id, AgentEvent::PermissionResolved { request_id, allow: true });
        }
        applied
    }

    /// Stop the current turn: interrupt, then kill the process tree if it doesn't comply in time.
    pub fn stop(self: &Arc<Self>, events: &Arc<dyn EventSink>, db: &Db, thread_id: &str) -> AppResult<()> {
        let stop_gen = {
            let mut sessions = self.lock();
            let Some(session) = sessions.get_mut(thread_id) else {
                // No process yet (still starting): remember the stop and end the turn now.
                drop(sessions);
                self.pending_stops
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(thread_id.to_string());
                let (db, id, events) = (db.clone(), thread_id.to_string(), Arc::clone(events));
                tauri::async_runtime::spawn(async move {
                    let tid = id.clone();
                    let _ = db
                        .call(move |c| {
                            let now = now_ms();
                            chat::close_dangling_tools(c, &tid, now)?;
                            crate::db::subagents::close_running_for_thread(c, &tid, SubagentStatus::Failed, now)?;
                            threads::set_status(c, &tid, ThreadStatus::Cancelled, now)
                        })
                        .await;
                    emit(
                        events.as_ref(),
                        &id,
                        AgentEvent::ThreadStatusChanged { status: ThreadStatus::Cancelled, detail: None },
                    );
                });
                return Ok(());
            };
            session.stop_requested = true;
            // Deny pending permissions so the agent is not left waiting.
            for (request_id, PendingPermission { input, .. }) in session.pending.drain() {
                let _ = session.commands.send(SessionCommand::Permission(PermissionDecision {
                    request_id,
                    allow: false,
                    input,
                    message: Some(crate::tr!("Arrêt demandé par l'utilisateur.", "Stop requested by the user.")),
                    mode: None,
                }));
            }
            let _ = session.commands.send(SessionCommand::Interrupt);
            session.generation
        };

        let registry = Arc::clone(self);
        let (events, db, id) = (Arc::clone(events), db.clone(), thread_id.to_string());
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(STOP_GRACE).await;
            let forced = {
                let mut sessions = registry.lock();
                if sessions.get(&id).is_some_and(|s| s.generation == stop_gen && s.stop_requested) {
                    sessions.remove(&id).map(|mut s| {
                        let pids = s.pids();
                        let dangling = s.subagents.finish_all();
                        let bg_ids: Vec<String> = s.bg_tasks.into_keys().collect();
                        if let Some(tok) = s.mcp_token.as_deref() {
                            registry.control_auth.revoke_token(tok);
                        }
                        (pids, dangling, bg_ids)
                    })
                } else {
                    None
                }
            };
            if let Some((pids, dangling, bg_ids)) = forced {
                tracing::warn!(thread = %id, ?pids, "interrupt ignored, killing process tree");
                if !pids.is_empty() {
                    let _ = tokio::task::spawn_blocking(move || {
                        for pid in pids {
                            kill_process_tree(pid);
                        }
                    })
                    .await;
                }
                let tid = id.clone();
                let _ = db
                    .call(move |c| {
                        let now = now_ms();
                        chat::close_dangling_tools(c, &tid, now)?;
                        chat::close_background_tools(c, &tid, now)?;
                        crate::db::subagents::close_running_for_thread(c, &tid, SubagentStatus::Failed, now)?;
                        threads::set_status(c, &tid, ThreadStatus::Cancelled, now)
                    })
                    .await;
                finish_subagents(events.as_ref(), &id, dangling, SubagentStatus::Failed);
                for tool_call_id in &bg_ids {
                    emit(
                        events.as_ref(),
                        &id,
                        AgentEvent::ToolCallResult {
                            tool_call_id: tool_call_id.clone(),
                            output: String::new(),
                            is_error: false,
                            status: Some(ToolStatus::Cancelled),
                            changes: Vec::new(),
                        },
                    );
                }
                if !bg_ids.is_empty() {
                    emit(events.as_ref(), &id, AgentEvent::BackgroundTasksChanged { running: 0 });
                }
                emit(
                    events.as_ref(),
                    &id,
                    AgentEvent::ThreadStatusChanged { status: ThreadStatus::Cancelled, detail: None },
                );
            }
        });
        Ok(())
    }

    /// The thread's settings changed: its running process (if any) restarts before the next prompt.
    pub fn mark_stale(&self, thread_id: &str) {
        if let Some(s) = self.lock().get_mut(thread_id) {
            s.stale = true;
        }
    }

    /// Terminate a thread's process (thread closed/deleted).
    pub fn shutdown(&self, thread_id: &str) {
        if let Some(mut session) = self.lock().remove(thread_id) {
            if let Some(tok) = session.mcp_token.as_deref() {
                self.control_auth.revoke_token(tok);
            }
            session.shutdown_requested = true;
            let _ = session.commands.send(SessionCommand::Shutdown);
            for pid in session.pids() {
                kill_process_tree(pid);
            }
        }
    }

    /// Process ids under which each running session's sub-agents are looked for: `(thread, pids)`.
    pub fn process_roots(&self) -> Vec<(String, Vec<u32>)> {
        self.lock()
            .iter()
            .filter_map(|(id, s)| {
                let pids = s.pids();
                (!pids.is_empty()).then(|| (id.clone(), pids))
            })
            .collect()
    }

    /// Agent processes found under each session (`proc_watch`): started / ended sub-agents are emitted and persisted.
    pub async fn update_process_subagents(
        &self,
        db: &Db,
        events: &dyn EventSink,
        found: Vec<(String, Vec<ProcAgent>)>,
    ) {
        let now = Instant::now();
        let mut updates = Vec::new();
        {
            let mut sessions = self.lock();
            for (thread, agents) in &found {
                if let Some(session) = sessions.get_mut(thread) {
                    updates.extend(session.subagents.processes(agents, now).into_iter().map(|u| (thread.clone(), u)));
                }
            }
        }
        let ts = now_ms();
        for (thread, update) in updates {
            let event = match update {
                TrackerUpdate::Started { id, agent, merged } => {
                    let source = if merged { SubagentSource::Command } else { SubagentSource::Process };
                    let cmd_short = (!merged).then(|| shorten(&agent.command));
                    let proc_model =
                        (!merged).then(|| subagents::detect_cli(&agent.command).and_then(|d| d.model)).flatten();
                    let mut event = cli_subagent_event(id.clone(), SubagentStatus::Running, source);
                    if let AgentEvent::SubagentUpdate {
                        agent: a,
                        model: ev_model,
                        command,
                        pid,
                        started_at,
                        message_count,
                        ..
                    } = &mut event
                    {
                        *a = Some(agent.key.to_string());
                        *pid = Some(agent.pid);
                        // A merged sub-agent keeps the command the agent wrote (more readable).
                        if !merged {
                            *ev_model = proc_model.clone();
                            *command = cmd_short.clone();
                            *started_at = Some(ts);
                            *message_count = Some(1);
                        }
                    }
                    if !merged {
                        let upsert = crate::db::subagents::SubagentUpsert {
                            thread_id: thread.clone(),
                            node_id: id,
                            parent_node_id: None,
                            source,
                            agent: Some(agent.key.to_string()),
                            model: proc_model,
                            role: Some(agent.key.to_string()),
                            subagent_type: None,
                            status: SubagentStatus::Running,
                            prompt: None,
                            output: None,
                            command: cmd_short,
                            tool_uses: None,
                            tokens: None,
                            last_tool: None,
                            message_count: Some(1),
                            started_at: ts,
                            ended_at: None,
                            updated_at: ts,
                        };
                        if let Err(err) = db.call(move |c| crate::db::subagents::upsert(c, &upsert)).await {
                            tracing::warn!(thread = %thread, %err, "process subagent persist failed");
                        }
                    }
                    event
                }
                TrackerUpdate::Ended { id, source } => {
                    let mut event = cli_subagent_event(id.clone(), SubagentStatus::Completed, source);
                    if let AgentEvent::SubagentUpdate { ended_at, .. } = &mut event {
                        *ended_at = Some(ts);
                    }
                    let (tid, nid) = (thread.clone(), id);
                    if let Err(err) = db
                        .call(move |c| {
                            crate::db::subagents::finish_running_ids(c, &tid, &[nid], SubagentStatus::Completed, ts)
                        })
                        .await
                    {
                        tracing::warn!(thread = %thread, %err, "process subagent end persist failed");
                    }
                    event
                }
            };
            emit(events, &thread, event);
        }
    }

    /// Stop sessions idle for at least `max_idle` (their chats resume on the next message). Returns their ids.
    pub fn reap_idle(&self, max_idle: Duration) -> Vec<String> {
        let ids: Vec<String> = self
            .lock()
            .iter()
            .filter(|(_, s)| {
                !s.busy
                    && s.pending.is_empty()
                    && s.bg_tasks.is_empty()
                    && s.side_questions.is_empty()
                    && s.idle_since.elapsed() >= max_idle
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            tracing::info!(thread = %id, "idle agent session stopped");
            self.shutdown(id);
        }
        ids
    }

    /// App exit: kill every agent process.
    pub fn shutdown_all(&self) {
        let sessions: Vec<ActiveSession> = self.lock().drain().map(|(_, s)| s).collect();
        for session in sessions {
            if let Some(tok) = session.mcp_token.as_deref() {
                self.control_auth.revoke_token(tok);
            }
            let _ = session.commands.send(SessionCommand::Shutdown);
            for pid in session.pids() {
                kill_process_tree(pid);
            }
        }
    }

    fn take_flags(&self, thread_id: &str, generation: u64) -> (bool, bool) {
        let mut sessions = self.lock();
        match sessions.get_mut(thread_id) {
            Some(s) if s.generation == generation => {
                let flags = (s.stop_requested, s.shutdown_requested);
                s.stop_requested = false;
                flags
            }
            _ => (false, true),
        }
    }

    async fn pump(
        self: Arc<Self>,
        state: Shared,
        rt: ThreadRuntime,
        mut events: mpsc::UnboundedReceiver<AdapterEvent>,
        mut injected: mpsc::UnboundedReceiver<AdapterEvent>,
        generation: u64,
        mcp_token: Option<String>,
    ) {
        let db = &state.db;
        let sink = state.events.as_ref();
        let id = rt.id.clone();
        let resumed_from = rt.session_ref.clone();
        let mut session_initialized = false;
        let mut model = rt.model.clone();
        let mut cumulative = {
            let tid = id.clone();
            db.call(move |c| chat::thread_usage(c, &tid)).await.unwrap_or_default()
        };
        let mut last_status: Option<(ThreadStatus, Option<String>)> = None;
        // The current turn only ran a local slash command (no model call): no end-of-turn marker.
        let mut command_turn = false;
        // Last assistant text of the current turn: its hidden summary line feeds the notification.
        let mut last_text = String::new();
        // Before/after snapshots of the files edited by tool calls → diffs shown in the chat.
        let mut files = crate::agents::file_changes::FileTracker::new(rt.cwd.as_deref().map(PathBuf::from));
        // Path hints of in-flight remote write/edit tool calls so returned remote FileChanges attach accurately.
        let mut remote_edit_tools: HashMap<String, Option<String>> = HashMap::new();
        // Background tool calls launched by THIS process (kept locally too so Exited cleans them up even after shutdown).
        let mut bg_tool_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        // Latest context window usage for this thread (deduplicated before persisting/emitting).
        let mut ctx_window: Option<i64> = rt.context_window.or_else(|| {
            (rt.agent == AgentKind::Antigravity)
                .then(|| model.as_deref().and_then(crate::pricing::context_window_of))
                .flatten()
        });
        let mut ctx_used: Option<i64> =
            rt.context_tokens.filter(|&u| ctx_window.is_none_or(|w| crate::pricing::is_plausible_context_tokens(u, w)));
        let mut ctx_compacted_at: Option<i64> = rt.context_compacted_at;
        let mut ctx_compact_percent: Option<u8> = match model.as_deref() {
            Some(m) => {
                let m = m.to_string();
                db.call(move |c| crate::db::settings::auto_compact_percent_for(c, &m)).await.ok().flatten()
            }
            None => None,
        };
        let mut pending_auto_compact_pre: Option<i64> = None;
        let mut last_emitted_ctx: Option<ContextSnapshot> =
            ctx_used.map(|u| (u, ctx_window, ctx_compact_percent, ctx_compacted_at));

        macro_rules! persist {
            ($body:expr) => {{
                if let Err(err) = db.call($body).await {
                    tracing::warn!(thread = %id, %err, "persist failed");
                }
            }};
        }

        let set_status =
            |status: ThreadStatus, detail: Option<String>, last: &mut Option<(ThreadStatus, Option<String>)>| {
                let changed = last.as_ref() != Some(&(status, detail.clone()));
                let status_changed = last.as_ref().map(|(s, _)| *s) != Some(status);
                *last = Some((status, detail.clone()));
                (changed, status_changed, detail)
            };

        let mut pending_delta: Option<PendingDelta> = None;

        loop {
            // The CLI's channel ends the pump; Neuron's own closes with the session (branch then disabled).
            let event = tokio::select! {
                event = events.recv() => match event {
                    Some(event) => event,
                    None => {
                        flush_pending_delta(&mut pending_delta, sink, &id);
                        break;
                    }
                },
                Some(event) = injected.recv() => event,
                _ = async {
                    if let Some(d) = pending_delta.as_ref() {
                        tokio::time::sleep_until(d.flush_at).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    flush_pending_delta(&mut pending_delta, sink, &id);
                    continue;
                }
            };
            // Always flush buffered deltas before any non-delta event so ordering stays exact.
            if !matches!(event, AdapterEvent::TextDelta { .. }) {
                flush_pending_delta(&mut pending_delta, sink, &id);
            }
            // A turn the agent starts by itself (e.g. Claude woken by a finished background task) never went through
            // `send_prompt`: mark the session busy on its first sign of work, or `reap_idle` would kill it mid-turn.
            if marks_agent_working(&event) {
                if let Some(s) = self.lock().get_mut(&id).filter(|s| s.generation == generation && !s.busy) {
                    s.busy = true;
                    s.turn_started.get_or_insert_with(Instant::now);
                    s.turn_permission_mode.get_or_insert_with(|| s.permission_mode.clone());
                }
            }
            match event {
                AdapterEvent::SessionInit { session_ref, model: m } => {
                    session_initialized = true;
                    if model.is_none() {
                        model = m.clone();
                        if ctx_compact_percent.is_none() {
                            if let Some(name) = model.clone() {
                                ctx_compact_percent = db
                                    .call(move |c| crate::db::settings::auto_compact_percent_for(c, &name))
                                    .await
                                    .ok()
                                    .flatten();
                            }
                        }
                    }
                    let tid = id.clone();
                    persist!(move |c| threads::set_session(c, &tid, &session_ref, m.as_deref()));
                }
                AdapterEvent::ClaudeDefaultTools { tools, version } => {
                    // Only a session launched without `--tools` reports the real defaults: learn them when none are
                    // known; a session launched with them only checks the CLI version (another one → forget, the next
                    // session starts without `--tools` and learns the new list). Remote workspace chats run with
                    // `--disallowedTools`: never learn from them.
                    if rt.workspace.is_none() && !tools.is_empty() {
                        persist!(move |c| crate::db::settings::learn_claude_default_tools(c, tools, version));
                    }
                }
                AdapterEvent::TaskPlan(op) => {
                    let now = now_ms();
                    let updated = {
                        let mut sessions = self.lock();
                        sessions
                            .get_mut(&id)
                            .filter(|s| s.generation == generation)
                            .and_then(|s| s.task_plan.apply(op, now))
                    };
                    if let Some(change) = updated {
                        let (tid, plan_id, snapshot) = (id.clone(), change.plan_id.clone(), change.tasks.clone());
                        persist!(move |c| {
                            let meta = serde_json::json!({ "tasks": &snapshot });
                            chat::insert_message(c, &plan_id, &tid, "task_plan", "", Some(&meta), now)?;
                            threads::set_task_plan(c, &tid, &snapshot)
                        });
                        emit(sink, &id, AgentEvent::TaskPlanUpdated { plan_id: change.plan_id, tasks: change.tasks });
                    }
                }
                AdapterEvent::Status { status, detail } => {
                    let (changed, status_changed, detail) = set_status(status, detail, &mut last_status);
                    if status_changed {
                        let tid = id.clone();
                        persist!(move |c| threads::set_status(c, &tid, status, now_ms()));
                    }
                    if changed {
                        emit(sink, &id, AgentEvent::ThreadStatusChanged { status, detail });
                    }
                }
                AdapterEvent::ModeChanged(mode) => {
                    let (superseded, plan_auto_approve) = {
                        let mut sessions = self.lock();
                        match sessions.get_mut(&id) {
                            Some(s) if s.generation == generation => {
                                let next_auto =
                                    mode == "plan" && (s.plan_auto_approve || s.permission_mode == "bypassPermissions");
                                s.permission_mode = mode.clone();
                                s.plan_auto_approve = next_auto;
                                if s.busy && mode != "plan" {
                                    s.turn_permission_mode = Some(mode.clone());
                                }
                                (false, next_auto)
                            }
                            Some(_) => (true, false),
                            None => (false, false),
                        }
                    };
                    if superseded {
                        continue;
                    }
                    let (tid, m) = (id.clone(), mode.clone());
                    persist!(move |c| threads::set_permission_mode(c, &tid, &m, plan_auto_approve));
                    emit(sink, &id, AgentEvent::PermissionModeChanged { mode, plan_auto_approve });
                }
                AdapterEvent::ModelChanged(m) => {
                    model = Some(m.clone());
                    ctx_compact_percent =
                        db.call(move |c| crate::db::settings::auto_compact_percent_for(c, &m)).await.ok().flatten();
                }
                AdapterEvent::TextDelta { item_id, channel, text } => {
                    push_pending_delta(&mut pending_delta, sink, &id, item_id, channel, text);
                }
                AdapterEvent::BlockCompleted { item_id, channel, text } => {
                    let role = match channel {
                        crate::agents::events::DeltaChannel::Text => "assistant",
                        crate::agents::events::DeltaChannel::Thinking => "thinking",
                    };
                    if role == "assistant" && !text.trim().is_empty() {
                        last_text.clone_from(&text);
                    }
                    let (tid, mid) = (id.clone(), item_id.clone());
                    persist!(move |c| chat::insert_message(c, &mid, &tid, role, &text, None, now_ms()));
                    emit(sink, &id, AgentEvent::MessageCompleted { message_id: item_id });
                }
                AdapterEvent::CommandOutput { item_id, name, text } => {
                    command_turn = true;
                    {
                        let (tid, mid, n, out) = (id.clone(), item_id.clone(), name.clone(), text.clone());
                        persist!(move |c| {
                            chat::insert_message(c, &mid, &tid, "command", &out, Some(&json!({ "name": n })), now_ms())
                        });
                    }
                    emit(sink, &id, AgentEvent::CommandOutput { message_id: item_id, name, text });
                }
                AdapterEvent::ToolCallStart { id: tool_id, name, input, parent_id } => {
                    // First thing: the CLI writes the file right after announcing the call.
                    files.start(&tool_id, &name, &input).await;
                    let base = name.rsplit("__").next().unwrap_or(&name);
                    let base = base.rsplit('.').next().unwrap_or(base);
                    if matches!(base, "remote_write" | "remote_edit") {
                        let path = input.get("path").and_then(Value::as_str).map(str::to_string);
                        remote_edit_tools.insert(tool_id.clone(), path);
                    }
                    // A shell command that starts another agent CLI: a sub-agent of this chat.
                    let launched = subagents::is_shell_tool(&name)
                        .then(|| subagents::shell_command(&input))
                        .flatten()
                        .and_then(|cmd| subagents::detect_cli(cmd).map(|found| (found, shorten(cmd))));
                    let is_task_launcher = matches!(name.as_str(), "Agent" | "Task");
                    let background = input.get("run_in_background").and_then(Value::as_bool).unwrap_or(false);
                    let (status, detail) = tool_activity(&name, &input);
                    let input_for_sub = if is_task_launcher { Some(input.clone()) } else { None };
                    {
                        let (tid, tool, n, inp) = (id.clone(), tool_id.clone(), name.clone(), input.clone());
                        persist!(move |c| chat::insert_tool_call(c, &tool, &tid, &n, &inp, now_ms()));
                    }
                    emit(
                        sink,
                        &id,
                        AgentEvent::ToolCallStart {
                            tool_call_id: tool_id.clone(),
                            name,
                            input,
                            activity: detail.clone(),
                            parent_tool_call_id: parent_id.clone(),
                        },
                    );
                    if is_task_launcher {
                        if let Some(s) = self.lock().get_mut(&id).filter(|s| s.generation == generation) {
                            s.subagents.task_started(&tool_id, background);
                        }
                        let ts = now_ms();
                        let str_in = |k: &str| {
                            input_for_sub
                                .as_ref()
                                .and_then(|v| v.get(k))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                        };
                        let desc = str_in("description").or_else(|| str_in("name"));
                        let sub_type = str_in("subagent_type");
                        let sub_model = str_in("model");
                        let prompt = str_in("prompt");
                        let role = desc.clone().or_else(|| sub_type.clone());
                        let agent_key = (rt.agent == AgentKind::ClaudeCode).then(|| "claude".to_string());
                        let upsert = crate::db::subagents::SubagentUpsert {
                            thread_id: id.clone(),
                            node_id: tool_id.clone(),
                            parent_node_id: parent_id.clone(),
                            source: SubagentSource::Task,
                            agent: agent_key.clone(),
                            model: sub_model.clone(),
                            role,
                            subagent_type: sub_type.clone(),
                            status: SubagentStatus::Running,
                            prompt: prompt.clone(),
                            output: None,
                            command: None,
                            tool_uses: None,
                            tokens: None,
                            last_tool: None,
                            message_count: Some(1),
                            started_at: ts,
                            ended_at: None,
                            updated_at: ts,
                        };
                        persist!(move |c| crate::db::subagents::upsert(c, &upsert));
                        emit(
                            sink,
                            &id,
                            AgentEvent::SubagentUpdate {
                                tool_call_id: tool_id,
                                description: desc,
                                subagent_type: sub_type,
                                status: SubagentStatus::Running,
                                tool_uses: None,
                                tokens: None,
                                last_tool: None,
                                source: SubagentSource::Task,
                                agent: agent_key,
                                model: sub_model,
                                command: None,
                                pid: None,
                                output: None,
                                parent_tool_call_id: None,
                                parent_node_id: parent_id,
                                prompt,
                                message_count: Some(1),
                                started_at: Some(ts),
                                ended_at: None,
                            },
                        );
                    } else if let Some((found, command_line)) = launched {
                        if let Some(s) = self.lock().get_mut(&id).filter(|s| s.generation == generation) {
                            s.subagents.command_started(&tool_id, found.key, background);
                        }
                        let ts = now_ms();
                        let role = found.prompt.clone().unwrap_or_else(|| found.program.clone());
                        let upsert = crate::db::subagents::SubagentUpsert {
                            thread_id: id.clone(),
                            node_id: tool_id.clone(),
                            parent_node_id: parent_id.clone(),
                            source: SubagentSource::Command,
                            agent: Some(found.key.to_string()),
                            model: found.model.clone(),
                            role: Some(role),
                            subagent_type: None,
                            status: SubagentStatus::Running,
                            prompt: found.prompt.clone(),
                            output: None,
                            command: Some(command_line.clone()),
                            tool_uses: None,
                            tokens: None,
                            last_tool: None,
                            message_count: Some(1),
                            started_at: ts,
                            ended_at: None,
                            updated_at: ts,
                        };
                        persist!(move |c| crate::db::subagents::upsert(c, &upsert));
                        let mut event = cli_subagent_event(tool_id, SubagentStatus::Running, SubagentSource::Command);
                        if let AgentEvent::SubagentUpdate {
                            description,
                            agent,
                            model: ev_model,
                            command,
                            parent_node_id,
                            prompt,
                            message_count,
                            started_at,
                            ..
                        } = &mut event
                        {
                            *description = found.prompt.clone();
                            *agent = Some(found.key.to_string());
                            *ev_model = found.model;
                            *command = Some(command_line);
                            *parent_node_id = parent_id;
                            *prompt = found.prompt;
                            *message_count = Some(1);
                            *started_at = Some(ts);
                        }
                        emit(sink, &id, event);
                    }
                    let (changed, status_changed, detail) = set_status(status, detail, &mut last_status);
                    if status_changed {
                        let tid = id.clone();
                        persist!(move |c| threads::set_status(c, &tid, status, now_ms()));
                    }
                    if changed {
                        emit(sink, &id, AgentEvent::ThreadStatusChanged { status, detail });
                    }
                }
                AdapterEvent::ToolCallResult { id: tool_id, output, is_error } => {
                    // The command of a sub-agent returned: over, unless it runs in the background.
                    let (returned, fg_task_ended) = {
                        let mut sessions = self.lock();
                        if let Some(s) = sessions.get_mut(&id).filter(|s| s.generation == generation) {
                            if s.subagents.is_tracked_command(&tool_id) {
                                (Some(s.subagents.command_returned(&tool_id, Instant::now())), false)
                            } else {
                                (None, s.subagents.task_returned(&tool_id))
                            }
                        } else {
                            (None, false)
                        }
                    };
                    if let Some(over) = returned {
                        let sub_status = match (over, is_error) {
                            (false, _) => SubagentStatus::Running,
                            (true, true) => SubagentStatus::Failed,
                            (true, false) => SubagentStatus::Completed,
                        };
                        let ts = now_ms();
                        let tail = Some(subagents::output_tail(&output, 12)).filter(|t| !t.is_empty());
                        {
                            let (tid, nid, out_opt) = (id.clone(), tool_id.clone(), tail.clone());
                            persist!(move |c| {
                                if over {
                                    crate::db::subagents::finish_node(c, &tid, &nid, sub_status, out_opt.as_deref(), ts)
                                } else {
                                    crate::db::subagents::upsert(
                                        c,
                                        &crate::db::subagents::SubagentUpsert {
                                            thread_id: tid,
                                            node_id: nid,
                                            parent_node_id: None,
                                            source: SubagentSource::Command,
                                            agent: None,
                                            model: None,
                                            role: None,
                                            subagent_type: None,
                                            status: SubagentStatus::Running,
                                            prompt: None,
                                            output: out_opt,
                                            command: None,
                                            tool_uses: None,
                                            tokens: None,
                                            last_tool: None,
                                            message_count: None,
                                            started_at: ts,
                                            ended_at: None,
                                            updated_at: ts,
                                        },
                                    )
                                }
                            });
                        }
                        let mut event = cli_subagent_event(tool_id.clone(), sub_status, SubagentSource::Command);
                        if let AgentEvent::SubagentUpdate { output: out, ended_at, .. } = &mut event {
                            *out = tail;
                            *ended_at = over.then_some(ts);
                        }
                        emit(sink, &id, event);
                    } else if fg_task_ended {
                        let sub_status = if is_error { SubagentStatus::Failed } else { SubagentStatus::Completed };
                        let ts = now_ms();
                        let out_opt = (!output.trim().is_empty()).then(|| output.clone());
                        {
                            let (tid, nid, out_copy) = (id.clone(), tool_id.clone(), out_opt.clone());
                            persist!(move |c| {
                                crate::db::subagents::finish_node(c, &tid, &nid, sub_status, out_copy.as_deref(), ts)
                            });
                        }
                        let mut event = cli_subagent_event(tool_id.clone(), sub_status, SubagentSource::Task);
                        if let AgentEvent::SubagentUpdate { output: out, ended_at, .. } = &mut event {
                            *out = out_opt;
                            *ended_at = Some(ts);
                        }
                        emit(sink, &id, event);
                    }
                    let status = if is_error { ToolStatus::Error } else { ToolStatus::Ok };
                    let mut changes = files.finish(&tool_id).await;
                    if let Some(path_hint) = remote_edit_tools.remove(&tool_id) {
                        if !is_error {
                            changes.extend(self.take_remote_changes(&id, path_hint.as_deref()));
                        }
                    }
                    {
                        let (tool, out, ch) = (tool_id.clone(), output.clone(), changes.clone());
                        persist!(move |c| chat::finish_tool_call(c, &tool, &out, status, &ch, now_ms()));
                    }
                    emit(
                        sink,
                        &id,
                        AgentEvent::ToolCallResult { tool_call_id: tool_id, output, is_error, status: None, changes },
                    );
                }
                AdapterEvent::BackgroundTaskStarted { tool_call_id, task_id, output } => {
                    let (returned, count_changed, running) = {
                        let mut sessions = self.lock();
                        if let Some(s) = sessions.get_mut(&id).filter(|s| s.generation == generation) {
                            let returned = if s.subagents.is_tracked_command(&tool_call_id) {
                                Some(s.subagents.command_returned(&tool_call_id, Instant::now()))
                            } else {
                                None
                            };
                            let prev_len = s.bg_tasks.len();
                            s.bg_tasks.insert(tool_call_id.clone(), BackgroundTask { task_id });
                            let now_len = s.bg_tasks.len();
                            (returned, now_len != prev_len, now_len as u32)
                        } else {
                            (None, false, 0)
                        }
                    };
                    bg_tool_ids.insert(tool_call_id.clone());
                    if let Some(over) = returned {
                        let status = if over { SubagentStatus::Completed } else { SubagentStatus::Running };
                        let mut event = cli_subagent_event(tool_call_id.clone(), status, SubagentSource::Command);
                        if let AgentEvent::SubagentUpdate { output: tail, .. } = &mut event {
                            *tail = Some(subagents::output_tail(&output, 12)).filter(|t| !t.is_empty());
                        }
                        emit(sink, &id, event);
                    }
                    {
                        let (tool, out) = (tool_call_id.clone(), output.clone());
                        persist!(move |c| chat::set_tool_background(c, &tool, &out));
                    }
                    emit(
                        sink,
                        &id,
                        AgentEvent::ToolCallResult {
                            tool_call_id,
                            output,
                            is_error: false,
                            status: Some(ToolStatus::Background),
                            changes: Vec::new(),
                        },
                    );
                    if count_changed {
                        emit(sink, &id, AgentEvent::BackgroundTasksChanged { running });
                    }
                }
                AdapterEvent::BackgroundTaskFinished {
                    tool_call_id,
                    task_id,
                    status,
                    summary,
                    from_notification,
                    ..
                } => {
                    let (resolved_id, count_changed, running) = {
                        let mut sessions = self.lock();
                        if let Some(s) = sessions.get_mut(&id).filter(|s| s.generation == generation) {
                            let prev_len = s.bg_tasks.len();
                            let found_key =
                                tool_call_id.as_ref().filter(|k| s.bg_tasks.contains_key(*k)).cloned().or_else(|| {
                                    task_id.as_deref().and_then(|tid| {
                                        s.bg_tasks
                                            .iter()
                                            .find(|(_, t)| t.task_id.as_deref() == Some(tid))
                                            .map(|(k, _)| k.clone())
                                    })
                                });
                            if let Some(key) = &found_key {
                                s.bg_tasks.remove(key);
                            }
                            let now_len = s.bg_tasks.len();
                            let changed = now_len != prev_len;
                            if changed && now_len == 0 && !s.busy {
                                s.idle_since = Instant::now();
                            }
                            (found_key.or(tool_call_id), changed, now_len as u32)
                        } else {
                            (tool_call_id, false, 0)
                        }
                    };
                    if let Some(tid) = &resolved_id {
                        bg_tool_ids.remove(tid);
                    }
                    let tool_status = status.to_tool_status();
                    let is_error = tool_status == ToolStatus::Error;
                    if let Some(tool_id) = resolved_id.clone().filter(|_| count_changed || from_notification) {
                        let sub_status = match status {
                            crate::agents::BackgroundTaskStatus::Completed => SubagentStatus::Completed,
                            crate::agents::BackgroundTaskStatus::Failed
                            | crate::agents::BackgroundTaskStatus::Killed => SubagentStatus::Failed,
                        };
                        let combined = {
                            let (tid, tool, sum) = (id.clone(), tool_id.clone(), summary.clone());
                            match db
                                .call(move |c| {
                                    let now = now_ms();
                                    let combined =
                                        chat::finish_background_tool_call(c, &tool, sum.as_deref(), tool_status, now)?;
                                    crate::db::subagents::finish_node(c, &tid, &tool, sub_status, sum.as_deref(), now)?;
                                    Ok(combined)
                                })
                                .await
                            {
                                Ok(out) => out,
                                Err(err) => {
                                    tracing::warn!(thread = %id, %err, "finish background tool persist failed");
                                    summary.clone().unwrap_or_default()
                                }
                            }
                        };
                        emit(
                            sink,
                            &id,
                            AgentEvent::ToolCallResult {
                                tool_call_id: tool_id,
                                output: combined,
                                is_error,
                                status: Some(tool_status),
                                changes: Vec::new(),
                            },
                        );
                    }
                    if count_changed {
                        emit(sink, &id, AgentEvent::BackgroundTasksChanged { running });
                    }
                    if from_notification {
                        let msg_id = uuid::Uuid::new_v4().to_string();
                        let summary_text = summary.unwrap_or_default();
                        let meta = json!({
                            "status": tool_status.as_str(),
                            "taskId": task_id,
                            "toolCallId": resolved_id,
                        });
                        {
                            let (tid, mid, text) = (id.clone(), msg_id.clone(), summary_text.clone());
                            persist!(move |c| {
                                chat::insert_message(c, &mid, &tid, "task_notification", &text, Some(&meta), now_ms())
                            });
                        }
                        emit(
                            sink,
                            &id,
                            AgentEvent::TaskNotification {
                                message_id: msg_id,
                                status: tool_status,
                                summary: summary_text,
                            },
                        );
                    }
                }
                AdapterEvent::PermissionRequest { request_id, tool_name, description, input, .. } => {
                    let (superseded, auto_approved) = {
                        let mut sessions = self.lock();
                        match sessions.get_mut(&id) {
                            Some(s) if s.generation == generation => {
                                let auto =
                                    should_auto_approve_permission(&s.permission_mode, s.plan_auto_approve, &tool_name)
                                        && s.commands
                                            .send(SessionCommand::Permission(PermissionDecision {
                                                request_id: request_id.clone(),
                                                allow: true,
                                                input: input.clone(),
                                                message: None,
                                                mode: None,
                                            }))
                                            .is_ok();
                                if !auto {
                                    s.pending_seq = s.pending_seq.saturating_add(1);
                                    let seq = s.pending_seq;
                                    s.pending.insert(
                                        request_id.clone(),
                                        PendingPermission {
                                            tool_name: tool_name.clone(),
                                            description: description.clone(),
                                            input: input.clone(),
                                            seq,
                                        },
                                    );
                                }
                                (false, auto)
                            }
                            Some(_) => (true, false),
                            None => (false, false),
                        }
                    };
                    if superseded {
                        continue;
                    }
                    if auto_approved {
                        tracing::debug!(thread = %id, tool = %tool_name, "auto-approved permission in plan/bypass mode");
                        continue;
                    }
                    let detail = Some(tool_name.clone());
                    let (_, status_changed, detail) =
                        set_status(ThreadStatus::AwaitingApproval, detail, &mut last_status);
                    if status_changed {
                        let tid = id.clone();
                        persist!(move |c| threads::set_status(c, &tid, ThreadStatus::AwaitingApproval, now_ms()));
                    }
                    emit(sink, &id, AgentEvent::PermissionRequest { request_id, tool_name, description, input });
                    emit(sink, &id, AgentEvent::ThreadStatusChanged { status: ThreadStatus::AwaitingApproval, detail });
                }
                AdapterEvent::TurnComplete { mut usage, duration_ms, error } => {
                    let (stopped, shutdown) = self.take_flags(&id, generation);
                    // Neuron ended this process itself (idle reaper, settings changed, chat deleted): agy then
                    // answers stdin's EOF with a failed `result` (« stream input cancelled: context canceled »).
                    // Not a turn of the user's — and with a restart, the new process may already be working.
                    if shutdown {
                        tracing::debug!(thread = %id, ?error, "turn end of a terminated session ignored");
                        continue;
                    }
                    // The CLI logged this turn: bring it into the dashboard now (logs are its source of truth).
                    if matches!(rt.agent, AgentKind::ClaudeCode | AgentKind::Codex) {
                        crate::usage_import::trigger(&state);
                    }
                    // Antigravity doesn't stream its quotas: ask for them after each turn (no token used).
                    if rt.agent == AgentKind::Antigravity {
                        tauri::async_runtime::spawn(crate::agents::antigravity::quota::refresh(
                            db.clone(),
                            Arc::clone(&state.events),
                        ));
                    }
                    // CLIs that only report tokens (Codex, Antigravity): price them at the public API rate.
                    if usage.cost_usd == 0.0 && rt.agent != AgentKind::ClaudeCode {
                        if let Some(cost) = model.as_deref().and_then(|m| crate::pricing::estimate(m, &usage)) {
                            usage.cost_usd = cost;
                        }
                    }
                    let mut wall_ms = None;
                    let mut dangling_subs = Vec::new();
                    let mut turn_mode = None;
                    if let Some(s) = self.lock().get_mut(&id).filter(|s| s.generation == generation) {
                        s.busy = false;
                        s.idle_since = Instant::now();
                        wall_ms =
                            s.turn_started.take().map(|t| i64::try_from(t.elapsed().as_millis()).unwrap_or(i64::MAX));
                        turn_mode = Some(s.turn_permission_mode.take().unwrap_or_else(|| s.permission_mode.clone()));
                        dangling_subs = s.subagents.finish_all();
                    }
                    let turn_mode = turn_mode.unwrap_or_else(|| rt.permission_mode.clone());
                    let mut error = error;
                    let stale_resume = !stopped
                        && resumed_from.is_some()
                        && !session_initialized
                        && error.as_deref().is_some_and(is_missing_session_error);
                    if stale_resume {
                        tracing::warn!(thread = %id, session = ?resumed_from, "resumed session not found; clearing session_ref");
                        if let Some(s) = self.lock().get_mut(&id).filter(|s| s.generation == generation) {
                            s.stale = true;
                        }
                        let tid = id.clone();
                        persist!(move |c| threads::clear_session(c, &tid));
                        error = Some(stale_session_reset_message());
                    }
                    // Total time of the request as the user lived it (send → answer, approvals included);
                    // the CLI's own figure when Neuron didn't see the start (resumed process).
                    let duration_ms = wall_ms.or(duration_ms);
                    cumulative.add(&usage);
                    let silent = std::mem::take(&mut command_turn) && usage.total() == 0 && usage.cost_usd == 0.0;
                    {
                        let (tid, project, m, agent, turn_mode_db) =
                            (id.clone(), rt.project_id.clone(), model.clone(), rt.agent, turn_mode.clone());
                        let err = error.clone().filter(|_| !stopped);
                        persist!(move |c| {
                            let now = now_ms();
                            if let Some(message) = &err {
                                let meta = access::error_meta(access::classify_error(message));
                                chat::insert_message(
                                    c,
                                    &uuid::Uuid::new_v4().to_string(),
                                    &tid,
                                    "error",
                                    message,
                                    meta.as_ref(),
                                    now,
                                )?;
                            }
                            if silent {
                                return chat::close_dangling_tools(c, &tid, now);
                            }
                            record_usage(c, &tid, project.as_deref(), agent, m.as_deref(), &usage, now)?;
                            chat::insert_message(
                                c,
                                &uuid::Uuid::new_v4().to_string(),
                                &tid,
                                "turn",
                                "",
                                Some(&json!({
                                    "usage": usage,
                                    "durationMs": duration_ms,
                                    "permissionMode": turn_mode_db,
                                })),
                                now,
                            )?;
                            chat::close_dangling_tools(c, &tid, now)
                        });
                    }
                    emit(
                        sink,
                        &id,
                        AgentEvent::TokenUsageUpdate {
                            delta: usage,
                            cumulative,
                            duration_ms,
                            permission_mode: Some(turn_mode),
                        },
                    );
                    let text = std::mem::take(&mut last_text);
                    if !silent && !stopped {
                        use crate::agents::summary::{TurnOutcome, turn_marker};
                        let (outcome, summary) = match &error {
                            Some(message) => (TurnOutcome::Failure, turn_marker(message).summary),
                            None => {
                                let marker = turn_marker(&text);
                                if let Some(title) = marker.title {
                                    let (tid, t) = (id.clone(), title.clone());
                                    match db.call(move |c| threads::set_agent_title(c, &tid, &t)).await {
                                        Ok(true) => emit(sink, &id, AgentEvent::ThreadTitleChanged { title }),
                                        Ok(false) => {}
                                        Err(err) => {
                                            tracing::warn!(thread = %id, %err, "agent title persist failed");
                                        }
                                    }
                                }
                                (marker.outcome, marker.summary)
                            }
                        };
                        emit(sink, &id, AgentEvent::TurnSummary { outcome, summary });
                    }
                    let sub_status =
                        if stopped || error.is_some() { SubagentStatus::Failed } else { SubagentStatus::Completed };
                    if !dangling_subs.is_empty() {
                        let (tid, ids): (String, Vec<String>) =
                            (id.clone(), dangling_subs.iter().map(|(s, _)| s.clone()).collect());
                        persist!(move |c| crate::db::subagents::finish_running_ids(
                            c,
                            &tid,
                            &ids,
                            sub_status,
                            now_ms()
                        ));
                    }
                    finish_subagents(sink, &id, dangling_subs, sub_status);
                    let status = if stopped {
                        ThreadStatus::Cancelled
                    } else if let Some(message) = error {
                        let issue = access::classify_error(&message);
                        emit(sink, &id, AgentEvent::ThreadError { message, fatal: false, issue });
                        ThreadStatus::Error
                    } else {
                        ThreadStatus::Done
                    };
                    last_status = Some((status, None));
                    let tid = id.clone();
                    persist!(move |c| threads::set_status(c, &tid, status, now_ms()));
                    emit(sink, &id, AgentEvent::ThreadStatusChanged { status, detail: None });
                }
                AdapterEvent::RateLimits(windows) => {
                    let agent = rt.agent;
                    if agent == AgentKind::ClaudeCode {
                        crate::agents::claude::quota::mark_fresh();
                    }
                    persist!(move |c| crate::db::providers::store_live_windows(c, agent, &windows, now_ms()));
                    // The bars move during the turn, not only at its end.
                    events::emit(sink, crate::agents::antigravity::quota::QUOTAS_CHANGED_EVENT, &());
                }
                AdapterEvent::ContextUsage { used_tokens, window_tokens } => {
                    if let Some(w) = window_tokens.filter(|&w| w > 0) {
                        ctx_window = Some(w);
                    } else if ctx_window.is_none() && rt.agent == AgentKind::Antigravity {
                        ctx_window = model.as_deref().and_then(crate::pricing::context_window_of);
                    }
                    if let Some(w) = ctx_window.filter(|&w| w > 0)
                        && !crate::pricing::is_plausible_context_tokens(used_tokens, w)
                    {
                        tracing::debug!(
                            thread = %id,
                            used_tokens,
                            window = w,
                            "ignoring implausible context_tokens reading"
                        );
                        continue;
                    }
                    ctx_used = Some(used_tokens);
                    if let (Some(pre), Some(w), Some(m)) =
                        (pending_auto_compact_pre, ctx_window.filter(|&w| w > 0), model.as_deref())
                    {
                        pending_auto_compact_pre = None;
                        let pct = ((pre as f64 / w as f64) * 100.0).round().clamp(1.0, 100.0) as u8;
                        ctx_compact_percent = Some(pct);
                        let m = m.to_string();
                        persist!(move |c| crate::db::settings::record_auto_compact_percent(c, &m, pct));
                    }
                    let snapshot = (used_tokens, ctx_window, ctx_compact_percent, ctx_compacted_at);
                    if last_emitted_ctx != Some(snapshot) {
                        last_emitted_ctx = Some(snapshot);
                        let (tid, win, comp_at) = (id.clone(), ctx_window, ctx_compacted_at);
                        persist!(move |c| threads::set_context_usage(c, &tid, Some(used_tokens), win, comp_at));
                        emit(
                            sink,
                            &id,
                            AgentEvent::ContextUsage {
                                used_tokens,
                                window_tokens: ctx_window,
                                compact_percent: ctx_compact_percent,
                                compacted_at: ctx_compacted_at,
                            },
                        );
                    }
                }
                AdapterEvent::ContextCompacted { trigger, pre_tokens, post_tokens } => {
                    let at = now_ms();
                    ctx_compacted_at = Some(at);
                    if ctx_window.is_none() && rt.agent == AgentKind::Antigravity {
                        ctx_window = model.as_deref().and_then(crate::pricing::context_window_of);
                    }
                    if trigger.as_deref() == Some("auto") {
                        if let Some(pre) = pre_tokens.filter(|&n| n > 0) {
                            if let (Some(w), Some(m)) = (ctx_window.filter(|&w| w > 0), model.as_deref()) {
                                let pct = ((pre as f64 / w as f64) * 100.0).round().clamp(1.0, 100.0) as u8;
                                ctx_compact_percent = Some(pct);
                                let m = m.to_string();
                                persist!(move |c| crate::db::settings::record_auto_compact_percent(c, &m, pct));
                            } else {
                                pending_auto_compact_pre = Some(pre);
                            }
                        }
                    }
                    if let Some(post) = post_tokens.filter(|&n| n >= 0) {
                        ctx_used = Some(post);
                    }
                    let (tid, used, win) = (id.clone(), ctx_used, ctx_window);
                    persist!(move |c| threads::set_context_usage(c, &tid, used, win, Some(at)));
                    if let Some(used_tokens) = ctx_used {
                        let snapshot = (used_tokens, ctx_window, ctx_compact_percent, ctx_compacted_at);
                        if last_emitted_ctx != Some(snapshot) {
                            last_emitted_ctx = Some(snapshot);
                            emit(
                                sink,
                                &id,
                                AgentEvent::ContextUsage {
                                    used_tokens,
                                    window_tokens: ctx_window,
                                    compact_percent: ctx_compact_percent,
                                    compacted_at: ctx_compacted_at,
                                },
                            );
                        }
                    }
                }
                AdapterEvent::Subagent {
                    tool_call_id,
                    description,
                    subagent_type,
                    status,
                    tool_uses,
                    tokens,
                    last_tool,
                    agent,
                    model,
                    parent_id,
                    parent_node_id,
                    prompt,
                    output,
                    message_count,
                } => {
                    let superseded = {
                        let mut sessions = self.lock();
                        match sessions.get_mut(&id) {
                            Some(s) if s.generation == generation => {
                                s.subagents.task_update(&tool_call_id, status);
                                false
                            }
                            Some(_) => true,
                            None => false,
                        }
                    };
                    if superseded {
                        continue;
                    }
                    let ts = now_ms();
                    let ended_at = (status != SubagentStatus::Running).then_some(ts);
                    let agent_key = agent.or_else(|| (rt.agent == AgentKind::ClaudeCode).then(|| "claude".to_string()));
                    let upsert = crate::db::subagents::SubagentUpsert {
                        thread_id: id.clone(),
                        node_id: tool_call_id.clone(),
                        parent_node_id: parent_node_id.clone(),
                        source: SubagentSource::Task,
                        agent: agent_key.clone(),
                        model: model.clone(),
                        role: description.clone().or_else(|| subagent_type.clone()),
                        subagent_type: subagent_type.clone(),
                        status,
                        prompt: prompt.clone(),
                        output: output.clone(),
                        command: None,
                        tool_uses,
                        tokens,
                        last_tool: last_tool.clone(),
                        message_count,
                        started_at: ts,
                        ended_at,
                        updated_at: ts,
                    };
                    persist!(move |c| crate::db::subagents::upsert(c, &upsert));
                    emit(
                        sink,
                        &id,
                        AgentEvent::SubagentUpdate {
                            tool_call_id,
                            description,
                            subagent_type,
                            status,
                            tool_uses,
                            tokens,
                            last_tool,
                            source: SubagentSource::Task,
                            agent: agent_key,
                            model,
                            command: None,
                            pid: None,
                            output,
                            parent_tool_call_id: parent_id,
                            parent_node_id,
                            prompt,
                            message_count,
                            started_at: (status == SubagentStatus::Running).then_some(ts),
                            ended_at,
                        },
                    );
                }
                AdapterEvent::SideAnswer { request_id, answer } => {
                    let waiting = self.lock().get_mut(&id).and_then(|s| s.side_questions.remove(&request_id));
                    if let Some(tx) = waiting {
                        let _ = tx.send(answer);
                    }
                }
                AdapterEvent::Warning(w) => tracing::debug!(thread = %id, "{w}"),
                AdapterEvent::Exited { code, stderr_tail } => {
                    let (stopped, shutdown, was_busy, dangling_subs, running_now) = {
                        let mut sessions = self.lock();
                        let flags = match sessions.get(&id) {
                            Some(s) if s.generation == generation => (s.stop_requested, s.shutdown_requested, s.busy),
                            _ => (false, true, false),
                        };
                        let dangling = if sessions.get(&id).is_some_and(|s| s.generation == generation) {
                            sessions
                                .remove(&id)
                                .map(|mut s| {
                                    bg_tool_ids.extend(s.bg_tasks.into_keys());
                                    s.subagents.finish_all()
                                })
                                .unwrap_or_default()
                        } else {
                            Vec::new()
                        };
                        let running_now = sessions.get(&id).map_or(0, |s| s.bg_tasks.len() as u32);
                        (flags.0, flags.1, flags.2, dangling, running_now)
                    };
                    if !bg_tool_ids.is_empty() {
                        let ids: Vec<String> = bg_tool_ids.drain().collect();
                        let ids_db = ids.clone();
                        persist!(move |c| chat::close_background_tool_ids(c, &ids_db, now_ms()));
                        for tool_call_id in ids {
                            emit(
                                sink,
                                &id,
                                AgentEvent::ToolCallResult {
                                    tool_call_id,
                                    output: String::new(),
                                    is_error: false,
                                    status: Some(ToolStatus::Cancelled),
                                    changes: Vec::new(),
                                },
                            );
                        }
                        emit(sink, &id, AgentEvent::BackgroundTasksChanged { running: running_now });
                    }
                    if !shutdown {
                        if !dangling_subs.is_empty() {
                            let (tid, ids): (String, Vec<String>) =
                                (id.clone(), dangling_subs.iter().map(|(s, _)| s.clone()).collect());
                            persist!(move |c| {
                                crate::db::subagents::finish_running_ids(
                                    c,
                                    &tid,
                                    &ids,
                                    SubagentStatus::Failed,
                                    now_ms(),
                                )
                            });
                        }
                        finish_subagents(sink, &id, dangling_subs, SubagentStatus::Failed);
                    }
                    let was_active = was_busy || last_status.as_ref().is_some_and(|(s, _)| s.is_active());
                    tracing::info!(thread = %id, ?code, was_active, was_busy, "agent session exited");
                    if stopped && !shutdown {
                        // Stop on an agent without an interrupt message = kill: that's a cancellation — also when
                        // it was killed before reporting anything (Antigravity still starting: no status yet).
                        let tid = id.clone();
                        persist!(move |c| {
                            let now = now_ms();
                            chat::close_dangling_tools(c, &tid, now)?;
                            threads::set_status(c, &tid, ThreadStatus::Cancelled, now)
                        });
                        emit(
                            sink,
                            &id,
                            AgentEvent::ThreadStatusChanged { status: ThreadStatus::Cancelled, detail: None },
                        );
                    } else if was_active && !shutdown {
                        let tail = stderr_tail.trim();
                        let stale_resume =
                            resumed_from.is_some() && !session_initialized && is_missing_session_error(tail);
                        if stale_resume {
                            tracing::warn!(thread = %id, session = ?resumed_from, "resumed session not found on exit; clearing session_ref");
                            let tid = id.clone();
                            persist!(move |c| threads::clear_session(c, &tid));
                        }
                        let issue = if stale_resume { None } else { access::classify_error(tail) };
                        let message = if stale_resume {
                            stale_session_reset_message()
                        } else if tail.is_empty() {
                            let code = code.map_or("?".into(), |c| c.to_string());
                            crate::tr!(
                                "Le processus de l'agent s'est arrêté (code {code}).",
                                "The agent process stopped (code {code})."
                            )
                        } else {
                            crate::tr!(
                                "Le processus de l'agent s'est arrêté : {}",
                                "The agent process stopped: {}",
                                tail.lines().last().unwrap_or(tail)
                            )
                        };
                        {
                            let (tid, m) = (id.clone(), message.clone());
                            persist!(move |c| {
                                let now = now_ms();
                                chat::insert_message(
                                    c,
                                    &uuid::Uuid::new_v4().to_string(),
                                    &tid,
                                    "error",
                                    &m,
                                    access::error_meta(issue).as_ref(),
                                    now,
                                )?;
                                chat::close_dangling_tools(c, &tid, now)?;
                                threads::set_status(c, &tid, ThreadStatus::Error, now)
                            });
                        }
                        emit(sink, &id, AgentEvent::ThreadError { message, fatal: true, issue });
                        emit(sink, &id, AgentEvent::ThreadStatusChanged { status: ThreadStatus::Error, detail: None });
                    }
                    break;
                }
            }
        }
        // Safety cleanup if the adapter's event channel closed without sending AdapterEvent::Exited.
        if !bg_tool_ids.is_empty() {
            let running_now = {
                let mut sessions = self.lock();
                if let Some(s) = sessions.get_mut(&id).filter(|s| s.generation == generation) {
                    bg_tool_ids.extend(s.bg_tasks.drain().map(|(k, _)| k));
                }
                sessions.get(&id).map_or(0, |s| s.bg_tasks.len() as u32)
            };
            let ids: Vec<String> = bg_tool_ids.drain().collect();
            let ids_db = ids.clone();
            persist!(move |c| chat::close_background_tool_ids(c, &ids_db, now_ms()));
            for tool_call_id in ids {
                emit(
                    sink,
                    &id,
                    AgentEvent::ToolCallResult {
                        tool_call_id,
                        output: String::new(),
                        is_error: false,
                        status: Some(ToolStatus::Cancelled),
                        changes: Vec::new(),
                    },
                );
            }
            emit(sink, &id, AgentEvent::BackgroundTasksChanged { running: running_now });
        }
        if let Some(tok) = mcp_token.as_deref() {
            self.control_auth.revoke_token(tok);
        }
    }
}

fn record_usage(
    c: &rusqlite::Connection,
    thread_id: &str,
    project_id: Option<&str>,
    agent: AgentKind,
    model: Option<&str>,
    u: &TokenUsage,
    ts: i64,
) -> AppResult<()> {
    c.execute(
        "INSERT INTO token_usage (thread_id, project_id, agent, model, input_tokens, output_tokens,
                                  cache_read_tokens, cache_write_tokens, cost_usd, ts)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        rusqlite::params![
            thread_id,
            project_id,
            agent,
            model,
            u.input as i64,
            u.output as i64,
            u.cache_read as i64,
            u.cache_write as i64,
            u.cost_usd,
            ts
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(title_from_prompt("\n  Corrige le bug\nde login"), "Corrige le bug");
        assert_eq!(title_from_prompt("   "), "Nouveau thread");
        let long = "a".repeat(80);
        assert_eq!(title_from_prompt(&long).chars().count(), 60);
    }

    #[test]
    fn answered_approval_leaves_the_waiting_status() {
        let registry = AgentRegistry::default();
        let (commands, mut sent) = mpsc::unbounded_channel();
        let (inject, mut injected) = mpsc::unbounded_channel();
        let pending = HashMap::from([
            (
                "r1".to_string(),
                PendingPermission {
                    tool_name: "Bash".to_string(),
                    description: String::new(),
                    input: json!({ "command": "cargo build" }),
                    seq: 1,
                },
            ),
            (
                "r2".to_string(),
                PendingPermission {
                    tool_name: "Read".to_string(),
                    description: String::new(),
                    input: json!({ "file_path": "/a.rs" }),
                    seq: 2,
                },
            ),
        ]);
        registry.lock().insert(
            "t".into(),
            ActiveSession {
                commands,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending,
                pending_seq: 2,
                inject,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: None,
                turn_permission_mode: None,
                idle_since: Instant::now(),
                workspace: None,
                permission_mode: "manual".into(),
                plan_auto_approve: false,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        // Another card still pending: the chat keeps waiting.
        registry.respond_permission("t", "r2", true, None, None).unwrap();
        assert!(matches!(sent.try_recv(), Ok(SessionCommand::Permission(d)) if d.allow && d.request_id == "r2"));
        assert!(injected.try_recv().is_err());
        // Last one approved: the approved tool's activity.
        registry.respond_permission("t", "r1", true, None, None).unwrap();
        assert!(matches!(
            injected.try_recv(),
            Ok(AdapterEvent::Status { status: ThreadStatus::Running, detail: Some(d) }) if d == "cargo build"
        ));
        assert!(registry.respond_permission("t", "r1", true, None, None).is_err());
    }

    /// A message that cannot reach an agent (here: no working folder) must not leave the chat « starting ».
    #[tokio::test]
    async fn failed_send_does_not_leave_the_chat_starting() {
        use crate::events::EventSink;
        use crate::state::{AppPaths, AppState};

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("neuron-failed-send-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let collector = Arc::new(Collector(Mutex::new(Vec::new())));
        let sink: Arc<dyn EventSink> = collector.clone();
        let state = Arc::new(AppState::open(paths, sink, Instant::now()).unwrap());
        state
            .db
            .call(|c| {
                c.execute(
                    "INSERT INTO threads (id, agent, title, status, created_at, updated_at)
                     VALUES ('t1', 'claude_code', '', 'idle', 1, 1)",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        assert!(state.agents.send_prompt(&state, "t1", "hello", Vec::new(), None).await.is_err());
        let status = state.db.call(|c| Ok(threads::get(c, "t1")?.map(|t| t.status))).await.unwrap();
        assert_eq!(status, Some(ThreadStatus::Error));
        // The last status the UI hears about is the error, not « starting ».
        let last = collector
            .0
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|e| (e["event"]["kind"] == "ThreadStatusChanged").then(|| e["event"]["status"].clone()));
        assert_eq!(last, Some(json!("error")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn side_question_is_answered_during_a_turn() {
        use crate::events::EventSink;
        use crate::state::{AppPaths, AppState};

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("neuron-bg-pump-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let collector = Arc::new(Collector(Mutex::new(Vec::new())));
        let sink: Arc<dyn EventSink> = collector.clone();
        let state = Arc::new(AppState::open(paths, sink, Instant::now()).unwrap());
        state
            .db
            .call(|c| {
                c.execute(
                    "INSERT INTO threads (id, agent, title, status, created_at, updated_at, cwd)
                     VALUES ('t1', 'claude_code', 'BG', 'running', 1, 1, '.')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let registry = Arc::new(AgentRegistry::default());
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (inj_tx, inj_rx) = mpsc::unbounded_channel();
        registry.lock().insert(
            "t1".into(),
            ActiveSession {
                commands: cmd_tx,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending: HashMap::new(),
                pending_seq: 0,
                inject: inj_tx,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: None,
                turn_permission_mode: None,
                idle_since: Instant::now() - Duration::from_secs(600),
                workspace: None,
                permission_mode: "manual".into(),
                plan_auto_approve: false,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        let rt = ThreadRuntime {
            id: "t1".into(),
            agent: AgentKind::ClaudeCode,
            project_id: None,
            model: None,
            cwd: Some(".".into()),
            permission_mode: "manual".into(),
            plan_auto_approve: false,
            effort: None,
            session_ref: None,
            context: None,
            title: "BG".into(),
            workspace: None,
            context_tokens: None,
            context_window: None,
            context_compacted_at: None,
        };

        let pump_handle = {
            let reg = Arc::clone(&registry);
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                reg.pump(st, rt, ev_rx, inj_rx, 1, None).await;
            })
        };

        registry.send_prompt(&state, "t1", "/btw why \"x\"?", Vec::new(), None).await.unwrap();
        let sent = cmd_rx.recv().await;
        let Some(SessionCommand::SideQuestion { request_id, question, history }) = sent else { panic!("{sent:?}") };
        assert_eq!((question.as_str(), history.len()), ("why \"x\"?", 0));
        // An answer nobody waits for is ignored.
        ev_tx.send(AdapterEvent::SideAnswer { request_id: "other".into(), answer: Err("no".into()) }).unwrap();
        ev_tx.send(AdapterEvent::SideAnswer { request_id, answer: Ok("because".into()) }).unwrap();
        let shown = |kind: &'static str| {
            let collector = Arc::clone(&collector);
            async move {
                for _ in 0..200 {
                    let found = collector.0.lock().unwrap().iter().find(|e| e["event"]["kind"] == kind).cloned();
                    if found.is_some() {
                        return found;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                None
            }
        };
        let output = shown("CommandOutput").await.unwrap();
        assert_eq!((&output["event"]["name"], &output["event"]["text"]), (&json!("btw"), &json!("because")));

        // The next one carries the first; the process dies before answering: an error, not a lost question.
        registry.send_prompt(&state, "t1", "/btw and then?", Vec::new(), None).await.unwrap();
        let sent = cmd_rx.recv().await;
        let Some(SessionCommand::SideQuestion { history, .. }) = sent else { panic!("{sent:?}") };
        let first = crate::agents::SideExchange { question: "why \"x\"?".into(), response: "because".into() };
        assert_eq!(history, [first]);
        // Neither of them touched the turn.
        assert!(registry.lock().get("t1").unwrap().busy);
        assert!(!collector.0.lock().unwrap().iter().any(|e| e["event"]["kind"] == "ThreadStatusChanged"));
        ev_tx.send(AdapterEvent::Exited { code: Some(0), stderr_tail: String::new() }).unwrap();
        drop(ev_tx);
        pump_handle.await.unwrap();
        assert!(shown("ThreadError").await.is_some());
    }

    #[tokio::test]
    async fn pump_tracks_background_tasks_across_turn_end_finish_and_exit() {
        use crate::agents::BackgroundTaskStatus;
        use crate::events::EventSink;
        use crate::state::{AppPaths, AppState};

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("neuron-bg-pump-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let collector = Arc::new(Collector(Mutex::new(Vec::new())));
        let sink: Arc<dyn EventSink> = collector.clone();
        let state = Arc::new(AppState::open(paths, sink, Instant::now()).unwrap());
        state
            .db
            .call(|c| {
                c.execute(
                    "INSERT INTO threads (id, agent, title, status, created_at, updated_at, cwd)
                     VALUES ('t1', 'claude_code', 'BG', 'running', 1, 1, '.')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let registry = Arc::new(AgentRegistry::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (inj_tx, inj_rx) = mpsc::unbounded_channel();
        registry.lock().insert(
            "t1".into(),
            ActiveSession {
                commands: cmd_tx,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending: HashMap::new(),
                pending_seq: 0,
                inject: inj_tx,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: None,
                turn_permission_mode: None,
                idle_since: Instant::now() - Duration::from_secs(600),
                workspace: None,
                permission_mode: "manual".into(),
                plan_auto_approve: false,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        let rt = ThreadRuntime {
            id: "t1".into(),
            agent: AgentKind::ClaudeCode,
            project_id: None,
            model: None,
            cwd: Some(".".into()),
            permission_mode: "manual".into(),
            plan_auto_approve: false,
            effort: None,
            session_ref: None,
            context: None,
            title: "BG".into(),
            workspace: None,
            context_tokens: None,
            context_window: None,
            context_compacted_at: None,
        };

        let pump_handle = {
            let reg = Arc::clone(&registry);
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                reg.pump(st, rt, ev_rx, inj_rx, 1, None).await;
            })
        };

        // 1. Start two background tasks, finish the turn while both are still running.
        ev_tx
            .send(AdapterEvent::ToolCallStart {
                id: "bg1".into(),
                name: "Bash".into(),
                input: json!({"command": "watch1", "run_in_background": true}),
                parent_id: None,
            })
            .unwrap();
        ev_tx
            .send(AdapterEvent::BackgroundTaskStarted {
                tool_call_id: "bg1".into(),
                task_id: Some("task1".into()),
                output: "Command running in background with ID: task1.".into(),
            })
            .unwrap();
        ev_tx
            .send(AdapterEvent::ToolCallStart {
                id: "bg2".into(),
                name: "Bash".into(),
                input: json!({"command": "watch2", "run_in_background": true}),
                parent_id: None,
            })
            .unwrap();
        ev_tx
            .send(AdapterEvent::BackgroundTaskStarted {
                tool_call_id: "bg2".into(),
                task_id: Some("task2".into()),
                output: "Command running in background with ID: task2.".into(),
            })
            .unwrap();
        ev_tx
            .send(AdapterEvent::TurnComplete { usage: TokenUsage::default(), duration_ms: Some(100), error: None })
            .unwrap();

        // 2. First task completes via notification turn; second dies when the process exits.
        ev_tx
            .send(AdapterEvent::BackgroundTaskFinished {
                tool_call_id: Some("bg1".into()),
                task_id: Some("task1".into()),
                status: BackgroundTaskStatus::Completed,
                summary: Some("watch1 completed (exit code 0)".into()),
                output_file: None,
                from_notification: true,
            })
            .unwrap();
        ev_tx.send(AdapterEvent::Exited { code: Some(0), stderr_tail: String::new() }).unwrap();
        drop(ev_tx);
        pump_handle.await.unwrap();

        // Check emitted events: running 1 -> 2 -> 1 -> 0, plus TaskNotification and ToolCallResult flips.
        let events = collector.0.lock().unwrap().clone();
        let counts: Vec<u64> = events
            .iter()
            .filter_map(|e| {
                let ev = e.get("event")?;
                (ev.get("kind")?.as_str()? == "BackgroundTasksChanged").then(|| ev.get("running")?.as_u64())?
            })
            .collect();
        assert_eq!(counts, [1, 2, 1, 0]);
        assert!(events.iter().any(|e| {
            e["event"]["kind"] == "TaskNotification"
                && e["event"]["status"] == "ok"
                && e["event"]["summary"] == "watch1 completed (exit code 0)"
        }));

        // Check DB history: bg1 is Ok with ended_at, bg2 is Cancelled with ended_at, TaskNotification persisted.
        let items = state.db.call(|c| chat::history(c, "t1")).await.unwrap();
        assert!(items.iter().any(|i| matches!(
            i,
            chat::ChatItem::Tool { id, status: ToolStatus::Ok, ended_at: Some(_), output: Some(o), .. }
                if id == "bg1" && o.contains("watch1 completed")
        )));
        assert!(items.iter().any(|i| matches!(
            i,
            chat::ChatItem::Tool { id, status: ToolStatus::Cancelled, ended_at: Some(_), .. } if id == "bg2"
        )));
        assert!(items.iter().any(|i| matches!(
            i,
            chat::ChatItem::TaskNotification { status: ToolStatus::Ok, summary, .. }
                if summary == "watch1 completed (exit code 0)"
        )));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pump_persists_context_usage_and_learns_auto_compact_percent() {
        use crate::events::EventSink;
        use crate::state::{AppPaths, AppState};

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("neuron-ctx-pump-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let collector = Arc::new(Collector(Mutex::new(Vec::new())));
        let sink: Arc<dyn EventSink> = collector.clone();
        let state = Arc::new(AppState::open(paths, sink, Instant::now()).unwrap());
        state
            .db
            .call(|c| {
                c.execute(
                    "INSERT INTO threads (id, agent, model, title, status, created_at, updated_at, cwd)
                     VALUES ('t1', 'claude_code', 'claude-opus-5-5', 'Ctx', 'running', 1, 1, '.')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let registry = Arc::new(AgentRegistry::default());
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (_inj_tx, inj_rx) = mpsc::unbounded_channel();
        let rt = ThreadRuntime {
            id: "t1".into(),
            agent: AgentKind::ClaudeCode,
            project_id: None,
            model: Some("claude-opus-5-5".into()),
            cwd: Some(".".into()),
            permission_mode: "manual".into(),
            plan_auto_approve: false,
            effort: None,
            session_ref: None,
            context: None,
            title: "Ctx".into(),
            workspace: None,
            context_tokens: None,
            context_window: None,
            context_compacted_at: None,
        };

        let pump_handle = {
            let reg = Arc::clone(&registry);
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                reg.pump(st, rt, ev_rx, inj_rx, 1, None).await;
            })
        };

        ev_tx.send(AdapterEvent::ContextUsage { used_tokens: 124_400, window_tokens: Some(1_000_000) }).unwrap();
        // Exact duplicate: suppressed.
        ev_tx.send(AdapterEvent::ContextUsage { used_tokens: 124_400, window_tokens: Some(1_000_000) }).unwrap();
        // Auto compaction at 968_828 / 1_000_000 → 97 %, post_tokens drops to 52_208.
        ev_tx
            .send(AdapterEvent::ContextCompacted {
                trigger: Some("auto".into()),
                pre_tokens: Some(968_828),
                post_tokens: Some(52_208),
            })
            .unwrap();
        ev_tx.send(AdapterEvent::Exited { code: Some(0), stderr_tail: String::new() }).unwrap();
        drop(ev_tx);
        pump_handle.await.unwrap();

        let events = collector.0.lock().unwrap().clone();
        let ctx_events: Vec<&Value> =
            events.iter().filter_map(|e| e.get("event").filter(|ev| ev["kind"] == "ContextUsage")).collect();
        assert_eq!(ctx_events.len(), 2, "duplicate suppressed");
        assert_eq!(ctx_events[0]["usedTokens"], 124_400);
        assert_eq!(ctx_events[0]["windowTokens"], 1_000_000);
        assert!(ctx_events[0]["compactPercent"].is_null());
        assert_eq!(ctx_events[1]["usedTokens"], 52_208);
        assert_eq!(ctx_events[1]["compactPercent"], 97);
        assert!(ctx_events[1]["compactedAt"].is_number());

        let summary = state.db.call(|c| threads::get(c, "t1")).await.unwrap().unwrap();
        assert_eq!(summary.context_tokens, Some(52_208));
        assert_eq!(summary.context_window, Some(1_000_000));
        assert_eq!(summary.context_compact_percent, Some(97));
        assert!(summary.context_compacted_at.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pump_resolves_antigravity_context_window_from_model() {
        use crate::events::EventSink;
        use crate::state::{AppPaths, AppState};

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("neuron-agy-ctx-pump-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let collector = Arc::new(Collector(Mutex::new(Vec::new())));
        let sink: Arc<dyn EventSink> = collector.clone();
        let state = Arc::new(AppState::open(paths, sink, Instant::now()).unwrap());
        state
            .db
            .call(|c| {
                c.execute(
                    "INSERT INTO threads (id, agent, model, title, status, created_at, updated_at, cwd)
                     VALUES ('t-agy', 'antigravity', NULL, 'Gemini', 'running', 1, 1, '.')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let registry = Arc::new(AgentRegistry::default());
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (_inj_tx, inj_rx) = mpsc::unbounded_channel();
        let rt = ThreadRuntime {
            id: "t-agy".into(),
            agent: AgentKind::Antigravity,
            project_id: None,
            model: None,
            cwd: Some(".".into()),
            permission_mode: "manual".into(),
            plan_auto_approve: false,
            effort: None,
            session_ref: None,
            context: None,
            title: "Gemini".into(),
            workspace: None,
            context_tokens: None,
            context_window: None,
            context_compacted_at: None,
        };

        let pump_handle = {
            let reg = Arc::clone(&registry);
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                reg.pump(st, rt, ev_rx, inj_rx, 1, None).await;
            })
        };

        // Model learned from Antigravity's `init` event, then step usage reports no window.
        ev_tx
            .send(AdapterEvent::SessionInit { session_ref: "conv-1".into(), model: Some("gemini-4-neon-high".into()) })
            .unwrap();
        ev_tx.send(AdapterEvent::ContextUsage { used_tokens: 42_000, window_tokens: None }).unwrap();
        // Implausible cumulative totals (e.g. 1.4M or 100M on a 1M window) must be ignored.
        ev_tx.send(AdapterEvent::ContextUsage { used_tokens: 1_400_000, window_tokens: None }).unwrap();
        ev_tx.send(AdapterEvent::ContextUsage { used_tokens: 100_000_000, window_tokens: None }).unwrap();
        ev_tx.send(AdapterEvent::Exited { code: Some(0), stderr_tail: String::new() }).unwrap();
        drop(ev_tx);
        pump_handle.await.unwrap();

        let events = collector.0.lock().unwrap().clone();
        let ctx_events: Vec<&Value> =
            events.iter().filter_map(|e| e.get("event").filter(|ev| ev["kind"] == "ContextUsage")).collect();
        assert_eq!(ctx_events.len(), 1);
        assert_eq!(ctx_events[0]["usedTokens"], 42_000);
        assert_eq!(ctx_events[0]["windowTokens"], 1_048_576);

        let summary = state.db.call(|c| threads::get(c, "t-agy")).await.unwrap().unwrap();
        assert_eq!(summary.context_tokens, Some(42_000));
        assert_eq!(summary.context_window, Some(1_048_576));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pump_persists_task_plan_and_claude_default_tools() {
        use crate::agents::events::PlanTaskStatus;
        use crate::agents::task_plan::TaskPlanOp;
        use crate::events::EventSink;
        use crate::state::{AppPaths, AppState};

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("neuron-plan-pump-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let collector = Arc::new(Collector(Mutex::new(Vec::new())));
        let sink: Arc<dyn EventSink> = collector.clone();
        let state = Arc::new(AppState::open(paths, sink, Instant::now()).unwrap());
        state
            .db
            .call(|c| {
                c.execute(
                    "INSERT INTO threads (id, agent, title, status, created_at, updated_at, cwd)
                     VALUES ('tp1', 'claude_code', 'Plan', 'running', 1, 1, '.')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let registry = Arc::new(AgentRegistry::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (inj_tx, inj_rx) = mpsc::unbounded_channel();
        registry.lock().insert(
            "tp1".into(),
            ActiveSession {
                commands: cmd_tx,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending: HashMap::new(),
                pending_seq: 0,
                inject: inj_tx,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: None,
                turn_permission_mode: None,
                idle_since: Instant::now(),
                workspace: None,
                permission_mode: "manual".into(),
                plan_auto_approve: false,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        let rt = ThreadRuntime {
            id: "tp1".into(),
            agent: AgentKind::ClaudeCode,
            project_id: None,
            model: None,
            cwd: Some(".".into()),
            permission_mode: "manual".into(),
            plan_auto_approve: false,
            effort: None,
            session_ref: None,
            context: None,
            title: "Plan".into(),
            workspace: None,
            context_tokens: None,
            context_window: None,
            context_compacted_at: None,
        };

        let pump_handle = {
            let reg = Arc::clone(&registry);
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                reg.pump(st, rt, ev_rx, inj_rx, 1, None).await;
            })
        };

        ev_tx
            .send(AdapterEvent::ClaudeDefaultTools {
                tools: vec!["Bash".into(), "Read".into(), "Write".into()],
                version: Some("2.1.333".into()),
            })
            .unwrap();
        ev_tx
            .send(AdapterEvent::TaskPlan(TaskPlanOp::Create {
                id: "1".into(),
                title: "Write a.txt".into(),
                active_label: Some("Writing a.txt".into()),
            }))
            .unwrap();
        ev_tx
            .send(AdapterEvent::TaskPlan(TaskPlanOp::Update {
                id: "1".into(),
                title: None,
                active_label: None,
                status: Some(PlanTaskStatus::InProgress),
            }))
            .unwrap();
        ev_tx
            .send(AdapterEvent::TaskPlan(TaskPlanOp::Update {
                id: "1".into(),
                title: None,
                active_label: None,
                status: Some(PlanTaskStatus::Completed),
            }))
            .unwrap();
        ev_tx.send(AdapterEvent::Exited { code: Some(0), stderr_tail: String::new() }).unwrap();
        drop(ev_tx);
        pump_handle.await.unwrap();

        let stored_tools =
            state.db.call(|c| crate::db::settings::get(c, crate::db::settings::CLAUDE_DEFAULT_TOOLS)).await.unwrap();
        assert_eq!(stored_tools, Some(json!({ "version": "2.1.333", "tools": ["Bash", "Read", "Write"] })));

        let summary = state.db.call(|c| threads::get(c, "tp1")).await.unwrap().unwrap();
        assert_eq!(summary.task_plan.len(), 1);
        assert_eq!(summary.task_plan[0].title, "Write a.txt");
        assert_eq!(summary.task_plan[0].active_label.as_deref(), Some("Writing a.txt"));
        assert_eq!(summary.task_plan[0].status, PlanTaskStatus::Completed);
        assert!(summary.task_plan[0].started_at.is_some());
        assert!(summary.task_plan[0].ended_at.is_some());

        let emitted: Vec<Value> =
            collector.0.lock().unwrap().iter().filter(|e| e["event"]["kind"] == "TaskPlanUpdated").cloned().collect();
        assert_eq!(emitted.len(), 3);
        let plan_id = emitted[0]["event"]["planId"].as_str().expect("planId").to_string();
        assert!(!plan_id.is_empty());
        assert_eq!(emitted[1]["event"]["planId"].as_str(), Some(plan_id.as_str()));
        assert_eq!(emitted[2]["event"]["planId"].as_str(), Some(plan_id.as_str()));
        assert_eq!(emitted[2]["event"]["tasks"][0]["status"], "completed");

        let hist = state.db.call(|c| chat::history(c, "tp1")).await.unwrap();
        let plan_items: Vec<_> = hist
            .iter()
            .filter_map(|it| match it {
                chat::ChatItem::TaskPlan { id, tasks } => Some((id.as_str(), tasks)),
                _ => None,
            })
            .collect();
        assert_eq!(plan_items.len(), 1);
        assert_eq!(plan_items[0].0, plan_id);
        assert_eq!(plan_items[0].1[0].status, PlanTaskStatus::Completed);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pump_persists_multiple_task_plans_across_turns_in_order() {
        use crate::agents::events::PlanTaskStatus;
        use crate::agents::task_plan::{PlanTaskDraft, TaskPlanOp};
        use crate::events::EventSink;
        use crate::state::{AppPaths, AppState};

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("neuron-multi-plan-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let collector = Arc::new(Collector(Mutex::new(Vec::new())));
        let sink: Arc<dyn EventSink> = collector.clone();
        let state = Arc::new(AppState::open(paths, sink, Instant::now()).unwrap());
        state
            .db
            .call(|c| {
                c.execute(
                    "INSERT INTO threads (id, agent, title, status, created_at, updated_at, cwd)
                     VALUES ('tp2', 'antigravity', 'Multi Plan', 'running', 1, 1, '.')",
                    [],
                )?;
                chat::insert_message(c, "u1", "tp2", "user", "First request", None, 10)?;
                Ok(())
            })
            .await
            .unwrap();

        let registry = Arc::new(AgentRegistry::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (inj_tx, inj_rx) = mpsc::unbounded_channel();
        registry.lock().insert(
            "tp2".into(),
            ActiveSession {
                commands: cmd_tx,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending: HashMap::new(),
                pending_seq: 0,
                inject: inj_tx,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: None,
                turn_permission_mode: None,
                idle_since: Instant::now(),
                workspace: None,
                permission_mode: "manual".into(),
                plan_auto_approve: false,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        let rt = ThreadRuntime {
            id: "tp2".into(),
            agent: AgentKind::Antigravity,
            project_id: None,
            model: None,
            cwd: Some(".".into()),
            permission_mode: "manual".into(),
            plan_auto_approve: false,
            effort: None,
            session_ref: None,
            context: None,
            title: "Multi Plan".into(),
            workspace: None,
            context_tokens: None,
            context_window: None,
            context_compacted_at: None,
        };

        let pump_handle = {
            let reg = Arc::clone(&registry);
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                reg.pump(st, rt, ev_rx, inj_rx, 1, None).await;
            })
        };

        let draft = |title: &str, status: PlanTaskStatus| PlanTaskDraft {
            id: None,
            title: title.into(),
            active_label: None,
            status,
        };
        let wait_plan_events = |expected: usize| {
            let col = Arc::clone(&collector);
            async move {
                for _ in 0..400 {
                    let n = col.0.lock().unwrap().iter().filter(|e| e["event"]["kind"] == "TaskPlanUpdated").count();
                    if n >= expected {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                panic!("timed out waiting for {expected} TaskPlanUpdated events");
            }
        };

        ev_tx
            .send(AdapterEvent::TaskPlan(TaskPlanOp::ReplaceList(vec![draft(
                "Plan 1 Step",
                PlanTaskStatus::InProgress,
            )])))
            .unwrap();
        wait_plan_events(1).await;

        ev_tx
            .send(AdapterEvent::TaskPlan(TaskPlanOp::ReplaceList(vec![draft(
                "Plan 1 Step",
                PlanTaskStatus::Completed,
            )])))
            .unwrap();
        wait_plan_events(2).await;

        // Second user prompt arrives, marking a turn boundary before the second plan.
        state.db.call(|c| chat::insert_message(c, "u2", "tp2", "user", "Second request", None, 20)).await.unwrap();
        registry.lock().get_mut("tp2").unwrap().task_plan.mark_new_turn();

        ev_tx
            .send(AdapterEvent::TaskPlan(TaskPlanOp::ReplaceList(vec![draft(
                "Plan 2 Step",
                PlanTaskStatus::InProgress,
            )])))
            .unwrap();
        wait_plan_events(3).await;

        registry.lock().get_mut("tp2").unwrap().shutdown_requested = true;
        ev_tx.send(AdapterEvent::Exited { code: Some(0), stderr_tail: String::new() }).unwrap();
        drop(ev_tx);
        pump_handle.await.unwrap();

        let emitted: Vec<Value> =
            collector.0.lock().unwrap().iter().filter(|e| e["event"]["kind"] == "TaskPlanUpdated").cloned().collect();
        assert_eq!(emitted.len(), 3);
        let p1 = emitted[0]["event"]["planId"].as_str().unwrap().to_string();
        let p2 = emitted[2]["event"]["planId"].as_str().unwrap().to_string();
        assert_eq!(emitted[1]["event"]["planId"].as_str(), Some(p1.as_str()));
        assert_ne!(p1, p2);

        let hist = state.db.call(|c| chat::history(c, "tp2")).await.unwrap();
        assert_eq!(hist.len(), 4);
        assert!(matches!(&hist[0], chat::ChatItem::User { id, .. } if id == "u1"));
        assert!(
            matches!(&hist[1], chat::ChatItem::TaskPlan { id, tasks } if id == &p1 && tasks[0].title == "Plan 1 Step" && tasks[0].status == PlanTaskStatus::Completed)
        );
        assert!(matches!(&hist[2], chat::ChatItem::User { id, .. } if id == "u2"));
        assert!(
            matches!(&hist[3], chat::ChatItem::TaskPlan { id, tasks } if id == &p2 && tasks[0].title == "Plan 2 Step" && tasks[0].status == PlanTaskStatus::InProgress)
        );

        let summary = state.db.call(|c| threads::get(c, "tp2")).await.unwrap().unwrap();
        assert_eq!(summary.task_plan.len(), 1);
        assert_eq!(summary.task_plan[0].title, "Plan 2 Step");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pump_persists_subagent_graph_and_nested_children() {
        use crate::events::EventSink;
        use crate::state::{AppPaths, AppState};

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("neuron-subgraph-test-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let collector = Arc::new(Collector(Mutex::new(Vec::new())));
        let sink: Arc<dyn EventSink> = collector.clone();
        let state = Arc::new(AppState::open(paths, sink, Instant::now()).unwrap());
        state
            .db
            .call(|c| {
                c.execute(
                    "INSERT INTO threads (id, agent, title, status, created_at, updated_at, cwd)
                     VALUES ('tg', 'claude_code', 'Graph', 'running', 1, 1, '.')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let rt = state.db.call(|c| threads::runtime(c, "tg")).await.unwrap().unwrap();
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (inj_tx, inj_rx) = mpsc::unbounded_channel();
        state.agents.lock().insert(
            "tg".into(),
            ActiveSession {
                commands: cmd_tx,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending: HashMap::new(),
                pending_seq: 0,
                inject: inj_tx,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: Some(Instant::now()),
                turn_permission_mode: None,
                idle_since: Instant::now(),
                workspace: None,
                permission_mode: "manual".into(),
                plan_auto_approve: false,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: crate::agents::task_plan::TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        let pump_handle = tokio::spawn(Arc::clone(&state.agents).pump(Arc::clone(&state), rt, ev_rx, inj_rx, 1, None));

        // 1. Main agent launches Claude sub-agent.
        ev_tx
            .send(AdapterEvent::ToolCallStart {
                id: "sub_lead".into(),
                name: "Agent".into(),
                input: json!({"description": "Lead reviewer", "subagent_type": "general-purpose", "prompt": "Audit repo"}),
                parent_id: None,
            })
            .unwrap();
        // 2. Sub-agent launches a nested Codex CLI sub-agent via Bash.
        ev_tx
            .send(AdapterEvent::ToolCallStart {
                id: "sub_cli".into(),
                name: "Bash".into(),
                input: json!({"command": "codex exec \"run clippy\""}),
                parent_id: Some("sub_lead".into()),
            })
            .unwrap();
        ev_tx
            .send(AdapterEvent::ToolCallResult { id: "sub_cli".into(), output: "0 warnings".into(), is_error: false })
            .unwrap();
        // 3. Lead sub-agent finishes with stats and output.
        ev_tx
            .send(AdapterEvent::Subagent {
                tool_call_id: "sub_lead".into(),
                description: Some("Lead reviewer".into()),
                subagent_type: Some("general-purpose".into()),
                status: SubagentStatus::Completed,
                tool_uses: Some(2),
                tokens: Some(4500),
                last_tool: Some("Bash".into()),
                agent: None,
                model: Some("claude-sonnet-4-6".into()),
                parent_id: None,
                parent_node_id: None,
                prompt: None,
                output: Some("Looks great".into()),
                message_count: Some(2),
            })
            .unwrap();
        ev_tx
            .send(AdapterEvent::TurnComplete { usage: TokenUsage::default(), duration_ms: Some(500), error: None })
            .unwrap();
        ev_tx.send(AdapterEvent::Exited { code: Some(0), stderr_tail: String::new() }).unwrap();
        drop(ev_tx);
        pump_handle.await.unwrap();

        let events = collector.0.lock().unwrap().clone();
        assert!(events.iter().any(|e| {
            e["event"]["kind"] == "SubagentUpdate"
                && e["event"]["toolCallId"] == "sub_cli"
                && e["event"]["parentNodeId"] == "sub_lead"
        }));

        let nodes = state.db.call(|c| crate::db::subagents::list_for_thread(c, "tg")).await.unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].id, "sub_lead");
        assert_eq!(nodes[0].parent_node_id, None);
        assert_eq!(nodes[0].role, "Lead reviewer");
        assert_eq!(nodes[0].prompt.as_deref(), Some("Audit repo"));
        assert_eq!(nodes[0].output.as_deref(), Some("Looks great"));
        assert_eq!(nodes[0].tool_uses, Some(2));
        assert_eq!(nodes[0].tokens, Some(4500));
        assert_eq!(nodes[0].message_count, 2);
        assert_eq!(nodes[0].status, SubagentStatus::Completed);

        assert_eq!(nodes[1].id, "sub_cli");
        assert_eq!(nodes[1].parent_node_id.as_deref(), Some("sub_lead"));
        assert_eq!(nodes[1].source, SubagentSource::Command);
        assert_eq!(nodes[1].agent.as_deref(), Some("codex"));
        assert_eq!(nodes[1].output.as_deref(), Some("0 warnings"));
        assert_eq!(nodes[1].status, SubagentStatus::Completed);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agent_started_turns_count_as_work() {
        use crate::agents::events::DeltaChannel;
        let text = AdapterEvent::TextDelta { item_id: "m".into(), channel: DeltaChannel::Text, text: "hi".into() };
        assert!(marks_agent_working(&text));
        assert!(marks_agent_working(&AdapterEvent::Status { status: ThreadStatus::Thinking, detail: None }));
        assert!(!marks_agent_working(&AdapterEvent::Status { status: ThreadStatus::Done, detail: None }));
        assert!(!marks_agent_working(&AdapterEvent::Exited { code: Some(0), stderr_tail: String::new() }));
    }

    #[test]
    fn detects_missing_session_errors() {
        assert!(is_missing_session_error(r#"conversation "e259c72d-20c9-47d8-9cfa-8529e971f8bf" not found"#));
        assert!(is_missing_session_error("No conversation found with session ID: 1234"));
        assert!(is_missing_session_error("thread abc not found"));
        assert!(is_missing_session_error("no rollout found for session"));
        assert!(!is_missing_session_error("working folder not found: /tmp/foo"));
        assert!(!is_missing_session_error("file not found"));
    }

    #[test]
    fn plan_auto_approve_rules() {
        // Plan mode with plan_auto_approve: allows inspection tools (Bash, MCP, WebFetch), keeps edits & interactive tools prompted.
        assert!(should_auto_approve_permission("plan", true, "Bash"));
        assert!(should_auto_approve_permission("plan", true, "WebFetch"));
        assert!(should_auto_approve_permission("plan", true, "mcp__neuron__neuron_chats"));
        assert!(!should_auto_approve_permission("plan", true, "ExitPlanMode"));
        assert!(!should_auto_approve_permission("plan", true, "AskUserQuestion"));
        assert!(!should_auto_approve_permission("plan", true, "Edit"));
        assert!(!should_auto_approve_permission("plan", true, "Write"));
        assert!(!should_auto_approve_permission("plan", true, "NotebookEdit"));
        assert!(!should_auto_approve_permission("plan", true, "MultiEdit"));
        assert!(!should_auto_approve_permission("plan", true, "mcp__neuron_remote__remote_write"));
        assert!(!should_auto_approve_permission("plan", true, "mcp__neuron_remote__remote_edit"));
        assert!(!should_auto_approve_permission("plan", true, "mcp__neuron_remote__remote_run"));
        assert!(!should_auto_approve_permission("plan", true, "neuron_remote.remote_run"));
        assert!(!should_auto_approve_permission("plan", true, "mcp__neuron__neuron_chats_send"));
        assert!(!should_auto_approve_permission("plan", true, "neuron.neuron_chats_send"));

        // Plan mode without plan_auto_approve: never auto-approves.
        assert!(!should_auto_approve_permission("plan", false, "Bash"));
        assert!(!should_auto_approve_permission("manual", true, "Bash"));

        // Full bypass: auto-approves all non-interactive tools, never ExitPlanMode / AskUserQuestion.
        assert!(should_auto_approve_permission("bypassPermissions", false, "Bash"));
        assert!(should_auto_approve_permission("bypassPermissions", false, "Edit"));
        assert!(!should_auto_approve_permission("bypassPermissions", false, "ExitPlanMode"));
        assert!(!should_auto_approve_permission("bypassPermissions", false, "AskUserQuestion"));
    }

    #[test]
    fn set_mode_live_auto_resolves_pending_permissions() {
        use crate::events::EventSink;

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let registry = AgentRegistry::new(None, Arc::new(crate::control::ControlAuth::new()));
        let (commands, mut sent) = mpsc::unbounded_channel();
        let (inject, mut injected) = mpsc::unbounded_channel();
        let mut pending = HashMap::new();
        pending.insert(
            "r_bash".into(),
            PendingPermission {
                tool_name: "Bash".into(),
                description: String::new(),
                input: json!({"command": "ls -la"}),
                seq: 1,
            },
        );
        pending.insert(
            "r_exit".into(),
            PendingPermission {
                tool_name: "ExitPlanMode".into(),
                description: String::new(),
                input: json!({"plan": "1. Do X"}),
                seq: 2,
            },
        );
        registry.lock().insert(
            "t".into(),
            ActiveSession {
                commands,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending,
                pending_seq: 2,
                inject,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: None,
                turn_permission_mode: None,
                idle_since: Instant::now(),
                workspace: None,
                permission_mode: "plan".into(),
                plan_auto_approve: false,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        let sink = Collector(Mutex::new(Vec::new()));

        // Staying in Plan while enabling plan_auto_approve: no SetMode resent, Bash auto-approved, ExitPlanMode stays pending.
        assert!(registry.set_mode_live(&sink, "t", AgentKind::ClaudeCode, "plan", true));
        assert!(matches!(sent.try_recv(), Ok(SessionCommand::Permission(d)) if d.allow && d.request_id == "r_bash"));
        assert!(sent.try_recv().is_err());
        // ExitPlanMode is still pending, so status does not resume yet.
        assert!(injected.try_recv().is_err());
        let events = sink.0.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"]["kind"], "PermissionResolved");
        assert_eq!(events[0]["event"]["requestId"], "r_bash");
        assert_eq!(events[0]["event"]["allow"], true);

        // Now add another Bash while ExitPlanMode is removed, and switch to bypassPermissions: resumes status.
        {
            let mut lock = registry.lock();
            let s = lock.get_mut("t").unwrap();
            s.pending.remove("r_exit");
            s.pending.insert(
                "r_bash2".into(),
                PendingPermission {
                    tool_name: "Bash".into(),
                    description: String::new(),
                    input: json!({"command": "cargo test"}),
                    seq: 3,
                },
            );
        }
        assert!(registry.set_mode_live(&sink, "t", AgentKind::ClaudeCode, "bypassPermissions", false));
        assert!(matches!(sent.try_recv(), Ok(SessionCommand::SetMode(m)) if m == "bypassPermissions"));
        assert!(matches!(sent.try_recv(), Ok(SessionCommand::Permission(d)) if d.allow && d.request_id == "r_bash2"));
        assert!(matches!(
            injected.try_recv(),
            Ok(AdapterEvent::Status { status: ThreadStatus::Running, detail: Some(d) }) if d == "cargo test"
        ));
    }

    #[tokio::test]
    async fn pump_auto_approves_plan_inspection_but_prompts_exit_plan_and_edits() {
        use crate::events::EventSink;
        use crate::state::{AppPaths, AppState};

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("neuron-plan-auto-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let sink = Arc::new(Collector(Mutex::new(Vec::new())));
        let state = Arc::new(AppState::open(paths, sink.clone(), Instant::now()).unwrap());
        state
            .db
            .call(|c| {
                c.execute(
                    "INSERT INTO threads (id, agent, title, status, created_at, updated_at, cwd, permission_mode, plan_auto_approve)
                     VALUES ('tp_auto', 'claude_code', 'Plan Auto', 'thinking', 1, 1, '.', 'plan', 1)",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (inj_tx, inj_rx) = mpsc::unbounded_channel();
        state.agents.lock().insert(
            "tp_auto".into(),
            ActiveSession {
                commands: cmd_tx,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending: HashMap::new(),
                pending_seq: 0,
                inject: inj_tx,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: Some(Instant::now()),
                turn_permission_mode: None,
                idle_since: Instant::now(),
                workspace: None,
                permission_mode: "plan".into(),
                plan_auto_approve: true,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        let rt = ThreadRuntime {
            id: "tp_auto".into(),
            agent: AgentKind::ClaudeCode,
            project_id: None,
            model: None,
            cwd: Some(".".into()),
            permission_mode: "plan".into(),
            plan_auto_approve: true,
            effort: None,
            session_ref: None,
            context: None,
            title: "Plan Auto".into(),
            workspace: None,
            context_tokens: None,
            context_window: None,
            context_compacted_at: None,
        };
        let pump_handle = tokio::spawn(Arc::clone(&state.agents).pump(Arc::clone(&state), rt, ev_rx, inj_rx, 1, None));

        // 1. Bash request in Plan + plan_auto_approve → auto-approved immediately, never emitted to UI.
        ev_tx
            .send(AdapterEvent::PermissionRequest {
                request_id: "req_bash".into(),
                tool_name: "Bash".into(),
                description: "List files".into(),
                input: json!({"command": "ls"}),
                tool_use_id: None,
            })
            .unwrap();
        // 2. Edit request in Plan + plan_auto_approve → NOT auto-approved, emitted to UI.
        ev_tx
            .send(AdapterEvent::PermissionRequest {
                request_id: "req_edit".into(),
                tool_name: "Edit".into(),
                description: "Edit file".into(),
                input: json!({"file_path": "a.rs"}),
                tool_use_id: None,
            })
            .unwrap();
        // 3. ExitPlanMode → NOT auto-approved, emitted to UI.
        ev_tx
            .send(AdapterEvent::PermissionRequest {
                request_id: "req_exit".into(),
                tool_name: "ExitPlanMode".into(),
                description: "Exit plan".into(),
                input: json!({"plan": "Step 1"}),
                tool_use_id: None,
            })
            .unwrap();
        drop(ev_tx);
        pump_handle.await.unwrap();

        // Only Bash was auto-approved on stdin.
        assert!(
            matches!(cmd_rx.try_recv(), Ok(SessionCommand::Permission(d)) if d.allow && d.request_id == "req_bash")
        );
        assert!(cmd_rx.try_recv().is_err());

        // UI received PermissionRequest for Edit and ExitPlanMode, never for Bash.
        let perm_ids: Vec<String> = sink
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e["event"]["kind"] == "PermissionRequest")
            .filter_map(|e| e["event"]["requestId"].as_str().map(str::to_string))
            .collect();
        assert_eq!(perm_ids, vec!["req_edit".to_string(), "req_exit".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pump_persists_turn_permission_mode_and_exited_while_busy_marks_error() {
        use crate::db::chat::ChatItem;
        use crate::events::{AGENT_EVENT_CHANNEL, EventSink};
        use crate::state::{AppPaths, AppState};
        use std::sync::Mutex;

        struct Collector(Mutex<Vec<Value>>);
        impl EventSink for Collector {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("neuron-reg-stab-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let sink = Arc::new(Collector(Mutex::new(Vec::new())));
        let state = Arc::new(AppState::open(paths, sink.clone(), Instant::now()).unwrap());
        state
            .db
            .call(|c| {
                c.execute(
                    "INSERT INTO threads (id, agent, title, status, created_at, updated_at, cwd, permission_mode)
                     VALUES ('t_plan', 'antigravity', 'Plan', 'thinking', 1, 1, '.', 'plan')",
                    [],
                )?;
                c.execute(
                    "INSERT INTO threads (id, agent, title, status, created_at, updated_at, cwd, permission_mode)
                     VALUES ('t_crash', 'codex', 'Crash', 'starting', 1, 1, '.', 'acceptEdits')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        // 1. Plan turn persists `permission_mode = Some("plan")` in DB and emits it in TokenUsageUpdate.
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (inj_tx, inj_rx) = mpsc::unbounded_channel();
        state.agents.lock().insert(
            "t_plan".into(),
            ActiveSession {
                commands: cmd_tx,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending: HashMap::new(),
                pending_seq: 0,
                inject: inj_tx,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: Some(Instant::now()),
                turn_permission_mode: Some("plan".into()),
                idle_since: Instant::now(),
                workspace: None,
                permission_mode: "plan".into(),
                plan_auto_approve: false,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        let rt_plan = ThreadRuntime {
            id: "t_plan".into(),
            agent: AgentKind::Antigravity,
            project_id: None,
            model: None,
            cwd: Some(".".into()),
            permission_mode: "plan".into(),
            plan_auto_approve: false,
            effort: None,
            session_ref: None,
            context: None,
            title: "Plan".into(),
            workspace: None,
            context_tokens: None,
            context_window: None,
            context_compacted_at: None,
        };
        let h1 = tokio::spawn(Arc::clone(&state.agents).pump(Arc::clone(&state), rt_plan, ev_rx, inj_rx, 1, None));
        ev_tx
            .send(AdapterEvent::TurnComplete {
                usage: TokenUsage { input: 10, output: 20, cache_read: 0, cache_write: 0, cost_usd: 0.01 },
                duration_ms: Some(500),
                error: None,
            })
            .unwrap();
        drop(ev_tx);
        h1.await.unwrap();

        let history = state.db.call(|c| chat::history(c, "t_plan")).await.unwrap();
        assert!(history.iter().any(|item| matches!(
            item,
            ChatItem::Turn { permission_mode, .. } if permission_mode.as_deref() == Some("plan")
        )));
        let emitted_plan_turn = sink.0.lock().unwrap().iter().any(|e| {
            e["threadId"] == "t_plan"
                && e["event"]["kind"] == "TokenUsageUpdate"
                && e["event"]["permissionMode"] == "plan"
        });
        assert!(emitted_plan_turn);

        // 2. Exited while busy before any Status event transitions thread to Error (never stuck in Starting).
        let (cmd_tx2, _cmd_rx2) = mpsc::unbounded_channel();
        let (ev_tx2, ev_rx2) = mpsc::unbounded_channel();
        let (inj_tx2, inj_rx2) = mpsc::unbounded_channel();
        state.agents.lock().insert(
            "t_crash".into(),
            ActiveSession {
                commands: cmd_tx2,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending: HashMap::new(),
                pending_seq: 0,
                inject: inj_tx2,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: Some(Instant::now()),
                turn_permission_mode: Some("acceptEdits".into()),
                idle_since: Instant::now(),
                workspace: None,
                permission_mode: "acceptEdits".into(),
                plan_auto_approve: false,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        let rt_crash = ThreadRuntime {
            id: "t_crash".into(),
            agent: AgentKind::Codex,
            project_id: None,
            model: None,
            cwd: Some(".".into()),
            permission_mode: "acceptEdits".into(),
            plan_auto_approve: false,
            effort: None,
            session_ref: None,
            context: None,
            title: "Crash".into(),
            workspace: None,
            context_tokens: None,
            context_window: None,
            context_compacted_at: None,
        };
        let h2 = tokio::spawn(Arc::clone(&state.agents).pump(Arc::clone(&state), rt_crash, ev_rx2, inj_rx2, 1, None));
        ev_tx2.send(AdapterEvent::Exited { code: Some(1), stderr_tail: "boom".into() }).unwrap();
        drop(ev_tx2);
        h2.await.unwrap();

        let status: String = state
            .db
            .call(|c| Ok(c.query_row("SELECT status FROM threads WHERE id = 't_crash'", [], |r| r.get(0))?))
            .await
            .unwrap();
        assert_eq!(status, "error");

        // 3. pending_items returns active pending permissions sorted by arrival sequence.
        let (cmd_tx3, _cmd_rx3) = mpsc::unbounded_channel();
        let (inj_tx3, _inj_rx3) = mpsc::unbounded_channel();
        let mut pending = HashMap::new();
        pending.insert(
            "req_b".into(),
            PendingPermission {
                tool_name: "ExitPlanMode".into(),
                description: "Approve plan".into(),
                input: json!({"plan": "Steps"}),
                seq: 2,
            },
        );
        pending.insert(
            "req_a".into(),
            PendingPermission {
                tool_name: "Bash".into(),
                description: "Run cmd".into(),
                input: json!({"command": "echo hi"}),
                seq: 1,
            },
        );
        state.agents.lock().insert(
            "t_perm".into(),
            ActiveSession {
                commands: cmd_tx3,
                pid: None,
                turn_pid: None,
                subagents: SubagentTracker::default(),
                bg_tasks: HashMap::new(),
                generation: 1,
                pending,
                pending_seq: 2,
                inject: inj_tx3,
                stop_requested: false,
                shutdown_requested: false,
                stale: false,
                busy: true,
                turn_started: None,
                turn_permission_mode: None,
                idle_since: Instant::now(),
                workspace: None,
                permission_mode: "plan".into(),
                plan_auto_approve: false,
                remote_changes: Vec::new(),
                side_questions: HashMap::new(),
                task_plan: TaskPlanTracker::default(),
                mcp_token: None,
            },
        );
        let items = state.agents.pending_items("t_perm");
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0], ChatItem::Permission { id, tool_name, description, state, .. }
            if id == "req_a" && tool_name == "Bash" && description == "Run cmd" && *state == chat::PermissionState::Pending));
        assert!(matches!(&items[1], ChatItem::Permission { id, tool_name, .. }
            if id == "req_b" && tool_name == "ExitPlanMode"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pending_delta_coalesces_same_channel_and_flushes_on_switch_or_cap() {
        use crate::agents::events::DeltaChannel;

        struct CollectSink(Mutex<Vec<Value>>);
        impl EventSink for CollectSink {
            fn emit_value(&self, channel: &str, payload: Value) {
                if channel == AGENT_EVENT_CHANNEL {
                    self.0.lock().unwrap().push(payload);
                }
            }
        }

        let sink = CollectSink(Mutex::new(Vec::new()));
        let mut pending: Option<PendingDelta> = None;
        push_pending_delta(&mut pending, &sink, "t1", "m1".into(), DeltaChannel::Text, "Hel".into());
        push_pending_delta(&mut pending, &sink, "t1", "m1".into(), DeltaChannel::Text, "lo ".into());
        push_pending_delta(&mut pending, &sink, "t1", "m1".into(), DeltaChannel::Text, "world".into());
        assert!(sink.0.lock().unwrap().is_empty(), "buffered until window or flush");

        // Switching channel/message flushes previous buffer first.
        push_pending_delta(&mut pending, &sink, "t1", "m2".into(), DeltaChannel::Thinking, "hmm".into());
        assert_eq!(sink.0.lock().unwrap().len(), 1);
        flush_pending_delta(&mut pending, &sink, "t1");
        assert_eq!(sink.0.lock().unwrap().len(), 2);

        // Large payload flushes immediately without waiting.
        let big = "x".repeat(DELTA_COALESCE_MAX_BYTES);
        push_pending_delta(&mut pending, &sink, "t1", "m3".into(), DeltaChannel::Text, big.clone());
        assert!(pending.is_none());
        let events = sink.0.lock().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0]["event"]["messageId"], "m1");
        assert_eq!(events[0]["event"]["text"], "Hello world");
        assert_eq!(events[1]["event"]["messageId"], "m2");
        assert_eq!(events[1]["event"]["channel"], "thinking");
        assert_eq!(events[1]["event"]["text"], "hmm");
        assert_eq!(events[2]["event"]["messageId"], "m3");
        assert_eq!(events[2]["event"]["text"], big);
    }
}
