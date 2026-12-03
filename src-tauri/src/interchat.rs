//! Inter-chat sending (`neuron_chats_send`): lets an agent post a message to another chat, start a new
//! chat, or wait for a chat's current turn to finish. Invoked via the local control channel (`control.rs`).
//!
//! Guard-rails enforced here (in the running app):
//! - Re-reads `app_settings.inter_chat`: refuses every action unless `mode == InterChatMode::Send`.
//! - Refuses self-sending, deleted targets, archived targets, and targets outside `inter_chat.scope`.
//! - Tracks delegation depth via `meta_json.interChat.depth` on user messages; refuses `depth > MAX_DEPTH` (3).
//! - Caps `send` + `start` at `MAX_SENDS_PER_TURN` (10) per `(caller_thread_id, latest_user_message_id)`.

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

/// Per-caller turn counter: `caller_thread_id -> (latest_user_message_id, sends_this_turn)`.
fn quota_map() -> &'static Mutex<HashMap<String, (String, u32)>> {
    static QUOTA: OnceLock<Mutex<HashMap<String, (String, u32)>>> = OnceLock::new();
    QUOTA.get_or_init(|| Mutex::new(HashMap::new()))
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
pub struct ChatsWaitInput {
    pub thread_id: String,
    #[serde(default)]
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
            from_thread_id: info.thread.id.clone(),
            from_title: display_title(&info.thread.title),
            from_agent: info.thread.agent,
            depth: info.depth,
        },
        None => {
            let agent = caller_agent.unwrap_or(AgentKind::Generic);
            InterChatOrigin {
                from_thread_id: String::new(),
                from_title: agent_label(agent).to_string(),
                from_agent: agent,
                depth: 1,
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
                let target = threads::get(c, &tid)?.ok_or_else(|| {
                    AppError::NotFound(crate::tr!("chat introuvable : {tid}", "chat not found: {tid}"))
                })?;
                if target.archived_at.is_some() {
                    return Err(AppError::Invalid(crate::tr!(
                        "impossible d'écrire dans un chat archivé",
                        "cannot send a message to an archived chat"
                    )));
                }
                if settings.inter_chat.scope == InterChatScope::Project {
                    if let Some(ref c_info) = caller {
                        if target.project_id != c_info.thread.project_id {
                            return Err(AppError::NotFound(crate::tr!(
                                "chat introuvable : {tid}",
                                "chat not found: {tid}"
                            )));
                        }
                    }
                }
                Ok((caller, target))
            })
            .await?
    };

    if let Some(ref c_info) = caller {
        check_and_consume_quota(&c_info.thread.id, &c_info.turn_message_id)?;
    }

    let origin = build_origin(caller.as_ref(), input.caller_agent);
    state.agents.send_prompt(state, &thread_id, &text, Vec::new(), Some(origin)).await?;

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
                let effective_project = match req_proj {
                    Some(pid) => {
                        if crate::db::projects::get(c, &pid)?.is_none() {
                            return Err(AppError::NotFound(crate::tr!(
                                "projet introuvable : {pid}",
                                "project not found: {pid}"
                            )));
                        }
                        if settings.inter_chat.scope == InterChatScope::Project {
                            if let Some(ref c_info) = caller {
                                if c_info.thread.project_id.as_deref() != Some(pid.as_str()) {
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
    }

    let created = create_thread_inner(
        state,
        NewThreadInput {
            agent: input.agent,
            cwd: None,
            model: input.model,
            effort: None,
            permission_mode: None,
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

/// Waits for a chat's current turn to settle (or hit `awaiting_approval` / timeout).
pub async fn chats_wait(state: &Shared, input: ChatsWaitInput) -> AppResult<ChatsWaitReply> {
    let timeout_sec = input.timeout_sec.unwrap_or(DEFAULT_WAIT_TIMEOUT_SEC).clamp(1, MAX_WAIT_TIMEOUT_SEC);
    chats_wait_duration(state, input.thread_id, Duration::from_secs(timeout_sec)).await
}

async fn chats_wait_duration(state: &Shared, thread_id: String, timeout: Duration) -> AppResult<ChatsWaitReply> {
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
                require_send_mode(settings.inter_chat.mode)?;
                threads::get(c, &tid)?
                    .ok_or_else(|| AppError::NotFound(crate::tr!("chat introuvable : {tid}", "chat not found: {tid}")))
            })
            .await?
    };

    let mut final_status = thread.status;
    let mut last_summary: Option<String> = None;
    let mut timed_out = false;

    if final_status.is_active() && final_status != ThreadStatus::AwaitingApproval {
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
                                if !st.is_active() || st == ThreadStatus::AwaitingApproval {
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
                    if !current.status.is_active() || current.status == ThreadStatus::AwaitingApproval {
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
                    timed_out = final_status.is_active() && final_status != ThreadStatus::AwaitingApproval;
                    break;
                }
            }
        }
    }

    let (title, raw_answer) = {
        let tid = thread_id.clone();
        state
            .db
            .call(move |c| {
                let title = threads::get(c, &tid)?.map(|t| t.title).unwrap_or_default();
                let answer = threads::last_assistant_text(c, &tid)?;
                Ok((title, answer))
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

    Ok(ChatsWaitReply {
        thread_id,
        title: display_title(&title),
        status: final_status,
        timed_out,
        awaiting_approval: final_status == ThreadStatus::AwaitingApproval,
        summary: summary_text,
        answer,
    })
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
                    }
                )
                .await
                .is_err()
            );
            assert!(chats_wait(&state, ChatsWaitInput { thread_id: t2, timeout_sec: Some(1) }).await.is_err());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[tokio::test]
    async fn refuses_self_archived_and_deleted_targets() {
        let (dir, state) = temp_state(InterChatMode::Send);
        let caller = uid();
        let archived = uid();
        let deleted = uid();
        insert_thread(&state, &caller, "generic", Some("noop"), "Caller", "idle", None).await;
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
                thread_id: deleted,
                text: "hi".into(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err_del, AppError::NotFound(_)), "expected deleted not found, got {err_del:?}");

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

        let reply = chats_wait(&state, ChatsWaitInput { thread_id: tid, timeout_sec: Some(30) }).await.unwrap();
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
        let waiter = tokio::spawn(async move { chats_wait_duration(&st, id, Duration::from_secs(5)).await });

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
        let waiter = tokio::spawn(async move { chats_wait_duration(&st, id, Duration::from_secs(5)).await });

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
}
