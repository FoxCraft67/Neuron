//! Thread summaries for the Live Dock, the palette and recent activity.

use rusqlite::{Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::agents::events::{AgentKind, PlanTask, ThreadStatus};
use crate::error::{AppError, AppResult};

/// Soft-deleted threads stay restorable for this long before background purge removes them.
pub const DELETE_RETENTION_MS: i64 = 30_000;

/// Remote device whose files and terminal a chat operates on (when different from the AI host).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkspaceTarget {
    pub device_id: String,
    pub device_name: String,
    pub cwd: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub os: Option<String>,
}

/// Runtime metadata for a cross-device workspace chat (includes the optional reverse-channel grant id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRuntime {
    pub target: WorkspaceTarget,
    pub grant_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadSummary {
    pub id: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub title: String,
    pub status: ThreadStatus,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    #[ts(type = "number | null")]
    pub ended_at: Option<i64>,
    #[ts(type = "number | null")]
    pub pinned_at: Option<i64>,
    #[ts(type = "number | null")]
    pub archived_at: Option<i64>,
    /// input + output tokens consumed by this thread.
    #[ts(type = "number")]
    pub tokens: i64,
    pub cost_usd: f64,
    /// Working directory of the agent process.
    pub cwd: Option<String>,
    pub permission_mode: String,
    /// When `permission_mode == "plan"`, auto-approve non-interactive inspection tools (e.g. Bash, MCP).
    #[serde(default)]
    pub plan_auto_approve: bool,
    /// Reasoning effort (None = CLI default).
    pub effort: Option<String>,
    /// A project context was injected when the chat was created.
    pub has_context: bool,
    /// Remote workspace target when this chat's AI acts on another paired device.
    #[serde(default)]
    pub workspace: Option<WorkspaceTarget>,
    /// Context tokens of the last request in this chat (None before the first answer).
    #[serde(default)]
    #[ts(type = "number | null")]
    pub context_tokens: Option<i64>,
    /// Model context window size in tokens (None when unknown, e.g. Antigravity).
    #[serde(default)]
    #[ts(type = "number | null")]
    pub context_window: Option<i64>,
    /// Observed automatic compaction threshold (% of window) for this chat's model, when known.
    #[serde(default)]
    pub context_compact_percent: Option<u8>,
    /// Unix ms of the last context compaction in this chat, when one happened.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub context_compacted_at: Option<i64>,
    /// Latest live task plan / steps reported by the agent for this chat.
    #[serde(default)]
    pub task_plan: Vec<PlanTask>,
    /// Set on a participant of a group chat (hidden from every list): the group's id.
    #[serde(default)]
    pub group_id: Option<String>,
    /// Set on a group chat: several agents in one conversation.
    #[serde(default)]
    pub group: Option<crate::db::groups::GroupState>,
}

const SELECT: &str = "SELECT t.id, t.project_id, p.name, t.agent, t.model, t.title, t.status,
            t.created_at, t.updated_at, t.ended_at, t.pinned_at, t.archived_at,
            COALESCE(u.tokens, 0), COALESCE(u.cost, 0.0), t.cwd, t.permission_mode, t.effort, t.context IS NOT NULL,
            t.workspace_device, t.workspace_device_name, t.workspace_cwd, t.workspace_project_id,
            t.workspace_project_name, t.workspace_os, t.context_tokens, t.context_window, t.context_compacted_at,
            t.task_plan_json, t.plan_auto_approve, t.group_id
     FROM threads t
     LEFT JOIN projects p ON p.id = t.project_id
     LEFT JOIN (SELECT thread_id, SUM(input_tokens + output_tokens) AS tokens, SUM(cost_usd) AS cost
                FROM token_usage WHERE thread_id IS NOT NULL GROUP BY thread_id) u ON u.thread_id = t.id";

fn workspace_from_cols(
    device_id: Option<String>,
    device_name: Option<String>,
    cwd: Option<String>,
    project_id: Option<String>,
    project_name: Option<String>,
    os: Option<String>,
) -> Option<WorkspaceTarget> {
    let device_id = device_id.filter(|s| !s.is_empty())?;
    let cwd = cwd.filter(|s| !s.is_empty())?;
    Some(WorkspaceTarget { device_id, device_name: device_name.unwrap_or_default(), cwd, project_id, project_name, os })
}

fn from_row(row: &Row<'_>) -> rusqlite::Result<ThreadSummary> {
    let workspace =
        workspace_from_cols(row.get(18)?, row.get(19)?, row.get(20)?, row.get(21)?, row.get(22)?, row.get(23)?);
    let task_plan: Vec<PlanTask> =
        row.get::<_, Option<String>>(27)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    Ok(ThreadSummary {
        id: row.get(0)?,
        project_id: row.get(1)?,
        project_name: row.get(2)?,
        agent: row.get(3)?,
        model: row.get(4)?,
        title: row.get(5)?,
        status: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
        ended_at: row.get(9)?,
        pinned_at: row.get(10)?,
        archived_at: row.get(11)?,
        tokens: row.get(12)?,
        cost_usd: row.get(13)?,
        cwd: row.get(14)?,
        permission_mode: row.get(15)?,
        plan_auto_approve: row.get::<_, i64>(28)? != 0,
        effort: row.get(16)?,
        has_context: row.get(17)?,
        workspace,
        context_tokens: row.get(24)?,
        context_window: row.get(25)?,
        context_compact_percent: None,
        context_compacted_at: row.get(26)?,
        task_plan,
        group_id: row.get(29)?,
        group: None,
    })
}

