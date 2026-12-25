//! Inter-chat sending (`neuron_chats_send`): lets an agent post a message to another chat, start a new
//! chat, or wait for a chat's current turn to finish. Invoked via the local control channel (`control.rs`).
//!
//! Guard-rails enforced here (in the running app):
//! - Re-reads `app_settings.inter_chat`: refuses every action unless `mode == InterChatMode::Send`.
//! - Refuses self-sending, deleted targets, archived targets, and targets outside `inter_chat.scope`.
//! - Tracks delegation depth via `meta_json.interChat.depth` on user messages; refuses `depth > MAX_DEPTH` (3).
//! - Caps `send` + `start` at `MAX_SENDS_PER_TURN` (10) per `(caller_thread_id, latest_user_message_id)`.
//!
//! Paired devices: with a `device`, the same tools act on the chats of a device this one controls. The app relays
//! them ([`chats_remote`]) as the remote method `interchat`, answered by [`serve_remote`] on that device under the
//! access level it granted (`read`: list / read / search / wait, `chat`: send / start). The message is badged with
//! the sending device's name, as that device recorded it ([`InterChatOrigin::from_device`]).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agents::events::{AgentKind, ThreadStatus};
use crate::agents::summary;
use crate::app_settings::{InterChatMode, InterChatScope};
use crate::commands::threads::{NewThreadInput, create_thread_inner};
use crate::db::chat::{self, InterChatOrigin};
use crate::db::threads::{self, ThreadSummary};
use crate::error::{AppError, AppResult};
use crate::state::Shared;

/// Maximum chained inter-chat delegation depth (A -> B -> C -> D is depth 3; D -> E is refused).
pub const MAX_DEPTH: u32 = 3;
/// Maximum `send` + `start` calls allowed per caller turn.
pub const MAX_SENDS_PER_TURN: u32 = 10;
/// Default wait timeout (seconds).
pub const DEFAULT_WAIT_TIMEOUT_SEC: u64 = 120;
/// Maximum wait timeout (seconds).
pub const MAX_WAIT_TIMEOUT_SEC: u64 = 600;
/// Maximum characters returned for the target's last assistant answer (keeping the end).
pub const MAX_WAIT_ANSWER_CHARS: usize = 6_000;
/// Maximum number of chats awaited together in `wait` multi-id mode.
pub const MAX_WAIT_MULTI_IDS: usize = 10;

/// Per-caller turn counter: `caller_thread_id -> (latest_user_message_id, sends_this_turn)`.
fn quota_map() -> &'static Mutex<HashMap<String, (String, u32)>> {
    static QUOTA: OnceLock<Mutex<HashMap<String, (String, u32)>>> = OnceLock::new();
    QUOTA.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Sliding window rate limit for remote peers invoking `interchat` `send`/`start` on this host.
const REMOTE_PEER_MAX_SENDS_PER_MIN: usize = 20;

fn remote_peer_quota_map() -> &'static Mutex<HashMap<String, Vec<std::time::Instant>>> {
    static MAP: OnceLock<Mutex<HashMap<String, Vec<std::time::Instant>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn check_and_consume_remote_peer_quota(peer: &str) -> AppResult<()> {
    let now = std::time::Instant::now();
    let window = Duration::from_secs(60);
    let mut map = remote_peer_quota_map().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let timestamps = map.entry(peer.to_string()).or_default();
    timestamps.retain(|ts| now.duration_since(*ts) < window);
    if timestamps.len() >= REMOTE_PEER_MAX_SENDS_PER_MIN {
        return Err(AppError::Invalid(crate::tr!(
            "limite atteinte : trop d'envois inter-chats depuis cet appareil",
            "limit reached: too many inter-chat sends from this device"
        )));
    }
    timestamps.push(now);
    Ok(())
}

fn check_and_consume_quota(caller_thread_id: &str, turn_message_id: &str) -> AppResult<()> {
    let mut map = quota_map().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entry = map.entry(caller_thread_id.to_string()).or_insert_with(|| (turn_message_id.to_string(), 0));
    if entry.0 != turn_message_id {
        entry.0 = turn_message_id.to_string();
        entry.1 = 0;
    }
    if entry.1 >= MAX_SENDS_PER_TURN {
        return Err(AppError::Invalid(crate::tr!(
            "limite atteinte : au plus {MAX_SENDS_PER_TURN} envois ou démarrages de chats par tour",
            "limit reached: at most {MAX_SENDS_PER_TURN} chat sends or starts per turn"
        )));
    }
    entry.1 += 1;
    Ok(())
}