/// Fill `context_window` (fallback for Antigravity, whose CLI doesn't report it) and
/// `context_compact_percent` (observed per-model thresholds in `settings`) on thread summaries,
/// and drop implausible cumulative `context_tokens` left in SQLite by older builds.
fn attach_context_meta(conn: &Connection, threads: &mut [ThreadSummary]) {
    if threads.is_empty() {
        return;
    }
    if let Err(err) = crate::db::groups::attach(conn, threads) {
        tracing::warn!(%err, "group chats not read");
    }
    let compact_map = crate::db::settings::auto_compact_percents(conn).unwrap_or_default();
    for t in threads {
        if let Some(model) = t.model.as_deref() {
            if t.context_window.is_none() && t.agent == AgentKind::Antigravity {
                t.context_window = crate::pricing::context_window_of(model);
            }
            if !compact_map.is_empty() {
                t.context_compact_percent = compact_map.get(model).copied();
            }
        }
        if let (Some(used), Some(win)) = (t.context_tokens, t.context_window)
            && !crate::pricing::is_plausible_context_tokens(used, win)
        {
            t.context_tokens = None;
        }
    }
}

/// Fields needed to (re)start a session.
#[derive(Debug, Clone)]
pub struct ThreadRuntime {
    pub id: String,
    pub agent: AgentKind,
    pub project_id: Option<String>,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub permission_mode: String,
    pub plan_auto_approve: bool,
    pub effort: Option<String>,
    pub session_ref: Option<String>,
    /// Frozen project context (markdown) injected into this chat.
    pub context: Option<String>,
    pub title: String,
    pub workspace: Option<WorkspaceRuntime>,
    pub context_tokens: Option<i64>,
    pub context_window: Option<i64>,
    pub context_compacted_at: Option<i64>,
}

pub struct NewThread<'a> {
    pub id: &'a str,
    pub agent: AgentKind,
    pub project_id: Option<&'a str>,
    pub model: Option<&'a str>,
    pub title: &'a str,
    pub cwd: &'a str,
    pub permission_mode: &'a str,
    pub plan_auto_approve: bool,
    pub effort: Option<&'a str>,
    pub context: Option<&'a crate::context::ContextBundle>,
    pub workspace: Option<&'a WorkspaceRuntime>,
    /// Group chat this thread is a (hidden) participant of.
    pub group_id: Option<&'a str>,
    pub now: i64,
}

pub fn create(conn: &Connection, t: &NewThread<'_>) -> AppResult<()> {
    let ws = t.workspace;
    let title_source = if t.title.trim().is_empty() { "prompt" } else { "user" };
    conn.execute(
        "INSERT INTO threads (id, project_id, agent, model, title, title_source, status, created_at, updated_at, cwd,
                              permission_mode, plan_auto_approve, effort, context, context_sources, workspace_device,
                              workspace_device_name, workspace_cwd, workspace_project_id, workspace_project_name,
                              workspace_grant_id, workspace_os, group_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'idle', ?7, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
        rusqlite::params![
            t.id,
            t.project_id,
            t.agent,
            t.model,
            t.title,
            title_source,
            t.now,
            t.cwd,
            t.permission_mode,
            i64::from(t.permission_mode == "plan" && t.plan_auto_approve),
            t.effort,
            t.context.map(|c| c.markdown.as_str()),
            t.context.map(|c| serde_json::to_string(&c.sources)).transpose()?,
            ws.map(|w| w.target.device_id.as_str()),
            ws.map(|w| w.target.device_name.as_str()),
            ws.map(|w| w.target.cwd.as_str()),
            ws.and_then(|w| w.target.project_id.as_deref()),
            ws.and_then(|w| w.target.project_name.as_deref()),
            ws.and_then(|w| w.grant_id.as_deref()),
            ws.and_then(|w| w.target.os.as_deref()),
            t.group_id,
        ],
    )?;
    Ok(())
}

pub fn runtime(conn: &Connection, id: &str) -> AppResult<Option<ThreadRuntime>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, agent, project_id, model, cwd, permission_mode, session_ref, title, effort, context,
                workspace_device, workspace_device_name, workspace_cwd, workspace_project_id, workspace_project_name,
                workspace_grant_id, workspace_os, context_tokens, context_window, context_compacted_at,
                plan_auto_approve
         FROM threads WHERE id = ?1 AND deleted_at IS NULL",
    )?;
    Ok(stmt
        .query_row([id], |r| {
            let grant_id: Option<String> = r.get(15)?;
            let workspace = workspace_from_cols(r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?, r.get(14)?, r.get(16)?)
                .map(|target| WorkspaceRuntime { target, grant_id });
            Ok(ThreadRuntime {
                id: r.get(0)?,
                agent: r.get(1)?,
                project_id: r.get(2)?,
                model: r.get(3)?,
                cwd: r.get(4)?,
                permission_mode: r.get(5)?,
                plan_auto_approve: r.get::<_, i64>(20)? != 0,
                session_ref: r.get(6)?,
                title: r.get(7)?,
                effort: r.get(8)?,
                context: r.get(9)?,
                workspace,
                context_tokens: r.get(17)?,
                context_window: r.get(18)?,
                context_compacted_at: r.get(19)?,
            })
        })
        .optional()?)
}

/// The context injected into a chat, if any.
pub fn context(conn: &Connection, id: &str) -> AppResult<Option<crate::context::ContextBundle>> {
    let row: Option<(Option<String>, Option<String>)> = conn
        .query_row("SELECT context, context_sources FROM threads WHERE id = ?1 AND deleted_at IS NULL", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    Ok(row.and_then(|(markdown, sources)| {
        Some(crate::context::ContextBundle {
            markdown: markdown?,
            sources: sources.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
        })
    }))
}

/// Number of user messages already stored for a chat.
pub fn user_message_count(conn: &Connection, id: &str) -> AppResult<i64> {
    Ok(conn.query_row("SELECT COUNT(*) FROM messages WHERE thread_id = ?1 AND role = 'user'", [id], |r| r.get(0))?)
}

pub fn set_status(conn: &Connection, id: &str, status: ThreadStatus, now: i64) -> AppResult<()> {
    let ended = (!status.is_active()).then_some(now);
    conn.execute(
        "UPDATE threads SET status = ?2, updated_at = ?3, ended_at = ?4 WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, status, now, ended],
    )?;
    Ok(())
}

pub fn set_session(conn: &Connection, id: &str, session_ref: &str, model: Option<&str>) -> AppResult<()> {
    conn.execute(
        "UPDATE threads SET session_ref = ?2, model = COALESCE(model, ?3) WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, session_ref, model],
    )?;
    Ok(())
}

/// Drops a stale `session_ref` (e.g. when a resumed CLI session no longer exists on disk) so the next turn starts fresh.
pub fn clear_session(conn: &Connection, id: &str) -> AppResult<()> {
    conn.execute("UPDATE threads SET session_ref = NULL WHERE id = ?1 AND deleted_at IS NULL", [id])?;
    Ok(())
}

/// Persist the latest context window usage (and optional compaction timestamp) for a chat.
pub fn set_context_usage(
    conn: &Connection,
    id: &str,
    tokens: Option<i64>,
    window: Option<i64>,
    compacted_at: Option<i64>,
) -> AppResult<()> {
    conn.execute(
        "UPDATE threads
         SET context_tokens = COALESCE(?2, context_tokens),
             context_window = COALESCE(?3, context_window),
             context_compacted_at = COALESCE(?4, context_compacted_at)
         WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, tokens, window, compacted_at],
    )?;
    Ok(())
}

pub fn set_title_if_empty(conn: &Connection, id: &str, title: &str) -> AppResult<()> {
    conn.execute(
        "UPDATE threads SET title = ?2 WHERE id = ?1 AND title = '' AND deleted_at IS NULL",
        rusqlite::params![id, title],
    )?;
    Ok(())
}

/// Set the thread's title from the agent's first answer, only if the title still comes from the prompt.
pub fn set_agent_title(conn: &Connection, id: &str, title: &str) -> AppResult<bool> {
    let n = conn.execute(
        "UPDATE threads SET title = ?2, title_source = 'agent'
         WHERE id = ?1 AND title_source = 'prompt' AND deleted_at IS NULL",
        rusqlite::params![id, title],
    )?;
    Ok(n > 0)
}

/// Change model / effort / permission mode (applied when the session (re)starts).
/// Mode switched by the agent itself (no restart).
pub fn set_permission_mode(conn: &Connection, id: &str, mode: &str, plan_auto_approve: bool) -> AppResult<()> {
    conn.execute(
        "UPDATE threads SET permission_mode = ?2, plan_auto_approve = ?3 WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, mode, i64::from(mode == "plan" && plan_auto_approve)],
    )?;
    Ok(())
}

/// Persists the chat's live task plan as JSON (`NULL` when empty).
pub fn set_task_plan(conn: &Connection, id: &str, tasks: &[PlanTask]) -> AppResult<()> {
    let json = if tasks.is_empty() { None } else { Some(serde_json::to_string(tasks)?) };
    conn.execute(
        "UPDATE threads SET task_plan_json = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, json],
    )?;
    Ok(())
}

/// Loads the persisted task plan for a chat (empty when none or invalid JSON).
pub fn get_task_plan(conn: &Connection, id: &str) -> AppResult<Vec<PlanTask>> {
    let raw: Option<String> = conn
        .query_row("SELECT task_plan_json FROM threads WHERE id = ?1 AND deleted_at IS NULL", [id], |r| r.get(0))
        .optional()?
        .flatten();
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

pub fn update_settings(
    conn: &Connection,
    id: &str,
    model: Option<&str>,
    effort: Option<&str>,
    permission_mode: &str,
    plan_auto_approve: bool,
) -> AppResult<()> {
    let n = conn.execute(
        "UPDATE threads SET model = ?2, effort = ?3, permission_mode = ?4, plan_auto_approve = ?5 WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, model, effort, permission_mode, i64::from(permission_mode == "plan" && plan_auto_approve)],
    )?;
    if n == 0 {
        return Err(AppError::NotFound(format!("chat {id}")));
    }
    Ok(())
}

pub fn rename(conn: &Connection, id: &str, title: &str) -> AppResult<()> {
    conn.execute(
        "UPDATE threads SET title = ?2, title_source = 'user' WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, title],
    )?;
    Ok(())
}

pub fn set_pinned(conn: &Connection, id: &str, pinned_at: Option<i64>) -> AppResult<()> {
    let n = conn.execute(
        "UPDATE threads SET pinned_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, pinned_at],
    )?;
    if n == 0 {
        return Err(AppError::NotFound(format!("chat {id}")));
    }
    Ok(())
}

pub fn set_archived(conn: &Connection, id: &str, archived_at: Option<i64>) -> AppResult<()> {
    let n = conn.execute(
        "UPDATE threads SET archived_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, archived_at],
    )?;
    if n == 0 {
        return Err(AppError::NotFound(format!("chat {id}")));
    }
    Ok(())
}

/// Reassign a thread to another project (or detach it when `project_id` is `None`).
/// Only `threads.project_id` changes; the frozen context and working directory stay as they are.
pub fn move_to_project(conn: &Connection, id: &str, project_id: Option<&str>) -> AppResult<()> {
    if let Some(pid) = project_id {
        let exists = conn.query_row("SELECT 1 FROM projects WHERE id = ?1", [pid], |_| Ok(())).optional()?.is_some();
        if !exists {
            return Err(AppError::NotFound(crate::tr!("projet {pid}", "project {pid}")));
        }
    }
    let n = conn.execute(
        "UPDATE threads SET project_id = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, project_id],
    )?;
    if n == 0 {
        return Err(AppError::NotFound(format!("chat {id}")));
    }
    Ok(())
}

/// Mark a thread as deleted (hidden from all queries; restorable until [`purge_deleted`] removes it).
/// Any active status is cancelled and dangling running tools are closed since its agent has been shut down.
pub fn soft_delete(conn: &Connection, id: &str, now: i64) -> AppResult<()> {
    crate::db::chat::close_dangling_tools(conn, id, now)?;
    crate::db::chat::close_background_tools(conn, id, now)?;
    crate::db::subagents::close_running_for_thread(conn, id, crate::agents::events::SubagentStatus::Failed, now)?;
    let sql = format!(
        "UPDATE threads
         SET deleted_at = ?2,
             status = CASE WHEN status IN ({active}) THEN 'cancelled' ELSE status END,
             ended_at = CASE WHEN status IN ({active}) THEN COALESCE(ended_at, ?2) ELSE ended_at END
         WHERE id = ?1 AND deleted_at IS NULL",
        active = ThreadStatus::active_sql_list()
    );
    conn.execute(&sql, rusqlite::params![id, now])?;
    Ok(())
}

/// Undo a soft deletion. Fails with [`AppError::NotFound`] if the thread was already purged.
pub fn restore(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("UPDATE threads SET deleted_at = NULL WHERE id = ?1", [id])?;
    if n == 0 {
        return Err(AppError::NotFound(crate::tr!(
            "ce chat a déjà été définitivement supprimé",
            "this chat has already been permanently deleted"
        )));
    }
    Ok(())
}

/// Permanently remove a thread (cascades to messages / tool_calls; token_usage keeps rows with thread_id = NULL).
pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    conn.execute("DELETE FROM threads WHERE id = ?1", [id])?;
    Ok(())
}