/// Keeps the end of `text` within `max_chars` Unicode scalar values, prefixing `[…]\n` when truncated.
pub fn cap_tail(text: &str, max_chars: usize) -> String {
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

fn display_title(title: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() { crate::tr!("Chat sans titre", "Untitled chat") } else { trimmed.to_string() }
}

fn agent_label(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::ClaudeCode => "Claude Code",
        AgentKind::Antigravity => "Antigravity",
        AgentKind::Codex => "Codex",
        AgentKind::Generic => crate::i18n::pick("CLI générique", "Generic CLI"),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsSendInput {
    #[serde(default)]
    pub caller_thread_id: Option<String>,
    #[serde(default)]
    pub caller_agent: Option<AgentKind>,
    pub thread_id: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsSendReply {
    pub thread_id: String,
    pub title: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsStartInput {
    #[serde(default)]
    pub caller_thread_id: Option<String>,
    #[serde(default)]
    pub caller_agent: Option<AgentKind>,
    pub agent: AgentKind,
    pub prompt: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, alias = "permission_mode")]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsStartReply {
    pub thread_id: String,
    pub title: String,
    pub agent: AgentKind,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsStopInput {
    #[serde(default)]
    pub caller_thread_id: Option<String>,
    pub thread_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsStopReply {
    pub thread_id: String,
    pub title: String,
    pub was_running: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsWaitInput {
    #[serde(default)]
    pub caller_thread_id: Option<String>,
    pub thread_id: String,
    #[serde(default, alias = "timeout_sec")]
    pub timeout_sec: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsWaitReply {
    pub thread_id: String,
    pub title: String,
    pub status: ThreadStatus,
    pub timed_out: bool,
    pub awaiting_approval: bool,
    pub summary: Option<String>,
    pub answer: Option<String>,
    /// Most recent error message after the last user turn when the chat errored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsWaitMultiInput {
    #[serde(default)]
    pub caller_thread_id: Option<String>,
    pub thread_ids: Vec<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default, alias = "timeout_sec")]
    pub timeout_sec: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsWaitMultiReply {
    pub mode: String,
    pub timed_out: bool,
    pub results: Vec<ChatsWaitReply>,
}

/// Validates `permissionMode` for `neuron_chats_send` `start`: only safe interactive/plan modes are allowed
/// (`bypassPermissions` and `auto`/`dontAsk` are always refused).
pub fn validate_start_permission_mode(raw: Option<&str>) -> AppResult<Option<String>> {
    let Some(mode) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    match mode {
        "plan" | "manual" | "acceptEdits" => Ok(Some(mode.to_string())),
        _ => Err(AppError::Invalid(crate::tr!(
            "permissionMode refusé : « {mode} » (autorisés : plan, manual, acceptEdits)",
            "permissionMode refused: “{mode}” (allowed: plan, manual, acceptEdits)"
        ))),
    }
}

/// Validates `effort` for `neuron_chats_send` `start`.
pub fn validate_start_effort(raw: Option<&str>) -> AppResult<Option<String>> {
    let Some(effort) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    match effort {
        "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra" => Ok(Some(effort.to_string())),
        _ => Err(AppError::Invalid(crate::tr!(
            "effort invalide : « {effort} » (attendu : minimal, low, medium, high, xhigh, max, ultra)",
            "invalid effort: “{effort}” (expected: minimal, low, medium, high, xhigh, max, ultra)"
        ))),
    }
}

fn validate_wait_mode(raw: Option<&str>) -> AppResult<&'static str> {
    match raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("all") {
        "all" => Ok("all"),
        "any" => Ok("any"),
        other => Err(AppError::Invalid(crate::tr!(
            "mode d'attente invalide : « {other} » (attendu : any ou all)",
            "invalid wait mode: “{other}” (expected: any or all)"
        ))),
    }
}

fn ensure_project_scope(
    scope: InterChatScope,
    caller: Option<&CallerInfo>,
    target_project_id: Option<&str>,
    target_id: &str,
) -> AppResult<()> {
    if scope != InterChatScope::Project {
        return Ok(());
    }
    // Fail-closed: in Project scope, a missing caller cannot reach project-scoped targets.
    let Some(c_info) = caller else {
        return Err(AppError::NotFound(crate::tr!("chat introuvable : {target_id}", "chat not found: {target_id}")));
    };
    if target_project_id != c_info.thread.project_id.as_deref() {
        return Err(AppError::NotFound(crate::tr!("chat introuvable : {target_id}", "chat not found: {target_id}")));
    }
    Ok(())
}

/// The chats of a group's participants belong to it, and a participant already is in its group.
fn refuse_group_member(caller: Option<&CallerInfo>, target: &ThreadSummary) -> AppResult<()> {
    if target.group_id.is_some() {
        return Err(AppError::NotFound(crate::tr!("chat introuvable : {}", "chat not found: {}", target.id)));
    }
    if caller.is_some_and(|c| c.thread.group_id.as_ref() == Some(&target.id)) {
        return Err(AppError::Invalid(crate::tr!(
            "c'est ton propre chat de groupe : utilise neuron_group",
            "this is your own group chat: use neuron_group"
        )));
    }
    Ok(())
}

struct CallerInfo {
    thread: ThreadSummary,
    turn_message_id: String,
    depth: u32,
}

fn require_send_mode(mode: InterChatMode) -> AppResult<()> {
    if mode != InterChatMode::Send {
        return Err(AppError::Invalid(crate::tr!(
            "l'envoi entre chats est désactivé dans les paramètres de Neuron",
            "inter-chat sending is disabled in Neuron's settings"
        )));
    }
    Ok(())
}

/// Validates caller thread (if provided) and computes the next delegation depth + turn message id.
fn load_caller(conn: &rusqlite::Connection, caller_thread_id: Option<&str>) -> AppResult<Option<CallerInfo>> {
    let Some(caller_id) = caller_thread_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let thread = threads::get(conn, caller_id)?
        .ok_or_else(|| AppError::NotFound(crate::tr!("chat appelant introuvable", "caller chat not found")))?;
    let (turn_message_id, latest_origin) = chat::latest_user_message(conn, caller_id)?.unwrap_or_default();
    let depth = latest_origin.map_or(0, |o| o.depth) + 1;
    if depth > MAX_DEPTH {
        return Err(AppError::Invalid(crate::tr!(
            "trop de délégations en chaîne (profondeur max : {MAX_DEPTH})",
            "too many chained delegations (max depth: {MAX_DEPTH})"
        )));
    }
    Ok(Some(CallerInfo { thread, turn_message_id, depth }))
}

fn build_origin(caller: Option<&CallerInfo>, caller_agent: Option<AgentKind>) -> InterChatOrigin {
    match caller {
        Some(info) => InterChatOrigin {
            // A group's participant writes for its group: that is the chat the user can open.
            from_thread_id: info.thread.group_id.clone().unwrap_or_else(|| info.thread.id.clone()),
            from_title: display_title(&info.thread.title),
            from_agent: info.thread.agent,
            depth: info.depth,
            from_device: None,
        },
        None => {
            let agent = caller_agent.unwrap_or(AgentKind::Generic);
            InterChatOrigin {
                from_thread_id: String::new(),
                from_title: agent_label(agent).to_string(),
                from_agent: agent,
                depth: 1,
                from_device: None,
            }
        }
    }
}

/// Posts `text` as a new user message into an existing chat.
pub async fn chats_send(state: &Shared, input: ChatsSendInput) -> AppResult<ChatsSendReply> {
    let text = input.text.trim().to_string();
    if text.is_empty() {
        return Err(AppError::Invalid(crate::tr!("message vide", "empty message")));
    }
    let thread_id = input.thread_id.trim().to_string();
    if thread_id.is_empty() {
        return Err(AppError::Invalid(crate::tr!("identifiant de chat manquant", "missing chat id")));
    }
    let caller_id = input.caller_thread_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if caller_id.as_deref() == Some(thread_id.as_str()) {
        return Err(AppError::Invalid(crate::tr!(
            "impossible d'envoyer un message à ce même chat",
            "cannot send a message to the caller's own chat"
        )));
    }

    let (caller, target) = {
        let caller_id = caller_id.clone();
        let tid = thread_id.clone();
        state
            .db
            .call(move |c| {
                let settings = crate::app_settings::load(c)?;
                require_send_mode(settings.inter_chat.mode)?;
                let caller = load_caller(c, caller_id.as_deref())?;
                if let Some(ref c_info) = caller
                    && !crate::memory::mcp::allows_chats_send(&settings.inter_chat, c_info.thread.agent.as_str())
                {
                    return Err(AppError::Invalid(crate::tr!(
                        "l'envoi entre chats sans confirmation est désactivé pour cet agent dans les paramètres de Neuron",
                        "auto-send between chats is disabled for this agent in Neuron's settings"
                    )));
                }
                let target = threads::get(c, &tid)?.ok_or_else(|| {
                    AppError::NotFound(crate::tr!("chat introuvable : {tid}", "chat not found: {tid}"))
                })?;
                refuse_group_member(caller.as_ref(), &target)?;
                if target.archived_at.is_some() {
                    return Err(AppError::Invalid(crate::tr!(
                        "impossible d'écrire dans un chat archivé",
                        "cannot send a message to an archived chat"
                    )));
                }
                ensure_project_scope(settings.inter_chat.scope, caller.as_ref(), target.project_id.as_deref(), &tid)?;
                Ok((caller, target))
            })
            .await?
    };

    if let Some(ref c_info) = caller {
        check_and_consume_quota(&c_info.thread.id, &c_info.turn_message_id)?;
    } else {
        check_and_consume_remote_peer_quota("local:anonymous")?;
    }

    let origin = build_origin(caller.as_ref(), input.caller_agent);
    crate::group::route_prompt(state, &thread_id, &text, Vec::new(), Some(origin)).await?;

    let title =
        if target.title.trim().is_empty() { crate::agents::registry::title_from_prompt(&text) } else { target.title };
    Ok(ChatsSendReply { thread_id, title })
}

/// Creates a new chat and sends `prompt` into it.
pub async fn chats_start(state: &Shared, input: ChatsStartInput) -> AppResult<ChatsStartReply> {
    let prompt = input.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err(AppError::Invalid(crate::tr!("prompt vide", "empty prompt")));
    }
    if !state.agents.supports(input.agent) {
        return Err(AppError::Invalid(crate::tr!("agent non pris en charge", "unsupported agent")));
    }
    let permission_mode = validate_start_permission_mode(input.permission_mode.as_deref())?;
    let effort = validate_start_effort(input.effort.as_deref())?;
    let caller_id = input.caller_thread_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let requested_project = input.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);

    let (caller, effective_project) = {
        let caller_id = caller_id.clone();
        let req_proj = requested_project.clone();
        state
            .db
            .call(move |c| {
                let settings = crate::app_settings::load(c)?;
                require_send_mode(settings.inter_chat.mode)?;
                let caller = load_caller(c, caller_id.as_deref())?;
                if let Some(ref c_info) = caller
                    && !crate::memory::mcp::allows_chats_send(&settings.inter_chat, c_info.thread.agent.as_str())
                {
                    return Err(AppError::Invalid(crate::tr!(
                        "l'envoi entre chats sans confirmation est désactivé pour cet agent dans les paramètres de Neuron",
                        "auto-send between chats is disabled for this agent in Neuron's settings"
                    )));
                }
                let effective_project = match req_proj {
                    Some(pid) => {
                        if crate::db::projects::get(c, &pid)?.is_none() {
                            return Err(AppError::NotFound(crate::tr!(
                                "projet introuvable : {pid}",
                                "project not found: {pid}"
                            )));
                        }
                        if settings.inter_chat.scope == InterChatScope::Project {
                            match caller.as_ref() {
                                Some(c_info) if c_info.thread.project_id.as_deref() == Some(pid.as_str()) => {}
                                _ => {
                                    return Err(AppError::NotFound(crate::tr!(
                                        "projet introuvable : {pid}",
                                        "project not found: {pid}"
                                    )));
                                }
                            }
                        }
                        Some(pid)
                    }
                    None => caller.as_ref().and_then(|info| info.thread.project_id.clone()),
                };
                Ok((caller, effective_project))
            })
            .await?
    };

    if let Some(ref c_info) = caller {
        check_and_consume_quota(&c_info.thread.id, &c_info.turn_message_id)?;
    } else {
        check_and_consume_remote_peer_quota("local:anonymous")?;
    }

    let created = create_thread_inner(
        state,
        NewThreadInput {
            agent: input.agent,
            cwd: None,
            model: input.model,
            effort,
            permission_mode,
            plan_auto_approve: false,
            title: input.title,
            project_id: effective_project,
            prompt: None,
            attachments: Vec::new(),
            workspace: None,
        },
    )
    .await?;

    let origin = build_origin(caller.as_ref(), input.caller_agent);
    state.agents.send_prompt(state, &created.id, &prompt, Vec::new(), Some(origin)).await?;

    let title = if created.title.trim().is_empty() {
        crate::agents::registry::title_from_prompt(&prompt)
    } else {
        created.title
    };
    Ok(ChatsStartReply { thread_id: created.id, title, agent: created.agent })
}

/// Stops an active chat under the same inter-chat guardrails as `chats_send`.
pub async fn chats_stop(state: &Shared, input: ChatsStopInput) -> AppResult<ChatsStopReply> {
    let thread_id = input.thread_id.trim().to_string();
    if thread_id.is_empty() {
        return Err(AppError::Invalid(crate::tr!("identifiant de chat manquant", "missing chat id")));
    }
    let caller_id = input.caller_thread_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if caller_id.as_deref() == Some(thread_id.as_str()) {
        return Err(AppError::Invalid(crate::tr!(
            "impossible d'arrêter ce même chat",
            "cannot stop the caller's own chat"
        )));
    }
    let target = {
        let tid = thread_id.clone();
        state
            .db
            .call(move |c| {
                let settings = crate::app_settings::load(c)?;
                require_send_mode(settings.inter_chat.mode)?;
                let caller = load_caller(c, caller_id.as_deref())?;
                if let Some(ref c_info) = caller
                    && !crate::memory::mcp::allows_chats_send(&settings.inter_chat, c_info.thread.agent.as_str())
                {
                    return Err(AppError::Invalid(crate::tr!(
                        "l'envoi entre chats sans confirmation est désactivé pour cet agent dans les paramètres de Neuron",
                        "auto-send between chats is disabled for this agent in Neuron's settings"
                    )));
                }
                let target = threads::get(c, &tid)?.ok_or_else(|| {
                    AppError::NotFound(crate::tr!("chat introuvable : {tid}", "chat not found: {tid}"))
                })?;
                refuse_group_member(caller.as_ref(), &target)?;
                if target.archived_at.is_some() {
                    return Err(AppError::Invalid(crate::tr!(
                        "impossible d'arrêter un chat archivé",
                        "cannot stop an archived chat"
                    )));
                }
                ensure_project_scope(settings.inter_chat.scope, caller.as_ref(), target.project_id.as_deref(), &tid)?;
                Ok(target)
            })
            .await?
    };

    let was_running = target.status.is_active() || state.agents.is_running(&thread_id);
    if was_running {
        crate::commands::threads::stop_thread_inner(state, thread_id.clone()).await?;
    }
    Ok(ChatsStopReply { thread_id, title: display_title(&target.title), was_running })
}

/// Waits for a chat's current turn to settle (or hit `awaiting_approval` / timeout).
pub async fn chats_wait(state: &Shared, input: ChatsWaitInput) -> AppResult<ChatsWaitReply> {
    let timeout_sec = input.timeout_sec.unwrap_or(DEFAULT_WAIT_TIMEOUT_SEC).clamp(1, MAX_WAIT_TIMEOUT_SEC);
    chats_wait_duration(state, input.caller_thread_id, input.thread_id, Duration::from_secs(timeout_sec), true).await
}

fn is_settled(status: ThreadStatus) -> bool {
    !status.is_active() || status == ThreadStatus::AwaitingApproval
}

async fn build_wait_reply(
    state: &Shared,
    thread_id: String,
    final_status: ThreadStatus,
    timed_out: bool,
    last_summary: Option<String>,
) -> AppResult<ChatsWaitReply> {
    let (title, raw_answer, raw_error) = {
        let tid = thread_id.clone();
        state
            .db
            .call(move |c| {
                let title = threads::get(c, &tid)?.map(|t| t.title).unwrap_or_default();
                let answer = threads::last_assistant_after_last_user(c, &tid)?;
                let err = if final_status == ThreadStatus::Error || answer.is_none() {
                    threads::last_error_after_last_user(c, &tid)?
                } else {
                    None
                };
                Ok((title, answer, err))
            })
            .await?
    };

    let summary_text = last_summary
        .or_else(|| raw_answer.as_deref().map(|raw| summary::turn_summary(raw).1).filter(|s| !s.trim().is_empty()));
    let answer = raw_answer.and_then(|raw| {
        let clean = summary::strip_marker(&raw);
        let trimmed = clean.trim();
        (!trimmed.is_empty()).then(|| cap_tail(trimmed, MAX_WAIT_ANSWER_CHARS))
    });
    let error = raw_error.and_then(|raw| {
        let trimmed = raw.trim();
        (!trimmed.is_empty()).then(|| cap_tail(trimmed, 2_000))
    });

    Ok(ChatsWaitReply {
        thread_id,
        title: display_title(&title),
        status: final_status,
        timed_out,
        awaiting_approval: final_status == ThreadStatus::AwaitingApproval,
        summary: summary_text,
        answer,
        error,
    })
}

/// `check_mode`: refuse unless this device's inter-chat mode is Send (local agents; a paired device's request is
/// governed by the access level it was granted instead).
async fn chats_wait_duration(
    state: &Shared,
    caller_thread_id: Option<String>,
    thread_id: String,
    timeout: Duration,
    check_mode: bool,
) -> AppResult<ChatsWaitReply> {
    let thread_id = thread_id.trim().to_string();
    if thread_id.is_empty() {
        return Err(AppError::Invalid(crate::tr!("identifiant de chat manquant", "missing chat id")));
    }

    // Subscribe BEFORE reading the thread's status from SQLite so no transition can be missed.
    let mut rx = crate::remote::hub::sender().subscribe();

    let thread = {
        let tid = thread_id.clone();
        state
            .db
            .call(move |c| {
                let settings = crate::app_settings::load(c)?;
                if check_mode {
                    require_send_mode(settings.inter_chat.mode)?;
                }
                let target = threads::get(c, &tid)?.ok_or_else(|| {
                    AppError::NotFound(crate::tr!("chat introuvable : {tid}", "chat not found: {tid}"))
                })?;
                if check_mode {
                    let caller = load_caller(c, caller_thread_id.as_deref())?;
                    ensure_project_scope(
                        settings.inter_chat.scope,
                        caller.as_ref(),
                        target.project_id.as_deref(),
                        &tid,
                    )?;
                }
                Ok(target)
            })
            .await?
    };

    let mut final_status = thread.status;
    let mut last_summary: Option<String> = None;
    let mut timed_out = false;

    if !is_settled(final_status) {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Ok(wire)) => {
                    if wire.channel != crate::events::AGENT_EVENT_CHANNEL {
                        continue;
                    }
                    if wire.payload.get("threadId").and_then(Value::as_str) != Some(thread_id.as_str()) {
                        continue;
                    }
                    let Some(ev) = wire.payload.get("event") else { continue };
                    match ev.get("kind").and_then(Value::as_str) {
                        Some("TurnSummary") => {
                            if let Some(s) =
                                ev.get("summary").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                            {
                                last_summary = Some(s.to_string());
                            }
                        }
                        Some("ThreadStatusChanged") => {
                            if let Some(st) = ev.get("status").and_then(Value::as_str).map(ThreadStatus::parse) {
                                final_status = st;
                                if is_settled(st) {
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                    let tid = thread_id.clone();
                    let current = state.db.call(move |c| threads::get(c, &tid)).await?.ok_or_else(|| {
                        AppError::NotFound(crate::tr!("chat introuvable : {thread_id}", "chat not found: {thread_id}"))
                    })?;
                    final_status = current.status;
                    if is_settled(current.status) {
                        break;
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                    break;
                }
                Err(_) => {
                    let tid = thread_id.clone();
                    if let Some(current) = state.db.call(move |c| threads::get(c, &tid)).await? {
                        final_status = current.status;
                    }
                    timed_out = !is_settled(final_status);
                    break;
                }
            }
        }
    }

    build_wait_reply(state, thread_id, final_status, timed_out, last_summary).await
}

/// Waits on multiple chats together (`mode`: `"any"` settles as soon as one finishes; `"all"` waits for all).
pub async fn chats_wait_multi(state: &Shared, input: ChatsWaitMultiInput) -> AppResult<ChatsWaitMultiReply> {
    let mode = validate_wait_mode(input.mode.as_deref())?;
    let timeout_sec = input.timeout_sec.unwrap_or(DEFAULT_WAIT_TIMEOUT_SEC).clamp(1, MAX_WAIT_TIMEOUT_SEC);
    chats_wait_multi_duration(
        state,
        input.caller_thread_id,
        input.thread_ids,
        mode,
        Duration::from_secs(timeout_sec),
        true,
    )
    .await
}

async fn chats_wait_multi_duration(
    state: &Shared,
    caller_thread_id: Option<String>,
    raw_ids: Vec<String>,
    mode: &'static str,
    timeout: Duration,
    check_mode: bool,
) -> AppResult<ChatsWaitMultiReply> {
    let mut ids: Vec<String> = Vec::new();
    for raw in raw_ids {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !ids.iter().any(|existing| existing == trimmed) {
            ids.push(trimmed.to_string());
        }
    }
    if ids.is_empty() {
        return Err(AppError::Invalid(crate::tr!("identifiants de chats manquants", "missing chat ids")));
    }
    if ids.len() > MAX_WAIT_MULTI_IDS {
        return Err(AppError::Invalid(crate::tr!(
            "trop de chats attendus simultanément (max {MAX_WAIT_MULTI_IDS})",
            "too many chats awaited together (max {MAX_WAIT_MULTI_IDS})"
        )));
    }

    // Subscribe BEFORE reading initial statuses from SQLite.
    let mut rx = crate::remote::hub::sender().subscribe();

    let mut statuses: HashMap<String, ThreadStatus> = {
        let ids_db = ids.clone();
        state
            .db
            .call(move |c| {
                let settings = crate::app_settings::load(c)?;
                if check_mode {
                    require_send_mode(settings.inter_chat.mode)?;
                }
                let caller = if check_mode { load_caller(c, caller_thread_id.as_deref())? } else { None };
                let mut map = HashMap::with_capacity(ids_db.len());
                for tid in ids_db {
                    let target = threads::get(c, &tid)?.ok_or_else(|| {
                        AppError::NotFound(crate::tr!("chat introuvable : {tid}", "chat not found: {tid}"))
                    })?;
                    if check_mode {
                        ensure_project_scope(
                            settings.inter_chat.scope,
                            caller.as_ref(),
                            target.project_id.as_deref(),
                            &tid,
                        )?;
                    }
                    map.insert(tid, target.status);
                }
                Ok(map)
            })
            .await?
    };

    let mut summaries: HashMap<String, String> = HashMap::new();
    let condition_met = |st: &HashMap<String, ThreadStatus>| -> bool {
        if mode == "any" { st.values().any(|s| is_settled(*s)) } else { st.values().all(|s| is_settled(*s)) }
    };

    if !condition_met(&statuses) {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Ok(wire)) => {
                    if wire.channel != crate::events::AGENT_EVENT_CHANNEL {
                        continue;
                    }
                    let Some(tid) = wire.payload.get("threadId").and_then(Value::as_str) else { continue };
                    if !statuses.contains_key(tid) {
                        continue;
                    }
                    let Some(ev) = wire.payload.get("event") else { continue };
                    match ev.get("kind").and_then(Value::as_str) {
                        Some("TurnSummary") => {
                            if let Some(s) =
                                ev.get("summary").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                            {
                                summaries.insert(tid.to_string(), s.to_string());
                            }
                        }
                        Some("ThreadStatusChanged") => {
                            if let Some(st) = ev.get("status").and_then(Value::as_str).map(ThreadStatus::parse) {
                                statuses.insert(tid.to_string(), st);
                                if condition_met(&statuses) {
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                    let ids_db = ids.clone();
                    let refreshed = state
                        .db
                        .call(move |c| {
                            let mut map = HashMap::new();
                            for tid in ids_db {
                                if let Some(t) = threads::get(c, &tid)? {
                                    map.insert(tid, t.status);
                                }
                            }
                            Ok(map)
                        })
                        .await?;
                    for (k, v) in refreshed {
                        statuses.insert(k, v);
                    }
                    if condition_met(&statuses) {
                        break;
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => break,
                Err(_) => {
                    let ids_db = ids.clone();
                    let refreshed = state
                        .db
                        .call(move |c| {
                            let mut map = HashMap::new();
                            for tid in ids_db {
                                if let Some(t) = threads::get(c, &tid)? {
                                    map.insert(tid, t.status);
                                }
                            }
                            Ok(map)
                        })
                        .await?;
                    for (k, v) in refreshed {
                        statuses.insert(k, v);
                    }
                    break;
                }
            }
        }
    }

    let overall_timed_out = !condition_met(&statuses);
    let mut results = Vec::with_capacity(ids.len());
    for tid in ids {
        let st = statuses.get(&tid).copied().unwrap_or(ThreadStatus::Idle);
        let item_timed_out = !is_settled(st);
        let sum = summaries.remove(&tid);
        results.push(build_wait_reply(state, tid, st, item_timed_out, sum).await?);
    }
    Ok(ChatsWaitMultiReply { mode: mode.to_string(), timed_out: overall_timed_out, results })
}

// ---------------------------------------------------------------- paired devices

/// Longest wait asked of a paired device in one request: a long `wait` is split into such slices.
const REMOTE_WAIT_SLICE_SEC: u64 = 45;
/// Timeout of one non-waiting request to a paired device.
const REMOTE_CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// `neuron_chats` / `neuron_chats_send` with a `device` (control channel method `chats_remote`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsRemoteInput {
    /// Name (case-insensitive) or id prefix of a device this one controls.
    pub device: String,
    /// `list` | `read` | `search` | `send` | `start` | `wait`.
    pub op: String,
    /// The tool's arguments (without `action` / `device`).
    #[serde(default)]
    pub args: Value,
    #[serde(default)]
    pub caller_thread_id: Option<String>,
    #[serde(default)]
    pub caller_agent: Option<AgentKind>,
}

fn unknown_op(op: &str) -> AppError {
    AppError::Invalid(crate::tr!("action inconnue : {op}", "unknown action: {op}"))
}

/// The paired device (one this device controls) named `raw`: exact name (case-insensitive) or unique id prefix.
pub fn resolve_device(hosts: &[crate::db::remote::RemoteHost], raw: &str) -> AppResult<crate::db::remote::RemoteHost> {
    let needle = raw.trim().trim_matches(['[', ']']);
    if needle.is_empty() {
        return Err(AppError::Invalid(crate::tr!("appareil manquant", "missing device")));
    }
    let lower = needle.to_lowercase();
    let by_name: Vec<_> = hosts.iter().filter(|h| h.name.to_lowercase() == lower).collect();
    if let [one] = by_name.as_slice() {
        return Ok((*one).clone());
    }
    let by_id: Vec<_> = hosts.iter().filter(|h| h.node_id.starts_with(needle)).collect();
    match (by_name.len(), by_id.as_slice()) {
        (0, [one]) => Ok((*one).clone()),
        (0, []) => Err(AppError::NotFound(crate::tr!(
            "aucun appareil appairé « {needle} » (neuron_chats action devices pour la liste)",
            "no paired device “{needle}” (neuron_chats action devices for the list)"
        ))),
        _ => Err(AppError::Invalid(crate::tr!(
            "appareil ambigu : {needle} (utilise son identifiant)",
            "ambiguous device: {needle} (use its id)"
        ))),
    }
}

/// Relays a chat tool to a paired device. Returns `{ device: <name>, reply: <the device's answer> }`.
pub async fn chats_remote(state: &Shared, input: ChatsRemoteInput) -> AppResult<Value> {
    let op = input.op.trim().to_string();
    if !matches!(
        op.as_str(),
        "list"
            | "read"
            | "search"
            | "diffs"
            | "plan"
            | "subagents"
            | "tool_output"
            | "send"
            | "start"
            | "stop"
            | "wait"
            | "wait_multi"
    ) {
        return Err(unknown_op(&op));
    }
    let delegating = matches!(op.as_str(), "send" | "start" | "stop");
    let caller_id = input.caller_thread_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let (host, caller) = {
        let op = op.clone();
        let device = input.device.clone();
        state
            .db
            .call(move |c| {
                let settings = crate::app_settings::load(c)?;
                if settings.inter_chat.mode == InterChatMode::Off {
                    return Err(AppError::Invalid(crate::tr!(
                        "accès aux autres chats désactivé dans les paramètres de Neuron",
                        "inter-chat disabled in Neuron's settings"
                    )));
                }
                if matches!(op.as_str(), "send" | "start" | "stop" | "wait" | "wait_multi") {
                    require_send_mode(settings.inter_chat.mode)?;
                }
                let host = resolve_device(&crate::db::remote::list_hosts(c)?, &device)?;
                let caller = if delegating { load_caller(c, caller_id.as_deref())? } else { None };
                if let Some(ref c_info) = caller
                    && !crate::memory::mcp::allows_chats_send(&settings.inter_chat, c_info.thread.agent.as_str())
                {
                    return Err(AppError::Invalid(crate::tr!(
                        "l'envoi entre chats sans confirmation est désactivé pour cet agent dans les paramètres de Neuron",
                        "auto-send between chats is disabled for this agent in Neuron's settings"
                    )));
                }
                Ok((host, caller))
            })
            .await?
    };
    if let Some(ref info) = caller {
        check_and_consume_quota(&info.thread.id, &info.turn_message_id)?;
    }
    let mut args = match input.args {
        Value::Object(map) => map,
        Value::Null => serde_json::Map::new(),
        _ => return Err(AppError::Invalid(crate::tr!("arguments invalides", "invalid arguments"))),
    };
    let node = state.remote.ensure(state).await?;
    let call = |args: serde_json::Map<String, Value>, origin: Option<InterChatOrigin>, timeout: Duration| {
        let node = node.clone();
        let device = host.node_id.clone();
        let op = op.clone();
        async move {
            let request = crate::remote::protocol::RpcRequest {
                method: "interchat".into(),
                args: serde_json::json!({ "op": op, "args": args, "origin": origin }),
            };
            node.call_with_timeout(&device, request, timeout).await
        }
    };

    let reply = if op == "wait" {
        let total = args
            .get("timeoutSec")
            .or_else(|| args.get("timeout_sec"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_WAIT_TIMEOUT_SEC)
            .clamp(1, MAX_WAIT_TIMEOUT_SEC);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(total);
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now()).as_secs().max(1);
            let slice = left.min(REMOTE_WAIT_SLICE_SEC);
            args.insert("timeoutSec".into(), Value::from(slice));
            let value = call(args.clone(), None, Duration::from_secs(slice + 20)).await?;
            let reply: ChatsWaitReply = serde_json::from_value(value.clone())?;
            if !reply.timed_out || left <= slice {
                break value;
            }
            // Next slices on the resolved id (the agent may have given a short one).
            args.insert("id".into(), Value::from(reply.thread_id));
        }
    } else if op == "wait_multi" {
        let total = args
            .get("timeoutSec")
            .or_else(|| args.get("timeout_sec"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_WAIT_TIMEOUT_SEC)
            .clamp(1, MAX_WAIT_TIMEOUT_SEC);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(total);
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now()).as_secs().max(1);
            let slice = left.min(REMOTE_WAIT_SLICE_SEC);
            args.insert("timeoutSec".into(), Value::from(slice));
            let value = call(args.clone(), None, Duration::from_secs(slice + 20)).await?;
            let reply: ChatsWaitMultiReply = serde_json::from_value(value.clone())?;
            if !reply.timed_out || left <= slice {
                break value;
            }
            let resolved: Vec<Value> = reply.results.into_iter().map(|r| Value::from(r.thread_id)).collect();
            args.insert("ids".into(), Value::Array(resolved));
        }
    } else {
        let origin = delegating.then(|| build_origin(caller.as_ref(), input.caller_agent));
        call(args, origin, REMOTE_CALL_TIMEOUT).await?
    };
    Ok(serde_json::json!({ "device": host.name, "reply": reply }))
}

/// Answers a paired device's `interchat` request (its access level was checked by `remote::dispatch`). `client`:
/// the device's id; `origin`: the sending chat (`send` / `start` / `stop`).
pub async fn serve_remote(
    state: &Shared,
    client: &str,
    op: &str,
    args: Value,
    origin: Option<InterChatOrigin>,
) -> AppResult<Value> {
    use crate::memory::mcp::{
        ChatScope, chats_diffs, chats_list, chats_plan, chats_read, chats_search, chats_subagents, chats_tool_output,
        resolve_project_filter, resolve_thread_id,
    };
    let str_arg = |key: &str| args.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    match op {
        "list" | "read" | "search" | "diffs" | "plan" | "subagents" | "tool_output" => {
            let op = op.to_string();
            let text = state
                .db
                .call(move |c| match op.as_str() {
                    "list" => chats_list(c, &ChatScope::All, None, &args),
                    "read" => chats_read(c, &ChatScope::All, None, &args),
                    "search" => chats_search(c, &ChatScope::All, &args),
                    "diffs" => chats_diffs(c, &ChatScope::All, &args),
                    "plan" => chats_plan(c, &ChatScope::All, &args),
                    "subagents" => chats_subagents(c, &ChatScope::All, &args),
                    _ => chats_tool_output(c, &ChatScope::All, &args),
                })
                .await?;
            Ok(serde_json::json!({ "text": text }))
        }
        "wait" => {
            let raw = str_arg("id");
            let id = state.db.call(move |c| resolve_thread_id(c, &raw, &ChatScope::All)).await?;
            let secs = args
                .get("timeoutSec")
                .or_else(|| args.get("timeout_sec"))
                .and_then(Value::as_u64)
                .unwrap_or(REMOTE_WAIT_SLICE_SEC);
            let reply =
                chats_wait_duration(state, None, id, Duration::from_secs(secs.clamp(1, REMOTE_WAIT_SLICE_SEC)), false)
                    .await?;
            Ok(serde_json::to_value(reply)?)
        }
        "wait_multi" => {
            let raw_ids: Vec<String> = args
                .get("ids")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            if raw_ids.len() > MAX_WAIT_MULTI_IDS {
                return Err(AppError::Invalid(crate::tr!(
                    "trop de chats attendus simultanément (max {MAX_WAIT_MULTI_IDS})",
                    "too many chats awaited together (max {MAX_WAIT_MULTI_IDS})"
                )));
            }
            let mode = validate_wait_mode(args.get("mode").and_then(Value::as_str))?;
            let secs = args
                .get("timeoutSec")
                .or_else(|| args.get("timeout_sec"))
                .and_then(Value::as_u64)
                .unwrap_or(REMOTE_WAIT_SLICE_SEC);
            let resolved: Vec<String> = state
                .db
                .call(move |c| {
                    let mut out = Vec::with_capacity(raw_ids.len());
                    for raw in raw_ids {
                        out.push(resolve_thread_id(c, &raw, &ChatScope::All)?);
                    }
                    Ok(out)
                })
                .await?;
            let reply = chats_wait_multi_duration(
                state,
                None,
                resolved,
                mode,
                Duration::from_secs(secs.clamp(1, REMOTE_WAIT_SLICE_SEC)),
                false,
            )
            .await?;
            Ok(serde_json::to_value(reply)?)
        }
        "send" | "start" | "stop" => {
            let mut origin = origin.ok_or_else(|| {
                AppError::Invalid(crate::tr!("origine du message manquante", "missing message origin"))
            })?;
            if origin.depth == 0 || origin.depth > MAX_DEPTH {
                return Err(AppError::Invalid(crate::tr!(
                    "profondeur de délégation invalide (1..={MAX_DEPTH})",
                    "invalid delegation depth (1..={MAX_DEPTH})"
                )));
            }
            check_and_consume_remote_peer_quota(client)?;
            // The name this device gave the sender when pairing, not the one it claims.
            let client_id = client.to_string();
            let device_name = state
                .db
                .call(move |c| {
                    Ok(crate::db::remote::list_clients(c)?
                        .into_iter()
                        .find(|cl| cl.node_id == client_id)
                        .map(|cl| cl.name))
                })
                .await?
                .unwrap_or_else(|| client.get(..10).unwrap_or(client).to_string());
            origin.from_device = Some(device_name);
            if op == "stop" {
                let raw = str_arg("id");
                let target = state
                    .db
                    .call(move |c| {
                        let id = resolve_thread_id(c, &raw, &ChatScope::All)?;
                        threads::get(c, &id)?.ok_or_else(|| {
                            AppError::NotFound(crate::tr!("chat introuvable : {id}", "chat not found: {id}"))
                        })
                    })
                    .await?;
                if target.archived_at.is_some() {
                    return Err(AppError::Invalid(crate::tr!(
                        "impossible d'arrêter un chat archivé",
                        "cannot stop an archived chat"
                    )));
                }
                let was_running = target.status.is_active() || state.agents.is_running(&target.id);
                if was_running {
                    crate::commands::threads::stop_thread_inner(state, target.id.clone()).await?;
                }
                return Ok(serde_json::to_value(ChatsStopReply {
                    thread_id: target.id,
                    title: display_title(&target.title),
                    was_running,
                })?);
            }
            if op == "send" {
                let text = str_arg("text");
                if text.is_empty() {
                    return Err(AppError::Invalid(crate::tr!("message vide", "empty message")));
                }
                let raw = str_arg("id");
                let target = state
                    .db
                    .call(move |c| {
                        let id = resolve_thread_id(c, &raw, &ChatScope::All)?;
                        threads::get(c, &id)?.ok_or_else(|| {
                            AppError::NotFound(crate::tr!("chat introuvable : {id}", "chat not found: {id}"))
                        })
                    })
                    .await?;
                if target.archived_at.is_some() {
                    return Err(AppError::Invalid(crate::tr!(
                        "impossible d'écrire dans un chat archivé",
                        "cannot send a message to an archived chat"
                    )));
                }
                crate::group::route_prompt(state, &target.id, &text, Vec::new(), Some(origin)).await?;
                let title = if target.title.trim().is_empty() {
                    crate::agents::registry::title_from_prompt(&text)
                } else {
                    target.title
                };
                return Ok(serde_json::to_value(ChatsSendReply { thread_id: target.id, title })?);
            }
            let prompt = str_arg("prompt");
            if prompt.is_empty() {
                return Err(AppError::Invalid(crate::tr!("prompt vide", "empty prompt")));
            }
            let agent: AgentKind = serde_json::from_value(args.get("agent").cloned().unwrap_or(Value::Null))
                .map_err(|_| AppError::Invalid(crate::tr!("agent inconnu", "unknown agent")))?;
            if !state.agents.supports(agent) {
                return Err(AppError::Invalid(crate::tr!("agent non pris en charge", "unsupported agent")));
            }
            let permission_mode = validate_start_permission_mode(
                args.get("permissionMode").or_else(|| args.get("permission_mode")).and_then(Value::as_str),
            )?;
            let effort = validate_start_effort(args.get("effort").and_then(Value::as_str))?;
            let project = str_arg("project");
            let project_id = if project.is_empty() {
                None
            } else {
                let raw = project.clone();
                Some(state.db.call(move |c| resolve_project_filter(c, &raw)).await?.ok_or_else(|| {
                    AppError::NotFound(crate::tr!("projet introuvable : {project}", "project not found: {project}"))
                })?)
            };
            let optional = |key: &str| Some(str_arg(key)).filter(|s| !s.is_empty());
            let created = create_thread_inner(
                state,
                NewThreadInput {
                    agent,
                    cwd: None,
                    model: optional("model"),
                    effort,
                    permission_mode,
                    plan_auto_approve: false,
                    title: optional("title"),
                    project_id,
                    prompt: None,
                    attachments: Vec::new(),
                    workspace: None,
                },
            )
            .await?;
            state.agents.send_prompt(state, &created.id, &prompt, Vec::new(), Some(origin)).await?;
            let title = if created.title.trim().is_empty() {
                crate::agents::registry::title_from_prompt(&prompt)
            } else {
                created.title
            };
            Ok(serde_json::to_value(ChatsStartReply { thread_id: created.id, title, agent: created.agent })?)
        }
        other => Err(unknown_op(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::events::{AgentEvent, AgentEventEnvelope};
    use crate::agents::summary::TurnOutcome;
    use crate::app_settings::GenericCliProfile;
    use crate::events::HeadlessSink;
    use crate::state::{AppPaths, AppState};
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn uid() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    fn temp_state(mode: InterChatMode) -> (PathBuf, Shared) {
        let dir = std::env::temp_dir().join(format!("neuron-interchat-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let state = AppState::open(paths, Arc::new(HeadlessSink), std::time::Instant::now()).unwrap();
        state
            .db
            .blocking(|c| {
                let mut st = crate::app_settings::load(c)?;
                st.inter_chat.mode = mode;
                // Nonexistent command so send_prompt never spawns a real CLI in tests.
                st.generic_clis = vec![GenericCliProfile {
                    id: "noop".into(),
                    name: "Noop".into(),
                    command: "__neuron_nonexistent_test_bin__".into(),
                    args: vec![],
                    pty: false,
                }];
                crate::app_settings::save(c, st)?;
                Ok(())
            })
            .unwrap();
        (dir, Arc::new(state))
    }

    async fn insert_thread(
        state: &Shared,
        id: &str,
        agent: &str,
        model: Option<&str>,
        title: &str,
        status: &str,
        archived_at: Option<i64>,
    ) {
        let (id, agent, model, title, status) =
            (id.to_string(), agent.to_string(), model.map(str::to_string), title.to_string(), status.to_string());
        let cwd = state.paths.data_dir.display().to_string();
        state
            .db
            .call(move |c| {
                c.execute(
                    "INSERT INTO threads (id, agent, model, title, status, created_at, updated_at, cwd, archived_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 1, 1, ?6, ?7)",
                    rusqlite::params![id, agent, model, title, status, cwd, archived_at],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn refuses_when_mode_is_not_send() {
        for mode in [InterChatMode::Off, InterChatMode::Read] {
            let (dir, state) = temp_state(mode);
            let t1 = uid();
            let t2 = uid();
            insert_thread(&state, &t1, "generic", Some("noop"), "A", "idle", None).await;
            insert_thread(&state, &t2, "generic", Some("noop"), "B", "idle", None).await;

            assert!(
                chats_send(
                    &state,
                    ChatsSendInput {
                        caller_thread_id: Some(t1.clone()),
                        caller_agent: None,
                        thread_id: t2.clone(),
                        text: "hi".into()
                    }
                )
                .await
                .is_err()
            );
            assert!(
                chats_start(
                    &state,
                    ChatsStartInput {
                        caller_thread_id: Some(t1.clone()),
                        caller_agent: None,
                        agent: AgentKind::Generic,
                        prompt: "hi".into(),
                        project_id: None,
                        title: None,
                        model: Some("noop".into()),
                        permission_mode: None,
                        effort: None,
                    }
                )
                .await
                .is_err()
            );
            assert!(
                chats_wait(&state, ChatsWaitInput { caller_thread_id: None, thread_id: t2, timeout_sec: Some(1) })
                    .await
                    .is_err()
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[tokio::test]
    async fn refuses_self_archived_and_deleted_targets() {
        let (dir, state) = temp_state(InterChatMode::Send);
        let caller = uid();
        let archived = uid();
        let deleted = uid();
        insert_thread(&state, &caller, "claude_code", None, "Caller", "idle", None).await;
        insert_thread(&state, &archived, "generic", Some("noop"), "Archived", "done", Some(100)).await;
        insert_thread(&state, &deleted, "generic", Some("noop"), "Deleted", "done", None).await;
        let del_id = deleted.clone();
        state.db.call(move |c| threads::soft_delete(c, &del_id, 200)).await.unwrap();

        let err_self = chats_send(
            &state,
            ChatsSendInput {
                caller_thread_id: Some(caller.clone()),
                caller_agent: None,
                thread_id: caller.clone(),
                text: "loop".into(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err_self, AppError::Invalid(_)), "expected self-send refused, got {err_self:?}");

        let err_arch = chats_send(
            &state,
            ChatsSendInput {
                caller_thread_id: Some(caller.clone()),
                caller_agent: None,
                thread_id: archived,
                text: "hi".into(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err_arch, AppError::Invalid(_)), "expected archived refused, got {err_arch:?}");

        let err_del = chats_send(
            &state,
            ChatsSendInput {
                caller_thread_id: Some(caller),
                caller_agent: None,
                thread_id: deleted.clone(),
                text: "hi".into(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err_del, AppError::NotFound(_)), "expected deleted not found, got {err_del:?}");

        // A non-interactive CLI agent (generic) without `auto_send_cli` cannot bypass via control channel.
        let generic_caller = uid();
        insert_thread(&state, &generic_caller, "generic", Some("noop"), "Generic", "idle", None).await;
        let err_gen = chats_send(
            &state,
            ChatsSendInput {
                caller_thread_id: Some(generic_caller),
                caller_agent: Some(AgentKind::ClaudeCode),
                thread_id: deleted,
                text: "spoof".into(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err_gen, AppError::Invalid(_)), "expected generic caller refused, got {err_gen:?}");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn refuses_depth_above_three_and_records_origin() {
        let (dir, state) = temp_state(InterChatMode::Send);
        let caller = uid();
        let target = uid();
        insert_thread(&state, &caller, "claude_code", None, "Plan", "thinking", None).await;
        insert_thread(&state, &target, "generic", Some("noop"), "Worker", "idle", None).await;

        // Caller's latest user message has depth 2 -> next depth is 3 (allowed).
        let cid = caller.clone();
        state
            .db
            .call(move |c| {
                chat::insert_message(
                    c,
                    "m-d2",
                    &cid,
                    "user",
                    "step 2",
                    Some(&json!({ "interChat": { "fromThreadId": "root", "fromTitle": "Root", "fromAgent": "codex", "depth": 2 } })),
                    10,
                )
            })
            .await
            .unwrap();

        chats_send(
            &state,
            ChatsSendInput {
                caller_thread_id: Some(caller.clone()),
                caller_agent: None,
                thread_id: target.clone(),
                text: "step 3".into(),
            },
        )
        .await
        .unwrap();

        let tid = target.clone();
        let items = state.db.call(move |c| chat::history(c, &tid)).await.unwrap();
        let origin = items
            .iter()
            .find_map(|i| match i {
                chat::ChatItem::User { from, .. } => from.clone(),
                _ => None,
            })
            .expect("origin recorded");
        assert_eq!(origin.from_thread_id, caller);
        assert_eq!(origin.from_title, "Plan");
        assert_eq!(origin.from_agent, AgentKind::ClaudeCode);
        assert_eq!(origin.depth, 3);

        // Now caller has depth 3 -> next depth is 4 (refused).
        let cid = caller.clone();
        state
            .db
            .call(move |c| {
                chat::insert_message(
                    c,
                    "m-d3",
                    &cid,
                    "user",
                    "step 3",
                    Some(&json!({ "interChat": { "fromThreadId": "root", "fromTitle": "Root", "fromAgent": "codex", "depth": 3 } })),
                    20,
                )
            })
            .await
            .unwrap();

        let err = chats_send(
            &state,
            ChatsSendInput {
                caller_thread_id: Some(caller),
                caller_agent: None,
                thread_id: target,
                text: "step 4".into(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Invalid(_)), "expected depth > 3 refused, got {err:?}");

        state.agents.shutdown_all();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn enforces_quota_ten_per_turn_and_resets_on_new_turn() {
        let (dir, state) = temp_state(InterChatMode::Send);
        let caller = uid();
        let target = uid();
        insert_thread(&state, &caller, "claude_code", None, "Lead", "thinking", None).await;
        insert_thread(&state, &target, "generic", Some("noop"), "Worker", "idle", None).await;

        let cid = caller.clone();
        state.db.call(move |c| chat::insert_message(c, "turn-1", &cid, "user", "go", None, 10)).await.unwrap();

        for i in 0..MAX_SENDS_PER_TURN {
            chats_send(
                &state,
                ChatsSendInput {
                    caller_thread_id: Some(caller.clone()),
                    caller_agent: None,
                    thread_id: target.clone(),
                    text: format!("msg {i}"),
                },
            )
            .await
            .unwrap();
        }

        // 11th send on the same turn is refused.
        let err = chats_send(
            &state,
            ChatsSendInput {
                caller_thread_id: Some(caller.clone()),
                caller_agent: None,
                thread_id: target.clone(),
                text: "msg 11".into(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Invalid(_)), "expected quota error, got {err:?}");

        // A new user message on the caller resets the per-turn quota.
        let cid = caller.clone();
        state.db.call(move |c| chat::insert_message(c, "turn-2", &cid, "user", "next turn", None, 20)).await.unwrap();
        chats_send(
            &state,
            ChatsSendInput {
                caller_thread_id: Some(caller),
                caller_agent: None,
                thread_id: target,
                text: "after reset".into(),
            },
        )
        .await
        .unwrap();

        state.agents.shutdown_all();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn wait_returns_immediately_for_idle_chat() {
        let (dir, state) = temp_state(InterChatMode::Send);
        let tid = uid();
        insert_thread(&state, &tid, "claude_code", None, "Audit", "done", None).await;
        let id = tid.clone();
        state
            .db
            .call(move |c| {
                chat::insert_message(
                    c,
                    "a1",
                    &id,
                    "assistant",
                    "Tout est bon.\n\n<!-- neuron: ok | Audit terminé -->",
                    None,
                    10,
                )
            })
            .await
            .unwrap();

        let reply =
            chats_wait(&state, ChatsWaitInput { caller_thread_id: None, thread_id: tid, timeout_sec: Some(30) })
                .await
                .unwrap();
        assert_eq!(reply.status, ThreadStatus::Done);
        assert!(!reply.timed_out);
        assert!(!reply.awaiting_approval);
        assert_eq!(reply.summary.as_deref(), Some("Audit terminé"));
        assert_eq!(reply.answer.as_deref(), Some("Tout est bon."));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn wait_returns_on_terminal_hub_event_and_captures_turn_summary() {
        let (dir, state) = temp_state(InterChatMode::Send);
        let tid = uid();
        insert_thread(&state, &tid, "claude_code", None, "Worker", "thinking", None).await;

        let st = Arc::clone(&state);
        let id = tid.clone();
        let waiter =
            tokio::spawn(async move { chats_wait_duration(&st, None, id, Duration::from_secs(5), true).await });

        // Give the waiter a moment to subscribe and read initial status.
        tokio::time::sleep(Duration::from_millis(30)).await;

        let id_db = tid.clone();
        let long_body = format!("{}END_MARKER", "x".repeat(7_000));
        let full = format!("{long_body}\n\n<!-- neuron: ok | Fini -->");
        state
            .db
            .call(move |c| {
                chat::insert_message(c, "a-final", &id_db, "assistant", &full, None, 20)?;
                threads::set_status(c, &id_db, ThreadStatus::Done, 21)
            })
            .await
            .unwrap();

        let sink = state.events.as_ref();
        crate::events::emit(
            sink,
            crate::events::AGENT_EVENT_CHANNEL,
            &AgentEventEnvelope {
                thread_id: tid.clone(),
                ts: 20,
                event: AgentEvent::TurnSummary { outcome: TurnOutcome::Success, summary: "Résumé hub".into() },
            },
        );
        crate::events::emit(
            sink,
            crate::events::AGENT_EVENT_CHANNEL,
            &AgentEventEnvelope {
                thread_id: tid.clone(),
                ts: 21,
                event: AgentEvent::ThreadStatusChanged { status: ThreadStatus::Done, detail: None },
            },
        );

        let reply = waiter.await.unwrap().unwrap();
        assert_eq!(reply.status, ThreadStatus::Done);
        assert!(!reply.timed_out);
        assert!(!reply.awaiting_approval);
        assert_eq!(reply.summary.as_deref(), Some("Résumé hub"));
        let ans = reply.answer.unwrap();
        assert!(ans.starts_with("[…]"));
        assert!(ans.ends_with("END_MARKER"));
        assert_eq!(ans.chars().count(), MAX_WAIT_ANSWER_CHARS);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn wait_returns_on_awaiting_approval() {
        let (dir, state) = temp_state(InterChatMode::Send);
        let tid = uid();
        insert_thread(&state, &tid, "claude_code", None, "NeedsApproval", "running", None).await;

        let st = Arc::clone(&state);
        let id = tid.clone();
        let waiter =
            tokio::spawn(async move { chats_wait_duration(&st, None, id, Duration::from_secs(5), true).await });

        tokio::time::sleep(Duration::from_millis(30)).await;

        crate::events::emit(
            state.events.as_ref(),
            crate::events::AGENT_EVENT_CHANNEL,
            &AgentEventEnvelope {
                thread_id: tid.clone(),
                ts: 30,
                event: AgentEvent::ThreadStatusChanged {
                    status: ThreadStatus::AwaitingApproval,
                    detail: Some("Bash".into()),
                },
            },
        );

        let reply = waiter.await.unwrap().unwrap();
        assert_eq!(reply.status, ThreadStatus::AwaitingApproval);
        assert!(reply.awaiting_approval);
        assert!(!reply.timed_out);

        let _ = std::fs::remove_dir_all(dir);
    }

    fn host(node_id: &str, name: &str) -> crate::db::remote::RemoteHost {
        crate::db::remote::RemoteHost {
            node_id: node_id.into(),
            name: name.into(),
            created_at: 1,
            last_seen: None,
            connected: false,
            path: None,
        }
    }

    #[test]
    fn resolves_paired_devices_by_name_or_id() {
        let hosts = vec![host("78bcd3cfcb11", "server-debian"), host("78aa000000", "Laptop"), host("ffee11", "laptop")];
        assert_eq!(resolve_device(&hosts, "Server-Debian").unwrap().node_id, "78bcd3cfcb11");
        assert_eq!(resolve_device(&hosts, "78bc").unwrap().name, "server-debian");
        assert_eq!(resolve_device(&hosts, "[78bcd3cfcb]").unwrap().name, "server-debian");
        // Two devices with the same name (case aside), or an id prefix shared by two: ambiguous.
        assert!(matches!(resolve_device(&hosts, "laptop"), Err(AppError::Invalid(_))));
        assert!(matches!(resolve_device(&hosts, "78"), Err(AppError::Invalid(_))));
        assert!(matches!(resolve_device(&hosts, "nas"), Err(AppError::NotFound(_))));
        assert!(matches!(resolve_device(&hosts, " "), Err(AppError::Invalid(_))));
    }

    fn origin(depth: u32) -> InterChatOrigin {
        InterChatOrigin {
            from_thread_id: "pilot-thread".into(),
            from_title: "Lead".into(),
            from_agent: AgentKind::ClaudeCode,
            depth,
            from_device: Some("claimed name".into()),
        }
    }

    #[tokio::test]
    async fn serves_a_paired_device_regardless_of_the_local_inter_chat_mode() {
        // The host's own agents can't reach other chats (Off): a paired device's request is governed by its level.
        let (dir, state) = temp_state(InterChatMode::Off);
        let target = uid();
        insert_thread(&state, &target, "generic", Some("noop"), "Worker", "done", None).await;
        let id = target.clone();
        state
            .db
            .call(move |c| {
                crate::db::remote::upsert_client(
                    c,
                    "pilot-node-id",
                    "PC-Kevin",
                    crate::db::remote::AccessLevel::Chat,
                    crate::remote::protocol::DeviceKind::Desktop,
                    1,
                )?;
                chat::insert_message(
                    c,
                    "a1",
                    &id,
                    "assistant",
                    "Specs : 8 cœurs.

<!-- neuron: ok | Specs -->",
                    None,
                    5,
                )
            })
            .await
            .unwrap();

        let listed = serve_remote(&state, "pilot-node-id", "list", json!({}), None).await.unwrap();
        let text = listed["text"].as_str().unwrap();
        assert!(text.contains("Worker") && text.contains(&target[..8]), "{text}");

        let read = serve_remote(&state, "pilot-node-id", "read", json!({ "id": &target[..8] }), None).await.unwrap();
        assert!(read["text"].as_str().unwrap().contains("8 cœurs"));

        let waited =
            serve_remote(&state, "pilot-node-id", "wait", json!({ "id": &target[..8], "timeoutSec": 1 }), None)
                .await
                .unwrap();
        let waited: ChatsWaitReply = serde_json::from_value(waited).unwrap();
        assert_eq!(waited.thread_id, target);
        assert_eq!(waited.summary.as_deref(), Some("Specs"));
        assert!(!waited.timed_out);

        // A message posted from the device: badged with the name this host recorded, not the claimed one.
        let sent = serve_remote(
            &state,
            "pilot-node-id",
            "send",
            json!({ "id": &target[..8], "text": "Donne tes specs" }),
            Some(origin(1)),
        )
        .await
        .unwrap();
        assert_eq!(sent["threadId"], json!(target));
        let tid = target.clone();
        let items = state.db.call(move |c| chat::history(c, &tid)).await.unwrap();
        let from = items
            .iter()
            .find_map(|i| match i {
                chat::ChatItem::User { from, .. } => from.clone(),
                _ => None,
            })
            .expect("origin recorded");
        assert_eq!(from.from_device.as_deref(), Some("PC-Kevin"));
        assert_eq!(from.from_title, "Lead");
        assert_eq!(from.depth, 1);

        // Missing origin, chain too deep, unknown action.
        let no_origin = serve_remote(&state, "pilot-node-id", "send", json!({ "id": target, "text": "x" }), None).await;
        assert!(matches!(no_origin, Err(AppError::Invalid(_))));
        let deep = serve_remote(
            &state,
            "pilot-node-id",
            "send",
            json!({ "id": target, "text": "x" }),
            Some(origin(MAX_DEPTH + 1)),
        )
        .await;
        assert!(matches!(deep, Err(AppError::Invalid(_))));
        assert!(serve_remote(&state, "pilot-node-id", "delete", json!({}), None).await.is_err());

        state.agents.shutdown_all();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn relay_checks_the_local_settings_and_the_device_before_calling_it() {
        let (dir, state) = temp_state(InterChatMode::Read);
        let input = |op: &str, device: &str| ChatsRemoteInput {
            device: device.into(),
            op: op.into(),
            args: json!({}),
            caller_thread_id: None,
            caller_agent: None,
        };
        // Read mode: no send / start / wait, even on another device.
        for op in ["send", "start", "wait"] {
            assert!(matches!(chats_remote(&state, input(op, "server")).await, Err(AppError::Invalid(_))), "{op}");
        }
        // Unknown device, unknown action.
        assert!(matches!(chats_remote(&state, input("list", "server")).await, Err(AppError::NotFound(_))));
        assert!(matches!(chats_remote(&state, input("purge", "server")).await, Err(AppError::Invalid(_))));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn start_validates_permission_mode_and_effort_and_stop_enforces_guardrails() {
        let (dir, state) = temp_state(InterChatMode::Send);
        let caller = uid();
        let target = uid();
        insert_thread(&state, &caller, "claude_code", None, "Lead", "thinking", None).await;
        insert_thread(&state, &target, "generic", Some("noop"), "Worker", "running", None).await;

        // `bypassPermissions` and unknown efforts are strictly refused.
        assert!(validate_start_permission_mode(Some("bypassPermissions")).is_err());
        assert!(validate_start_permission_mode(Some("auto")).is_err());
        assert_eq!(validate_start_permission_mode(Some("plan")).unwrap().as_deref(), Some("plan"));
        assert_eq!(validate_start_permission_mode(Some("acceptEdits")).unwrap().as_deref(), Some("acceptEdits"));
        assert!(validate_start_effort(Some("turbo")).is_err());
        assert_eq!(validate_start_effort(Some("high")).unwrap().as_deref(), Some("high"));

        // `stop` refuses self-stop, succeeds on another chat.
        assert!(
            chats_stop(&state, ChatsStopInput { caller_thread_id: Some(caller.clone()), thread_id: caller.clone() })
                .await
                .is_err()
        );
        let stopped =
            chats_stop(&state, ChatsStopInput { caller_thread_id: Some(caller.clone()), thread_id: target.clone() })
                .await
                .unwrap();
        assert_eq!(stopped.thread_id, target);
        assert!(stopped.was_running);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn wait_ignores_stale_answer_returns_error_and_supports_multi_any_all() {
        let (dir, state) = temp_state(InterChatMode::Send);
        let t1 = uid();
        let t2 = uid();
        insert_thread(&state, &t1, "claude_code", None, "Errored", "error", None).await;
        insert_thread(&state, &t2, "codex", None, "Running", "thinking", None).await;

        let id1 = t1.clone();
        state
            .db
            .call(move |c| {
                chat::insert_message(c, "u1", &id1, "user", "tour 1", None, 1)?;
                chat::insert_message(c, "a1", &id1, "assistant", "STALE_ANSWER", None, 2)?;
                chat::insert_message(c, "u2", &id1, "user", "tour 2", None, 3)?;
                chat::insert_message(c, "e2", &id1, "error", "CLI crashed", None, 4)
            })
            .await
            .unwrap();

        let single =
            chats_wait(&state, ChatsWaitInput { caller_thread_id: None, thread_id: t1.clone(), timeout_sec: Some(1) })
                .await
                .unwrap();
        assert_eq!(single.answer, None, "stale assistant answer from earlier turn must not be returned");
        assert_eq!(single.error.as_deref(), Some("CLI crashed"));

        // Multi-wait `any` settles immediately because t1 is already settled even while t2 is running.
        let any = chats_wait_multi(
            &state,
            ChatsWaitMultiInput {
                caller_thread_id: None,
                thread_ids: vec![t1.clone(), t2.clone()],
                mode: Some("any".into()),
                timeout_sec: Some(2),
            },
        )
        .await
        .unwrap();
        assert!(!any.timed_out);
        assert_eq!(any.results.len(), 2);
        assert!(!any.results[0].timed_out);
        assert!(any.results[1].timed_out);

        let _ = std::fs::remove_dir_all(dir);
    }
}