/// Permanently delete every soft-deleted thread whose `deleted_at` is at or before `cutoff` (Unix ms).
pub fn purge_deleted(conn: &Connection, cutoff: i64) -> AppResult<usize> {
    let ids: Vec<String> = {
        let mut stmt =
            conn.prepare_cached("SELECT id FROM threads WHERE deleted_at IS NOT NULL AND deleted_at <= ?1")?;
        let rows = stmt.query_map([cutoff], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for id in &ids {
        delete(conn, id)?;
    }
    Ok(ids.len())
}

/// At startup no agent process is alive: threads left "active" by a previous run become idle.
pub fn reset_stale_active(conn: &Connection, now: i64) -> AppResult<usize> {
    let sql = format!(
        "UPDATE threads SET status = 'idle', updated_at = ?1, ended_at = ?1 WHERE deleted_at IS NULL AND status IN ({})",
        ThreadStatus::active_sql_list()
    );
    let n = conn.execute(&sql, [now])?;
    let interrupted = crate::i18n::pick("Interrompu (Neuron fermé)", "Interrupted (Neuron closed)");
    conn.execute(
        "UPDATE tool_calls SET status = 'error', ended_at = ?1, output = COALESCE(output, ?2)
         WHERE status = 'running'",
        rusqlite::params![now, interrupted],
    )?;
    conn.execute("UPDATE tool_calls SET status = 'cancelled', ended_at = ?1 WHERE status = 'background'", [now])?;
    crate::db::subagents::reset_stale_running(conn, now)?;
    Ok(n)
}

pub fn list_recent(conn: &Connection, limit: u32) -> AppResult<Vec<ThreadSummary>> {
    let mut stmt = conn.prepare_cached(&format!(
        "{SELECT} WHERE t.deleted_at IS NULL AND t.group_id IS NULL ORDER BY t.updated_at DESC LIMIT ?1"
    ))?;
    let rows = stmt.query_map([limit], from_row)?;
    let mut threads: Vec<ThreadSummary> = rows.collect::<Result<_, _>>()?;
    attach_context_meta(conn, &mut threads);
    Ok(threads)
}

pub fn list_active(conn: &Connection) -> AppResult<Vec<ThreadSummary>> {
    let sql = format!(
        "{SELECT} WHERE t.deleted_at IS NULL AND t.group_id IS NULL AND t.status IN ({}) ORDER BY t.updated_at DESC",
        ThreadStatus::active_sql_list()
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map([], from_row)?;
    let mut threads: Vec<ThreadSummary> = rows.collect::<Result<_, _>>()?;
    attach_context_meta(conn, &mut threads);
    Ok(threads)
}

const SELECT_ONE: &str = "SELECT t.id, t.project_id, p.name, t.agent, t.model, t.title, t.status,
            t.created_at, t.updated_at, t.ended_at, t.pinned_at, t.archived_at,
            COALESCE((SELECT SUM(input_tokens + output_tokens) FROM token_usage WHERE thread_id = t.id), 0),
            COALESCE((SELECT SUM(cost_usd) FROM token_usage WHERE thread_id = t.id), 0.0),
            t.cwd, t.permission_mode, t.effort, t.context IS NOT NULL,
            t.workspace_device, t.workspace_device_name, t.workspace_cwd, t.workspace_project_id,
            t.workspace_project_name, t.workspace_os, t.context_tokens, t.context_window, t.context_compacted_at,
            t.task_plan_json, t.plan_auto_approve, t.group_id
     FROM threads t
     LEFT JOIN projects p ON p.id = t.project_id";

pub fn get(conn: &Connection, id: &str) -> AppResult<Option<ThreadSummary>> {
    let mut stmt = conn.prepare_cached(&format!("{SELECT_ONE} WHERE t.id = ?1 AND t.deleted_at IS NULL"))?;
    let mut thread = stmt.query_row([id], from_row).optional()?;
    if let Some(t) = thread.as_mut() {
        attach_context_meta(conn, std::slice::from_mut(t));
    }
    Ok(thread)
}

/// Filter options for [`list_filtered`].
#[derive(Debug, Clone)]
pub struct ThreadFilter {
    pub project_id: Option<String>,
    pub only_without_project: bool,
    pub agent: Option<AgentKind>,
    pub status: Option<ThreadStatus>,
    pub title_query: Option<String>,
    pub include_archived: bool,
    pub limit: u32,
}

impl Default for ThreadFilter {
    fn default() -> Self {
        Self {
            project_id: None,
            only_without_project: false,
            agent: None,
            status: None,
            title_query: None,
            include_archived: false,
            limit: 20,
        }
    }
}

/// Filtered list of threads (deleted always excluded, archived excluded unless requested, newest first, capped at 50).
pub fn list_filtered(conn: &Connection, filter: &ThreadFilter) -> AppResult<Vec<ThreadSummary>> {
    if filter.limit == 0 {
        return Ok(Vec::new());
    }
    let cap = filter.limit.min(50);
    let mut sql = format!("{SELECT} WHERE t.deleted_at IS NULL AND t.group_id IS NULL");
    let mut params: Vec<rusqlite::types::Value> = Vec::new();
    if !filter.include_archived {
        sql.push_str(" AND t.archived_at IS NULL");
    }
    if filter.only_without_project {
        sql.push_str(" AND t.project_id IS NULL");
    } else if let Some(ref pid) = filter.project_id {
        params.push(rusqlite::types::Value::Text(pid.clone()));
        sql.push_str(&format!(" AND t.project_id = ?{}", params.len()));
    }
    if let Some(agent) = filter.agent {
        params.push(rusqlite::types::Value::Text(agent.as_str().to_string()));
        sql.push_str(&format!(" AND t.agent = ?{}", params.len()));
    }
    if let Some(status) = filter.status {
        params.push(rusqlite::types::Value::Text(status.as_str().to_string()));
        sql.push_str(&format!(" AND t.status = ?{}", params.len()));
    }
    let needle = filter.title_query.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
    // Push ASCII title filtering into SQL so `LIMIT` always bounds rows fetched; keep Rust filter for Unicode case.
    if let Some(ref q) = needle {
        if q.is_ascii() {
            let escaped = q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            params.push(rusqlite::types::Value::Text(format!("%{escaped}%")));
            sql.push_str(&format!(" AND LOWER(t.title) LIKE ?{} ESCAPE '\\'", params.len()));
        }
    }
    sql.push_str(" ORDER BY t.updated_at DESC");

    if needle.as_ref().is_none_or(|q| q.is_ascii()) {
        params.push(rusqlite::types::Value::Integer(i64::from(cap)));
        sql.push_str(&format!(" LIMIT ?{}", params.len()));
    }

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params), from_row)?;
    let mut threads: Vec<ThreadSummary> = rows.collect::<Result<_, _>>()?;
    if let Some(needle) = needle.filter(|q| !q.is_ascii()) {
        threads.retain(|t| t.title.to_lowercase().contains(&needle));
        threads.truncate(cap as usize);
    }
    attach_context_meta(conn, &mut threads);
    Ok(threads)
}

/// Content of the most recent non-empty assistant message in a thread, if any.
pub fn last_assistant_text(conn: &Connection, thread_id: &str) -> AppResult<Option<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT m.content FROM messages m
         JOIN threads t ON t.id = m.thread_id
         WHERE m.thread_id = ?1 AND t.deleted_at IS NULL AND m.role = 'assistant' AND TRIM(m.content) != ''
         ORDER BY m.seq DESC LIMIT 1",
    )?;
    Ok(stmt.query_row([thread_id], |r| r.get(0)).optional()?)
}

/// Most recent non-empty assistant message strictly after the thread's latest user message (or any assistant message
/// if the thread has no user messages yet). Prevents `wait` from returning a stale answer from an earlier turn.
pub fn last_assistant_after_last_user(conn: &Connection, thread_id: &str) -> AppResult<Option<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT m.content FROM messages m
         JOIN threads t ON t.id = m.thread_id
         WHERE m.thread_id = ?1
           AND t.deleted_at IS NULL
           AND m.role = 'assistant'
           AND TRIM(m.content) != ''
           AND m.seq > COALESCE((SELECT MAX(seq) FROM messages WHERE thread_id = ?1 AND role = 'user'), 0)
         ORDER BY m.seq DESC LIMIT 1",
    )?;
    Ok(stmt.query_row([thread_id], |r| r.get(0)).optional()?)
}

/// Most recent non-empty error message strictly after the thread's latest user message, if any.
pub fn last_error_after_last_user(conn: &Connection, thread_id: &str) -> AppResult<Option<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT m.content FROM messages m
         JOIN threads t ON t.id = m.thread_id
         WHERE m.thread_id = ?1
           AND t.deleted_at IS NULL
           AND m.role = 'error'
           AND TRIM(m.content) != ''
           AND m.seq > COALESCE((SELECT MAX(seq) FROM messages WHERE thread_id = ?1 AND role = 'user'), 0)
         ORDER BY m.seq DESC LIMIT 1",
    )?;
    Ok(stmt.query_row([thread_id], |r| r.get(0)).optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[tokio::test]
    async fn summaries_join_project_and_tokens() {
        let db = Db::open_in_memory().unwrap();
        db.call(|conn| {
            conn.execute_batch(
                "INSERT INTO projects (id, name, path, created_at) VALUES ('p1', 'Neuron', '/n', 0);
                 INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at)
                   VALUES ('t1', 'p1', 'claude_code', 'Refactor', 'editing', 1, 5),
                          ('t2', NULL, 'codex', 'Tests', 'done', 1, 9);
                 INSERT INTO token_usage (thread_id, agent, input_tokens, output_tokens, cost_usd, ts)
                   VALUES ('t1', 'claude_code', 100, 20, 0.1, 1), ('t1', 'claude_code', 5, 5, 0.1, 2);",
            )?;
            let recent = list_recent(conn, 10)?;
            assert_eq!(recent.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["t2", "t1"]);

            let active = list_active(conn)?;
            assert_eq!(active.len(), 1);
            let t1 = &active[0];
            assert_eq!(t1.project_name.as_deref(), Some("Neuron"));
            assert_eq!(t1.status, ThreadStatus::Editing);
            assert_eq!(t1.tokens, 130);

            assert!(get(conn, "missing")?.is_none());
            assert_eq!(get(conn, "t2")?.unwrap().agent, AgentKind::Codex);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn delete_drops_history_but_keeps_usage() {
        let db = Db::open_in_memory().unwrap();
        db.call(|conn| {
            conn.execute_batch(
                "INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at)
                   VALUES ('t1', NULL, 'claude_code', 'Old', 'done', 1, 5);
                 INSERT INTO messages (id, thread_id, seq, role, content, created_at) VALUES ('m1', 't1', 1, 'user', 'hi', 1);
                 INSERT INTO tool_calls (id, thread_id, name, started_at) VALUES ('c1', 't1', 'Bash', 1);
                 INSERT INTO token_usage (thread_id, agent, input_tokens, output_tokens, cost_usd, ts)
                   VALUES ('t1', 'claude_code', 100, 20, 0.1, 1);",
            )?;
            delete(conn, "t1")?;
            assert!(get(conn, "t1")?.is_none());
            let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0));
            assert_eq!(count("SELECT COUNT(*) FROM messages")?, 0);
            assert_eq!(count("SELECT COUNT(*) FROM tool_calls")?, 0);
            // The dashboard keeps what the chat cost.
            assert_eq!(count("SELECT COUNT(*) FROM token_usage WHERE thread_id IS NULL")?, 1);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn pin_archive_and_move_preserve_context_and_cwd() {
        let db = Db::open_in_memory().unwrap();
        db.call(|conn| {
            conn.execute_batch(
                "INSERT INTO projects (id, name, path, created_at) VALUES
                   ('p1', 'Alpha', '/alpha', 1),
                   ('p2', 'Beta', '/beta', 2);
                 INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at, cwd, context, context_sources)
                   VALUES ('t1', 'p1', 'claude_code', 'Chat', 'done', 10, 20, '/alpha', '# frozen', '[]');",
            )?;

            // Pin & archive expose timestamps without hiding archived chats from list_recent.
            set_pinned(conn, "t1", Some(100))?;
            set_archived(conn, "t1", Some(200))?;
            let t = get(conn, "t1")?.unwrap();
            assert_eq!((t.pinned_at, t.archived_at), (Some(100), Some(200)));
            assert_eq!(list_recent(conn, 10)?.len(), 1, "archived chats stay listed");

            set_pinned(conn, "t1", None)?;
            set_archived(conn, "t1", None)?;
            let t = get(conn, "t1")?.unwrap();
            assert_eq!((t.pinned_at, t.archived_at), (None, None));

            // Move changes only project_id; cwd and frozen context stay untouched.
            move_to_project(conn, "t1", Some("p2"))?;
            let t = get(conn, "t1")?.unwrap();
            assert_eq!(t.project_id.as_deref(), Some("p2"));
            assert_eq!(t.project_name.as_deref(), Some("Beta"));
            assert_eq!(t.cwd.as_deref(), Some("/alpha"));
            assert_eq!(context(conn, "t1")?.map(|c| c.markdown).as_deref(), Some("# frozen"));

            // Detaching from any project works too.
            move_to_project(conn, "t1", None)?;
            assert_eq!(get(conn, "t1")?.unwrap().project_id, None);
            assert_eq!(get(conn, "t1")?.unwrap().cwd.as_deref(), Some("/alpha"));

            // Missing project or missing thread returns NotFound.
            assert!(matches!(move_to_project(conn, "t1", Some("missing")), Err(AppError::NotFound(_))));
            assert!(matches!(set_pinned(conn, "missing", Some(1)), Err(AppError::NotFound(_))));
            assert!(matches!(set_archived(conn, "missing", Some(1)), Err(AppError::NotFound(_))));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn soft_delete_restore_and_purge_after_30s() {
        let db = Db::open_in_memory().unwrap();
        db.call(|conn| {
            conn.execute_batch(
                "INSERT INTO projects (id, name, path, created_at) VALUES ('p1', 'Neuron', '/n', 1);
                 INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at) VALUES
                   ('t1', 'p1', 'claude_code', 'Active chat', 'thinking', 10, 50),
                   ('t2', 'p1', 'codex', 'Other chat', 'done', 10, 60);
                 INSERT INTO messages (id, thread_id, seq, role, content, created_at)
                   VALUES ('m1', 't1', 1, 'user', 'bonjour', 11);
                 INSERT INTO tool_calls (id, thread_id, name, status, started_at)
                   VALUES ('c1', 't1', 'Bash', 'running', 12);
                 INSERT INTO token_usage (thread_id, agent, input_tokens, output_tokens, cost_usd, ts)
                   VALUES ('t1', 'claude_code', 50, 10, 0.05, 13);",
            )?;

            // Soft delete hides the thread from lists, lookups, runtime, history and project counts.
            soft_delete(conn, "t1", 1_000)?;
            assert!(get(conn, "t1")?.is_none());
            assert!(runtime(conn, "t1")?.is_none());
            assert!(list_active(conn)?.is_empty());
            assert_eq!(list_recent(conn, 10)?.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["t2"]);
            assert!(crate::db::chat::history(conn, "t1")?.is_empty());
            let proj = crate::db::projects::get(conn, "p1")?.unwrap();
            assert_eq!((proj.thread_count, proj.active_count), (1, 0));

            // Restore makes it visible again with its history, and active status was cleanly cancelled.
            restore(conn, "t1")?;
            let restored = get(conn, "t1")?.unwrap();
            assert_eq!(restored.status, ThreadStatus::Cancelled);
            assert_eq!(restored.updated_at, 50);
            assert_eq!(crate::db::chat::history(conn, "t1")?.len(), 2);
            let proj = crate::db::projects::get(conn, "p1")?.unwrap();
            assert_eq!((proj.thread_count, proj.active_count), (2, 0));

            // Soft delete again and test purge threshold (30 s).
            soft_delete(conn, "t1", 10_000)?;
            assert_eq!(purge_deleted(conn, 10_000 + DELETE_RETENTION_MS - 1 - DELETE_RETENTION_MS)?, 0);
            assert_eq!(purge_deleted(conn, 9_999)?, 0, "deleted at 10_000 is newer than cutoff 9_999");
            assert_eq!(purge_deleted(conn, 10_000)?, 1, "deleted at 10_000 is purged once 30 s elapsed");

            // After purge, messages & tool_calls are gone, usage row kept with NULL thread_id, restore errors.
            let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0));
            assert_eq!(count("SELECT COUNT(*) FROM threads WHERE id = 't1'")?, 0);
            assert_eq!(count("SELECT COUNT(*) FROM messages WHERE thread_id = 't1'")?, 0);
            assert_eq!(count("SELECT COUNT(*) FROM tool_calls WHERE thread_id = 't1'")?, 0);
            assert_eq!(count("SELECT COUNT(*) FROM token_usage WHERE thread_id IS NULL")?, 1);
            assert!(matches!(restore(conn, "t1"), Err(AppError::NotFound(_))));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn title_source_tracks_prompt_agent_and_user() {
        let db = Db::open_in_memory().unwrap();
        db.call(|conn| {
            let source_of = |id: &str| -> rusqlite::Result<String> {
                conn.query_row("SELECT title_source FROM threads WHERE id = ?1", [id], |r| r.get(0))
            };

            // Empty title at creation starts as 'prompt'; set_agent_title succeeds once and refuses a second time.
            create(
                conn,
                &NewThread {
                    id: "t1",
                    agent: AgentKind::ClaudeCode,
                    project_id: None,
                    model: None,
                    title: "",
                    cwd: ".",
                    permission_mode: "manual",
                    plan_auto_approve: false,
                    effort: None,
                    context: None,
                    workspace: None,
                    group_id: None,
                    now: 1,
                },
            )?;
            set_title_if_empty(conn, "t1", "Prompt title")?;
            assert_eq!(source_of("t1")?, "prompt");
            assert!(set_agent_title(conn, "t1", "Agent title")?);
            assert_eq!(get(conn, "t1")?.unwrap().title, "Agent title");
            assert_eq!(source_of("t1")?, "agent");
            assert!(!set_agent_title(conn, "t1", "Second agent title")?);
            assert_eq!(get(conn, "t1")?.unwrap().title, "Agent title");

            // Manual rename marks the title as 'user', blocking any agent auto-title.
            create(
                conn,
                &NewThread {
                    id: "t2",
                    agent: AgentKind::Codex,
                    project_id: None,
                    model: None,
                    title: "",
                    cwd: ".",
                    permission_mode: "manual",
                    plan_auto_approve: false,
                    effort: None,
                    context: None,
                    workspace: None,
                    group_id: None,
                    now: 2,
                },
            )?;
            rename(conn, "t2", "User title")?;
            assert_eq!(source_of("t2")?, "user");
            assert!(!set_agent_title(conn, "t2", "Agent override")?);
            assert_eq!(get(conn, "t2")?.unwrap().title, "User title");

            // Explicit non-empty title at creation starts as 'user'.
            create(
                conn,
                &NewThread {
                    id: "t3",
                    agent: AgentKind::Antigravity,
                    project_id: None,
                    model: None,
                    title: "Explicit title",
                    cwd: ".",
                    permission_mode: "manual",
                    plan_auto_approve: false,
                    effort: None,
                    context: None,
                    workspace: None,
                    group_id: None,
                    now: 3,
                },
            )?;
            assert_eq!(source_of("t3")?, "user");
            assert!(!set_agent_title(conn, "t3", "Agent override")?);
            assert_eq!(get(conn, "t3")?.unwrap().title, "Explicit title");
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn list_filtered_and_last_assistant_text() {
        let db = Db::open_in_memory().unwrap();
        db.call(|conn| {
            conn.execute_batch(
                "INSERT INTO projects (id, name, path, created_at) VALUES
                   ('p1', 'Neuron', '/n', 1),
                   ('p2', 'Other', '/o', 2);
                 INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at, archived_at, deleted_at) VALUES
                   ('t1', 'p1', 'claude_code', 'Édition du menu', 'done', 1, 50, NULL, NULL),
                   ('t2', 'p2', 'codex', 'Deploy script', 'error', 1, 40, NULL, NULL),
                   ('t3', NULL, 'antigravity', 'Libre', 'done', 1, 60, NULL, NULL),
                   ('t4', 'p1', 'claude_code', 'Archivé', 'done', 1, 70, 100, NULL),
                   ('t5', 'p1', 'claude_code', 'Supprimé', 'done', 1, 80, NULL, 200);
                 INSERT INTO messages (id, thread_id, seq, role, content, created_at) VALUES
                   ('m1', 't1', 1, 'user', 'salut', 1),
                   ('m2', 't1', 2, 'assistant', 'première réponse', 2),
                   ('m3', 't1', 3, 'assistant', 'dernière réponse', 3),
                   ('m4', 't5', 1, 'assistant', 'caché', 4);",
            )?;

            // Default excludes deleted and archived, newest first.
            let ids = |items: Vec<ThreadSummary>| items.into_iter().map(|t| t.id).collect::<Vec<_>>();
            assert_eq!(ids(list_filtered(conn, &ThreadFilter::default())?), ["t3", "t1", "t2"]);
            assert_eq!(
                ids(list_filtered(conn, &ThreadFilter { include_archived: true, ..Default::default() })?),
                ["t4", "t3", "t1", "t2"]
            );
            assert_eq!(
                ids(list_filtered(conn, &ThreadFilter { project_id: Some("p1".into()), ..Default::default() })?),
                ["t1"]
            );
            assert_eq!(
                ids(list_filtered(conn, &ThreadFilter { only_without_project: true, ..Default::default() })?),
                ["t3"]
            );
            assert_eq!(
                ids(list_filtered(conn, &ThreadFilter { agent: Some(AgentKind::Codex), ..Default::default() })?),
                ["t2"]
            );
            assert_eq!(
                ids(list_filtered(conn, &ThreadFilter { status: Some(ThreadStatus::Error), ..Default::default() })?),
                ["t2"]
            );
            assert_eq!(
                ids(list_filtered(conn, &ThreadFilter { title_query: Some("édition".into()), ..Default::default() })?),
                ["t1"]
            );
            assert_eq!(ids(list_filtered(conn, &ThreadFilter { limit: 1, ..Default::default() })?), ["t3"]);

            assert_eq!(last_assistant_text(conn, "t1")?.as_deref(), Some("dernière réponse"));
            assert_eq!(last_assistant_text(conn, "t2")?, None);
            assert_eq!(last_assistant_text(conn, "t5")?, None, "deleted thread excluded");
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn task_plan_roundtrip_on_thread_summary() {
        use crate::agents::events::PlanTaskStatus;

        let db = Db::open_in_memory().unwrap();
        db.call(|conn| {
            conn.execute(
                "INSERT INTO threads (id, agent, title, status, created_at, updated_at)
                 VALUES ('t1', 'claude_code', 'Steps', 'running', 1, 2)",
                [],
            )?;
            assert!(get(conn, "t1")?.unwrap().task_plan.is_empty());
            assert!(get_task_plan(conn, "t1")?.is_empty());

            let plan = vec![
                PlanTask {
                    id: "1".into(),
                    title: "Write a.txt".into(),
                    active_label: Some("Writing a.txt".into()),
                    status: PlanTaskStatus::Completed,
                    started_at: Some(100),
                    ended_at: Some(350),
                },
                PlanTask {
                    id: "2".into(),
                    title: "Write b.txt".into(),
                    active_label: Some("Writing b.txt".into()),
                    status: PlanTaskStatus::InProgress,
                    started_at: Some(400),
                    ended_at: None,
                },
            ];
            set_task_plan(conn, "t1", &plan)?;
            assert_eq!(get_task_plan(conn, "t1")?, plan);
            assert_eq!(get(conn, "t1")?.unwrap().task_plan, plan);

            set_task_plan(conn, "t1", &[])?;
            assert!(get(conn, "t1")?.unwrap().task_plan.is_empty());
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn antigravity_threads_get_fallback_context_window() {
        let db = Db::open_in_memory().unwrap();
        db.call(|conn| {
            conn.execute(
                "INSERT INTO threads (id, agent, model, title, status, created_at, updated_at, context_tokens, context_window)
                 VALUES ('t-gem', 'antigravity', 'gemini-4-neon-high', 'Gem', 'done', 1, 2, 12000, NULL),
                        ('t-custom', 'antigravity', 'gemini-4-neon-high', 'Custom', 'done', 1, 3, 12000, 500000),
                        ('t-claude', 'claude_code', 'claude-opus-5-5', 'Claude', 'done', 1, 4, 12000, NULL),
                        ('t-high', 'antigravity', 'gemini-4-neon-high', 'High', 'done', 1, 5, 950000, NULL),
                        ('t-corrupt-1', 'antigravity', 'gemini-4-neon-high', 'Corrupt1', 'done', 1, 6, 1400000, NULL),
                        ('t-corrupt-2', 'antigravity', 'gemini-4-neon-high', 'Corrupt2', 'done', 1, 7, 100000000, 1048576)",
                [],
            )?;
            assert_eq!(get(conn, "t-gem")?.unwrap().context_window, Some(1_048_576));
            assert_eq!(get(conn, "t-custom")?.unwrap().context_window, Some(500_000));
            assert_eq!(get(conn, "t-claude")?.unwrap().context_window, None);
            assert_eq!(get(conn, "t-high")?.unwrap().context_tokens, Some(950_000));
            assert_eq!(get(conn, "t-corrupt-1")?.unwrap().context_tokens, None);
            assert_eq!(get(conn, "t-corrupt-2")?.unwrap().context_tokens, None);
            let recent = list_recent(conn, 10)?;
            assert_eq!(recent.iter().find(|t| t.id == "t-gem").unwrap().context_window, Some(1_048_576));
            assert_eq!(recent.iter().find(|t| t.id == "t-corrupt-1").unwrap().context_tokens, None);
            Ok(())
        })
        .await
        .unwrap();
    }
}
