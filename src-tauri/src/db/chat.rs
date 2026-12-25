//! Chat timeline persistence. Messages and tool calls share a per-thread `seq` so the timeline can be
//! rebuilt in order; the same [`ChatItem`] shape is used for history and for live updates on the frontend.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::agents::events::{AgentKind, TokenUsage};
use crate::error::AppResult;

/// Origin of a user message posted from another Neuron chat (`neuron_chats_send`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InterChatOrigin {
    pub from_thread_id: String,
    pub from_title: String,
    pub from_agent: AgentKind,
    pub depth: u32,
    /// Name of the paired device the sending chat runs on (`None`: this device). Its `from_thread_id` is then a chat
    /// of that device, not one of this device's chats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from_device: Option<String>,
}

/// One full-text search match inside a chat message (`messages_fts`).
///
/// Matched terms in [`Self::snippet`] are wrapped between `\u{2}` (start) and `\u{3}` (end) so the UI can
/// highlight them cleanly without colliding with Markdown or code; truncation uses `…`.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MessageHit {
    pub thread_id: String,
    pub thread_title: String,
    pub project_id: Option<String>,
    pub agent: AgentKind,
    pub message_id: String,
    pub role: String,
    /// Excerpt around the match; matched terms are wrapped between `\u{2}` and `\u{3}` (`…` for truncation).
    pub snippet: String,
    #[ts(type = "number")]
    pub ts: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ToolStatus {
    Running,
    Background,
    Ok,
    Error,
    Denied,
    Cancelled,
}

impl ToolStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolStatus::Running => "running",
            ToolStatus::Background => "background",
            ToolStatus::Ok => "ok",
            ToolStatus::Error => "error",
            ToolStatus::Denied => "denied",
            ToolStatus::Cancelled => "cancelled",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "background" => ToolStatus::Background,
            "ok" => ToolStatus::Ok,
            "error" => ToolStatus::Error,
            "denied" => ToolStatus::Denied,
            "cancelled" => ToolStatus::Cancelled,
            _ => ToolStatus::Running,
        }
    }
}

/// One entry of a thread timeline.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[ts(export)]
pub enum ChatItem {
    User {
        id: String,
        text: String,
        #[ts(type = "number")]
        ts: i64,
        attachments: Vec<crate::attachments::Attachment>,
        from: Option<InterChatOrigin>,
    },
    Text {
        id: String,
        text: String,
        streaming: bool,
    },
    Thinking {
        id: String,
        text: String,
        streaming: bool,
    },
    Tool {
        id: String,
        name: String,
        input: Value,
        activity: Option<String>,
        status: ToolStatus,
        output: Option<String>,
        #[ts(type = "number")]
        started_at: i64,
        #[ts(type = "number | null")]
        ended_at: Option<i64>,
        /// Files the call modified, with their diff (edit tools only).
        changes: Vec<crate::agents::file_changes::FileChange>,
    },
    /// Pending/answered permission request (live only, not persisted).
    Permission {
        id: String,
        tool_name: String,
        description: String,
        input: Value,
        state: PermissionState,
    },
    Error {
        id: String,
        message: String,
        /// Set when Neuron can offer the fix (install the CLI, sign in).
        issue: Option<crate::agents::access::AccessIssue>,
    },
    /// Output of a slash command run by the CLI itself (`/usage`, `/context`…). `name` without the slash.
    Command {
        id: String,
        name: String,
        output: String,
    },
    /// End-of-turn marker with the turn's usage.
    Turn {
        id: String,
        usage: TokenUsage,
        #[ts(type = "number | null")]
        duration_ms: Option<i64>,
        #[ts(type = "number")]
        ts: i64,
        /// Effective permission mode the turn ran under (`"plan"` only when the turn stayed in Plan mode).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        permission_mode: Option<String>,
    },
    /// System line injected when a background task finishes (not typed by the user).
    TaskNotification {
        id: String,
        status: ToolStatus,
        summary: String,
        #[ts(type = "number")]
        ts: i64,
    },
    /// A task plan / step checklist created during the conversation (updated in-place as steps progress).
    TaskPlan {
        id: String,
        tasks: Vec<crate::agents::events::PlanTask>,
    },
    /// Group chat: a participant's message.
    GroupPost {
        id: String,
        author: crate::db::groups::GroupAuthor,
        text: String,
        /// What it did to get there (steps read on demand).
        work: Option<crate::db::groups::GroupWork>,
        #[ts(type = "number")]
        ts: i64,
    },
    /// Group chat: a line written by Neuron (an agent failed, two agents on the same file…).
    GroupNotice {
        id: String,
        level: crate::db::groups::GroupNoticeLevel,
        /// Participant it is about.
        author: Option<crate::db::groups::GroupAuthor>,
        text: String,
        #[ts(type = "number")]
        ts: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PermissionState {
    Pending,
    Allowed,
    Denied,
}

/// Next sequence number shared by messages and tool calls of a thread (two O(log N) index-max seeks).
pub fn next_seq(conn: &Connection, thread_id: &str) -> AppResult<i64> {
    Ok(conn.query_row(
        "SELECT MAX(
             COALESCE((SELECT MAX(seq) FROM messages WHERE thread_id = ?1), 0),
             COALESCE((SELECT MAX(seq) FROM tool_calls WHERE thread_id = ?1), 0)
         ) + 1",
        [thread_id],
        |r| r.get(0),
    )?)
}

/// role: user | assistant | thinking | error | turn | command
pub fn insert_message(
    conn: &Connection,
    id: &str,
    thread_id: &str,
    role: &str,
    content: &str,
    meta: Option<&Value>,
    ts: i64,
) -> AppResult<()> {
    let seq = next_seq(conn, thread_id)?;
    conn.execute(
        "INSERT INTO messages (id, thread_id, seq, role, content, meta_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET content = excluded.content, meta_json = excluded.meta_json",
        params![id, thread_id, seq, role, content, meta.map(Value::to_string), ts],
    )?;
    Ok(())
}

/// The chat's last `limit` answered side questions (`/btw`), oldest first.
pub fn side_exchanges(conn: &Connection, thread_id: &str, limit: u32) -> AppResult<Vec<crate::agents::SideExchange>> {
    let mut stmt = conn.prepare(
        "SELECT json_extract(meta_json, '$.question'), content FROM messages
         WHERE thread_id = ?1 AND role = 'command' AND json_extract(meta_json, '$.question') IS NOT NULL
         ORDER BY seq DESC LIMIT ?2",
    )?;
    let mut list = stmt
        .query_map(params![thread_id, limit], |r| {
            Ok(crate::agents::SideExchange { question: r.get(0)?, response: r.get(1)? })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    list.reverse();
    Ok(list)
}

pub fn insert_tool_call(
    conn: &Connection,
    id: &str,
    thread_id: &str,
    name: &str,
    input: &Value,
    ts: i64,
) -> AppResult<()> {
    let seq = next_seq(conn, thread_id)?;
    conn.execute(
        "INSERT OR IGNORE INTO tool_calls (id, thread_id, name, input_json, status, started_at, seq)
         VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?6)",
        params![id, thread_id, name, input.to_string(), ts, seq],
    )?;
    Ok(())
}

pub fn finish_tool_call(
    conn: &Connection,
    id: &str,
    output: &str,
    status: ToolStatus,
    changes: &[crate::agents::file_changes::FileChange],
    ts: i64,
) -> AppResult<()> {
    let changes_json = if changes.is_empty() { None } else { serde_json::to_string(changes).ok() };
    conn.execute(
        "UPDATE tool_calls SET output = ?2, status = ?3, ended_at = ?4, changes_json = ?5 WHERE id = ?1",
        params![id, output, status.as_str(), ts, changes_json],
    )?;
    Ok(())
}

/// Mark a tool call as running in the background (keeps `ended_at` NULL so its live timer keeps ticking).
pub fn set_tool_background(conn: &Connection, id: &str, output: &str) -> AppResult<()> {
    conn.execute(
        "UPDATE tool_calls SET output = ?2, status = 'background', ended_at = NULL WHERE id = ?1",
        params![id, output],
    )?;
    Ok(())
}

/// Complete a background tool call, appending its completion summary to the launch notice and setting `ended_at`.
/// Returns the resulting combined output string.
pub fn finish_background_tool_call(
    conn: &Connection,
    id: &str,
    summary: Option<&str>,
    status: ToolStatus,
    ts: i64,
) -> AppResult<String> {
    let existing: Option<String> =
        conn.query_row("SELECT output FROM tool_calls WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten();
    let combined = match (
        existing.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        summary.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(prev), Some(sum)) if prev.ends_with(sum) => prev.to_string(),
        (Some(prev), Some(sum)) => format!("{prev}\n\n{sum}"),
        (None, Some(sum)) => sum.to_string(),
        (Some(prev), None) => prev.to_string(),
        (None, None) => String::new(),
    };
    conn.execute(
        "UPDATE tool_calls SET output = ?2, status = ?3, ended_at = ?4 WHERE id = ?1",
        params![id, combined, status.as_str(), ts],
    )?;
    Ok(combined)
}

/// Tool calls still marked running (e.g. process killed mid-tool) → error.
pub fn close_dangling_tools(conn: &Connection, thread_id: &str, ts: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE tool_calls SET status = 'error', ended_at = ?2, output = COALESCE(output, 'Interrompu')
         WHERE thread_id = ?1 AND status = 'running'",
        params![thread_id, ts],
    )?;
    Ok(())
}

/// Background tool calls of a thread whose agent session stopped / exited → cancelled.
pub fn close_background_tools(conn: &Connection, thread_id: &str, ts: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE tool_calls SET status = 'cancelled', ended_at = ?2
         WHERE thread_id = ?1 AND status = 'background'",
        params![thread_id, ts],
    )?;
    Ok(())
}

/// Specific background tool calls whose owning process exited → cancelled (leaves newer sessions' tasks untouched).
pub fn close_background_tool_ids(conn: &Connection, ids: &[String], ts: i64) -> AppResult<()> {
    for id in ids {
        conn.execute(
            "UPDATE tool_calls SET status = 'cancelled', ended_at = ?2 WHERE id = ?1 AND status = 'background'",
            params![id, ts],
        )?;
    }
    Ok(())
}

pub fn history(conn: &Connection, thread_id: &str) -> AppResult<Vec<ChatItem>> {
    history_range(conn, thread_id, 0, i64::MAX)
}

/// Timeline items whose position is within `from..=to`.
pub fn history_range(conn: &Connection, thread_id: &str, from: i64, to: i64) -> AppResult<Vec<ChatItem>> {
    let alive = conn
        .query_row("SELECT 1 FROM threads WHERE id = ?1 AND deleted_at IS NULL", [thread_id], |_| Ok(()))
        .optional()?
        .is_some();
    if !alive {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT seq, 'm' AS src, id, role, content, meta_json, created_at, NULL, NULL, NULL, NULL
           FROM messages WHERE thread_id = ?1 AND seq BETWEEN ?2 AND ?3
         UNION ALL
         SELECT seq, 't', id, name, input_json, NULL, started_at, status, output, ended_at, changes_json
           FROM tool_calls WHERE thread_id = ?1 AND COALESCE(seq, 0) BETWEEN ?2 AND ?3
         ORDER BY 1",
    )?;
    let rows = stmt.query_map(params![thread_id, from, to], |r| {
        let src: String = r.get(1)?;
        let id: String = r.get(2)?;
        if src == "t" {
            let name: String = r.get(3)?;
            let input: Value =
                r.get::<_, Option<String>>(4)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
            let (_, activity) = crate::agents::activity::tool_activity(&name, &input);
            return Ok(ChatItem::Tool {
                id,
                name,
                input,
                activity,
                status: ToolStatus::parse(&r.get::<_, String>(7)?),
                output: r.get(8)?,
                started_at: r.get(6)?,
                ended_at: r.get(9)?,
                changes: r
                    .get::<_, Option<String>>(10)?
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default(),
            });
        }
        let role: String = r.get(3)?;
        let content: String = r.get(4)?;
        let meta: Option<Value> = r.get::<_, Option<String>>(5)?.and_then(|s| serde_json::from_str(&s).ok());
        let ts: i64 = r.get(6)?;
        Ok(match role.as_str() {
            "user" => {
                let notifs = crate::agents::claude::parser::parse_task_notifications(&content);
                if let Some(first) = notifs.first() {
                    let summary = notifs.iter().filter_map(|n| n.summary.as_deref()).collect::<Vec<_>>().join(" · ");
                    ChatItem::TaskNotification { id, status: first.status.to_tool_status(), summary, ts }
                } else {
                    ChatItem::User {
                        id,
                        text: content,
                        ts,
                        attachments: meta
                            .as_ref()
                            .and_then(|m| m.get("attachments"))
                            .and_then(|a| serde_json::from_value(a.clone()).ok())
                            .unwrap_or_default(),
                        from: meta
                            .as_ref()
                            .and_then(|m| m.get("interChat"))
                            .and_then(|f| serde_json::from_value(f.clone()).ok()),
                    }
                }
            }
            "task_notification" => {
                let status = meta
                    .as_ref()
                    .and_then(|m| m.get("status"))
                    .and_then(Value::as_str)
                    .map(ToolStatus::parse)
                    .unwrap_or(ToolStatus::Ok);
                ChatItem::TaskNotification { id, status, summary: content, ts }
            }
            "thinking" => ChatItem::Thinking { id, text: content, streaming: false },
            "error" => ChatItem::Error {
                id,
                message: content,
                issue: meta
                    .as_ref()
                    .and_then(|m| m.get("issue"))
                    .and_then(Value::as_str)
                    .and_then(crate::agents::access::AccessIssue::parse),
            },
            "command" => ChatItem::Command {
                id,
                name: meta.as_ref().and_then(|m| m.get("name")).and_then(Value::as_str).unwrap_or_default().to_string(),
                output: content,
            },
            "turn" => {
                let meta = meta.unwrap_or(Value::Null);
                ChatItem::Turn {
                    id,
                    usage: serde_json::from_value(meta.get("usage").cloned().unwrap_or(Value::Null))
                        .unwrap_or_default(),
                    duration_ms: meta.get("durationMs").and_then(Value::as_i64),
                    ts,
                    permission_mode: meta.get("permissionMode").and_then(Value::as_str).map(str::to_string),
                }
            }
            "task_plan" => {
                let tasks = meta
                    .as_ref()
                    .and_then(|m| m.get("tasks"))
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                ChatItem::TaskPlan { id, tasks }
            }
            "group_notice" => {
                let field = |key: &str| meta.as_ref().and_then(|m| m.pointer(key)).cloned().unwrap_or(Value::Null);
                ChatItem::GroupNotice {
                    id,
                    level: serde_json::from_value(field("/notice/level"))
                        .unwrap_or(crate::db::groups::GroupNoticeLevel::Info),
                    author: serde_json::from_value(field("/notice/author")).ok(),
                    text: content,
                    ts,
                }
            }
            _ => {
                let group = |key: &str| meta.as_ref().and_then(|m| m.pointer(key)).cloned();
                match group("/group/author").and_then(|a| serde_json::from_value(a).ok()) {
                    Some(author) => ChatItem::GroupPost {
                        id,
                        author,
                        text: content,
                        work: group("/group/work").and_then(|w| serde_json::from_value(w).ok()),
                        ts,
                    },
                    None => ChatItem::Text { id, text: content, streaming: false },
                }
            }
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Latest persisted `task_plan` item for `thread_id`, plus whether a user message occurred after it.
pub fn latest_task_plan(
    conn: &Connection,
    thread_id: &str,
) -> AppResult<Option<(String, Vec<crate::agents::events::PlanTask>, bool)>> {
    let row: Option<(String, i64, Option<String>)> = conn
        .query_row(
            "SELECT id, seq, meta_json FROM messages
             WHERE thread_id = ?1 AND role = 'task_plan'
             ORDER BY seq DESC LIMIT 1",
            [thread_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((id, seq, meta_json)) = row else {
        return Ok(None);
    };
    let tasks: Vec<crate::agents::events::PlanTask> = meta_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|v| v.get("tasks").cloned())
        .and_then(|t| serde_json::from_value(t).ok())
        .unwrap_or_default();
    let has_user_after: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE thread_id = ?1 AND role = 'user' AND seq > ?2)",
        params![thread_id, seq],
        |r| r.get(0),
    )?;
    Ok(Some((id, tasks, has_user_after)))
}

/// Sum of a thread's recorded usage.
pub fn thread_usage(conn: &Connection, thread_id: &str) -> AppResult<TokenUsage> {
    Ok(conn.query_row(
        "SELECT COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(cache_read_tokens),0),
                COALESCE(SUM(cache_write_tokens),0), COALESCE(SUM(cost_usd),0.0)
         FROM token_usage WHERE thread_id = ?1",
        [thread_id],
        |r| {
            Ok(TokenUsage {
                input: r.get::<_, i64>(0)?.max(0) as u64,
                output: r.get::<_, i64>(1)?.max(0) as u64,
                cache_read: r.get::<_, i64>(2)?.max(0) as u64,
                cache_write: r.get::<_, i64>(3)?.max(0) as u64,
                cost_usd: r.get(4)?,
            })
        },
    )?)
}

/// Last prompts sent in a thread's project (or globally), newest first, for ↑ recall in the composer.
pub fn prompt_history(conn: &Connection, project_id: Option<&str>, limit: u32) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT text FROM prompt_history
         WHERE (?1 IS NULL AND project_id IS NULL) OR project_id = ?1
         GROUP BY text ORDER BY MAX(ts) DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![project_id, limit], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn record_prompt(conn: &Connection, project_id: Option<&str>, text: &str, ts: i64) -> AppResult<()> {
    conn.execute(
        "INSERT INTO prompt_history (project_id, text, ts) VALUES (?1, ?2, ?3)",
        params![project_id, text, ts],
    )?;
    Ok(())
}

pub fn message_exists(conn: &Connection, id: &str) -> AppResult<bool> {
    Ok(conn.query_row("SELECT 1 FROM messages WHERE id = ?1", [id], |_| Ok(())).optional()?.is_some())
}

/// Content of assistant messages in `thread_id` (most recent first, capped) to verify remote agent image access.
pub fn assistant_message_texts(conn: &Connection, thread_id: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT content FROM messages
         WHERE thread_id = ?1 AND role = 'assistant'
         ORDER BY seq DESC LIMIT 200",
    )?;
    let rows = stmt.query_map([thread_id], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Id and optional inter-chat origin of the most recent user message in a thread.
pub fn latest_user_message(conn: &Connection, thread_id: &str) -> AppResult<Option<(String, Option<InterChatOrigin>)>> {
    let row: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT id, meta_json FROM messages
             WHERE thread_id = ?1 AND role = 'user'
             ORDER BY seq DESC LIMIT 1",
            [thread_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.map(|(id, meta_json)| {
        let origin = meta_json
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|m| m.get("interChat").cloned())
            .and_then(|v| serde_json::from_value::<InterChatOrigin>(v).ok());
        (id, origin)
    }))
}

/// Safely build an FTS5 MATCH query from user input:
/// splits on whitespace, skips tokens without any alphanumeric char, escapes quotes, and turns each
/// word into a quoted prefix term `"word"*` (implicit AND). Empty / whitespace input → `None`.
fn fts_query(text: &str) -> Option<String> {
    let terms: Vec<String> = text
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .take(16)
        .map(|w| {
            let escaped = w.replace('\0', "").replace('"', "\"\"");
            format!("\"{escaped}\"*")
        })
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// Full-text search across user & assistant messages, excluding soft-deleted threads.
/// Ordered by FTS5 rank (`bm25`) then recency (`created_at DESC`), capped at 100 hits.
pub fn search_messages(conn: &Connection, query: &str, limit: u32) -> AppResult<Vec<MessageHit>> {
    search_messages_scoped(conn, query, None, limit)
}

/// Scoped full-text search pushing the project filter into SQL before `LIMIT`.
/// - `project_scope == None`: all projects
/// - `project_scope == Some(Some(pid))`: only threads with `project_id = pid`
/// - `project_scope == Some(None)`: only threads with `project_id IS NULL`
pub fn search_messages_scoped(
    conn: &Connection,
    query: &str,
    project_scope: Option<Option<&str>>,
    limit: u32,
) -> AppResult<Vec<MessageHit>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let Some(fts) = fts_query(query) else {
        return Ok(Vec::new());
    };
    let limit = i64::from(limit.min(100));
    let map_row = |r: &rusqlite::Row<'_>| {
        Ok(MessageHit {
            thread_id: r.get(0)?,
            thread_title: r.get(1)?,
            project_id: r.get(2)?,
            agent: r.get(3)?,
            message_id: r.get(4)?,
            role: r.get(5)?,
            snippet: r.get(6)?,
            ts: r.get(7)?,
        })
    };
    match project_scope {
        None => {
            let mut stmt = conn.prepare_cached(
                "SELECT t.id, t.title, t.project_id, t.agent, m.id, m.role,
                        snippet(messages_fts, 0, char(2), char(3), '…', 24),
                        m.created_at
                 FROM messages_fts
                 JOIN messages m ON m.rowid = messages_fts.rowid
                 JOIN threads t ON t.id = m.thread_id
                 WHERE messages_fts MATCH ?1
                   AND m.role IN ('user', 'assistant')
                   AND t.deleted_at IS NULL AND t.group_id IS NULL
                 ORDER BY bm25(messages_fts), m.created_at DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![fts, limit], map_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        }
        Some(Some(pid)) => {
            let mut stmt = conn.prepare_cached(
                "SELECT t.id, t.title, t.project_id, t.agent, m.id, m.role,
                        snippet(messages_fts, 0, char(2), char(3), '…', 24),
                        m.created_at
                 FROM messages_fts
                 JOIN messages m ON m.rowid = messages_fts.rowid
                 JOIN threads t ON t.id = m.thread_id
                 WHERE messages_fts MATCH ?1
                   AND m.role IN ('user', 'assistant')
                   AND t.deleted_at IS NULL AND t.group_id IS NULL
                   AND t.project_id = ?2
                 ORDER BY bm25(messages_fts), m.created_at DESC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![fts, pid, limit], map_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        }
        Some(None) => {
            let mut stmt = conn.prepare_cached(
                "SELECT t.id, t.title, t.project_id, t.agent, m.id, m.role,
                        snippet(messages_fts, 0, char(2), char(3), '…', 24),
                        m.created_at
                 FROM messages_fts
                 JOIN messages m ON m.rowid = messages_fts.rowid
                 JOIN threads t ON t.id = m.thread_id
                 WHERE messages_fts MATCH ?1
                   AND m.role IN ('user', 'assistant')
                   AND t.deleted_at IS NULL AND t.group_id IS NULL
                   AND t.project_id IS NULL
                 ORDER BY bm25(messages_fts), m.created_at DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![fts, limit], map_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use serde_json::json;

    #[tokio::test]
    async fn timeline_roundtrip_in_order() {
        let db = Db::open_in_memory().unwrap();
        db.call(|c| {
            c.execute(
                "INSERT INTO threads (id, agent, title, status, created_at, updated_at) VALUES ('t', 'claude_code', '', 'idle', 0, 0)",
                [],
            )?;
            insert_message(c, "u1", "t", "user", "fais un test", None, 1)?;
            insert_message(c, "m:0", "t", "thinking", "je réfléchis", None, 2)?;
            insert_tool_call(c, "tool1", "t", "Edit", &json!({"file_path": "src/app.tsx"}), 3)?;
            finish_tool_call(c, "tool1", "ok", ToolStatus::Ok, &[], 4)?;
            insert_message(c, "m:1", "t", "assistant", "fini", None, 5)?;
            let usage = TokenUsage { input: 10, output: 5, ..Default::default() };
            insert_message(c, "turn1", "t", "turn", "", Some(&json!({"usage": usage, "durationMs": 1200})), 6)?;
            insert_message(c, "m:1", "t", "assistant", "fini (maj)", None, 5)?; // upsert keeps position

            let items = history(c, "t")?;
            let kinds: Vec<&str> = items
                .iter()
                .map(|i| match i {
                    ChatItem::User { .. } => "user",
                    ChatItem::Thinking { .. } => "thinking",
                    ChatItem::Tool { .. } => "tool",
                    ChatItem::Text { .. } => "text",
                    ChatItem::Turn { .. } => "turn",
                    _ => "other",
                })
                .collect();
            assert_eq!(kinds, ["user", "thinking", "tool", "text", "turn"]);
            match &items[2] {
                ChatItem::Tool { status, activity, .. } => {
                    assert_eq!(*status, ToolStatus::Ok);
                    assert_eq!(activity.as_deref(), Some("app.tsx"));
                }
                _ => unreachable!(),
            }
            match &items[3] {
                ChatItem::Text { text, .. } => assert_eq!(text, "fini (maj)"),
                _ => unreachable!(),
            }
            match &items[4] {
                ChatItem::Turn { usage, duration_ms, .. } => {
                    assert_eq!(usage.input, 10);
                    assert_eq!(*duration_ms, Some(1200));
                }
                _ => unreachable!(),
            }

            record_prompt(c, None, "a", 1)?;
            record_prompt(c, None, "b", 2)?;
            record_prompt(c, None, "a", 3)?;
            assert_eq!(prompt_history(c, None, 10)?, ["a", "b"]);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn search_messages_accents_safety_and_deleted_exclusion() {
        let db = Db::open_in_memory().unwrap();
        db.call(|c| {
            c.execute_batch(
                "INSERT INTO projects (id, name, path, created_at) VALUES ('p1', 'App', '/app', 1);
                 INSERT INTO threads (id, project_id, agent, title, status, created_at, updated_at) VALUES
                   ('t1', 'p1', 'claude_code', 'Release', 'done', 1, 10),
                   ('t2', NULL, 'codex', 'Deleted chat', 'done', 1, 20);",
            )?;
            insert_message(c, "m1", "t1", "user", "Prépare le déploiement en prod", None, 100)?;
            insert_message(c, "m2", "t1", "assistant", "Le déploiement et le redéploiement sont prêts.", None, 200)?;
            insert_message(c, "m3", "t1", "thinking", "réflexion interne déploiement", None, 250)?;
            insert_message(c, "m4", "t1", "error", "erreur déploiement", None, 260)?;
            insert_message(c, "m5", "t2", "user", "Autre déploiement sur un chat supprimé", None, 300)?;

            // Empty / whitespace / punctuation-only queries return empty vec without error.
            assert!(search_messages(c, "", 30)?.is_empty());
            assert!(search_messages(c, "   \t\n ", 30)?.is_empty());
            assert!(search_messages(c, "\"\"\" --- ???", 30)?.is_empty());
            assert!(search_messages(c, "deploiement", 0)?.is_empty());

            // Accent-insensitive + prefix + role filtering (excludes thinking & error).
            let hits = search_messages(c, "deploi", 30)?;
            assert_eq!(hits.len(), 3);
            assert!(hits.iter().all(|h| matches!(h.role.as_str(), "user" | "assistant")));
            assert!(hits.iter().all(|h| h.snippet.contains('\u{2}') && h.snippet.contains('\u{3}')));

            // Multi-word AND + quote escaping / FTS operator words never fail.
            let exact = search_messages(c, "\"deploiement\" prod", 30)?;
            assert_eq!(exact.len(), 1);
            assert_eq!(exact[0].message_id, "m1");
            assert_eq!(exact[0].thread_id, "t1");
            assert_eq!(exact[0].thread_title, "Release");
            assert_eq!(exact[0].project_id.as_deref(), Some("p1"));
            assert_eq!(exact[0].agent, AgentKind::ClaudeCode);
            assert_eq!(exact[0].ts, 100);
            assert!(search_messages(c, "NOT OR NEAR \"foo\" (bar)", 30)?.is_empty());

            // Soft-deleting t2 excludes its messages from search; restoring brings them back.
            crate::db::threads::soft_delete(c, "t2", 1_000)?;
            let hits = search_messages(c, "deploiement", 30)?;
            assert_eq!(hits.len(), 2);
            assert!(hits.iter().all(|h| h.thread_id == "t1"));

            crate::db::threads::restore(c, "t2")?;
            assert_eq!(search_messages(c, "deploiement", 30)?.len(), 3);

            // Purging t2 removes it permanently and keeps FTS index intact.
            crate::db::threads::soft_delete(c, "t2", 1_000)?;
            assert_eq!(crate::db::threads::purge_deleted(c, 1_000)?, 1);
            assert_eq!(search_messages(c, "deploiement", 30)?.len(), 2);
            c.execute("INSERT INTO messages_fts(messages_fts) VALUES('integrity-check')", [])?;
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn background_tool_and_task_notifications_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        db.call(|c| {
            c.execute(
                "INSERT INTO threads (id, agent, title, status, created_at, updated_at) VALUES ('t', 'claude_code', '', 'done', 0, 0)",
                [],
            )?;
            insert_tool_call(c, "bg1", "t", "Bash", &json!({"command": "watch", "run_in_background": true}), 10)?;
            set_tool_background(c, "bg1", "Command running in background with ID: b1.")?;
            // Dangling foreground cleanup at turn end must NOT touch background tools.
            close_dangling_tools(c, "t", 20)?;
            let mid = history(c, "t")?;
            assert!(matches!(
                &mid[0],
                ChatItem::Tool { id, status: ToolStatus::Background, ended_at: None, output: Some(o), .. }
                    if id == "bg1" && o.contains("b1")
            ));

            // Finish background tool and record notification.
            let combined = finish_background_tool_call(c, "bg1", Some("Completed (exit code 0)"), ToolStatus::Ok, 50)?;
            assert!(combined.contains("b1") && combined.contains("Completed (exit code 0)"));
            insert_message(
                c,
                "n1",
                "t",
                "task_notification",
                "Completed (exit code 0)",
                Some(&json!({"status": "ok"})),
                50,
            )?;
            // Legacy persisted user message containing <task-notification> also becomes TaskNotification.
            insert_message(
                c,
                "n2",
                "t",
                "user",
                "<task-notification>\n<task-id>b2</task-id>\n<status>failed</status>\n<summary>Build failed</summary>\n</task-notification>",
                None,
                60,
            )?;

            let items = history(c, "t")?;
            assert!(matches!(
                &items[0],
                ChatItem::Tool { status: ToolStatus::Ok, ended_at: Some(50), .. }
            ));
            assert!(matches!(
                &items[1],
                ChatItem::TaskNotification { id, status: ToolStatus::Ok, summary, ts: 50 }
                    if id == "n1" && summary == "Completed (exit code 0)"
            ));
            assert!(matches!(
                &items[2],
                ChatItem::TaskNotification { id, status: ToolStatus::Error, summary, ts: 60 }
                    if id == "n2" && summary == "Build failed"
            ));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn task_plan_messages_preserve_order_and_track_user_turn_boundary() {
        use crate::agents::events::{PlanTask, PlanTaskStatus};

        let db = Db::open_in_memory().unwrap();
        db.call(|c| {
            c.execute(
                "INSERT INTO threads (id, agent, title, status, created_at, updated_at) VALUES ('t', 'antigravity', '', 'done', 0, 0)",
                [],
            )?;
            assert!(latest_task_plan(c, "t")?.is_none());

            insert_message(c, "u1", "t", "user", "First prompt", None, 10)?;
            let plan1 = vec![PlanTask {
                id: "0:Step 1".into(),
                title: "Step 1".into(),
                active_label: None,
                status: PlanTaskStatus::InProgress,
                started_at: Some(20),
                ended_at: None,
            }];
            insert_message(c, "plan-1", "t", "task_plan", "", Some(&json!({ "tasks": plan1 })), 20)?;
            insert_message(c, "a1", "t", "assistant", "Working on step 1", None, 30)?;

            // Updating the same plan_id preserves its seq before a1.
            let plan1_done = vec![PlanTask {
                id: "0:Step 1".into(),
                title: "Step 1".into(),
                active_label: None,
                status: PlanTaskStatus::Completed,
                started_at: Some(20),
                ended_at: Some(40),
            }];
            insert_message(c, "plan-1", "t", "task_plan", "", Some(&json!({ "tasks": plan1_done })), 40)?;

            let latest = latest_task_plan(c, "t")?.unwrap();
            assert_eq!(latest.0, "plan-1");
            assert_eq!(latest.1, plan1_done);
            assert!(!latest.2);

            // Second prompt creates a turn boundary and a second plan.
            insert_message(c, "u2", "t", "user", "Second prompt", None, 50)?;
            let latest_after_user = latest_task_plan(c, "t")?.unwrap();
            assert_eq!(latest_after_user.0, "plan-1");
            assert!(latest_after_user.2);

            let plan2 = vec![PlanTask {
                id: "0:Step 2".into(),
                title: "Step 2".into(),
                active_label: None,
                status: PlanTaskStatus::InProgress,
                started_at: Some(60),
                ended_at: None,
            }];
            insert_message(c, "plan-2", "t", "task_plan", "", Some(&json!({ "tasks": plan2 })), 60)?;

            let items = history(c, "t")?;
            assert_eq!(items.len(), 5);
            assert!(matches!(&items[0], ChatItem::User { id, .. } if id == "u1"));
            assert!(matches!(&items[1], ChatItem::TaskPlan { id, tasks } if id == "plan-1" && tasks == &plan1_done));
            assert!(matches!(&items[2], ChatItem::Text { id, .. } if id == "a1"));
            assert!(matches!(&items[3], ChatItem::User { id, .. } if id == "u2"));
            assert!(matches!(&items[4], ChatItem::TaskPlan { id, tasks } if id == "plan-2" && tasks == &plan2));

            let latest2 = latest_task_plan(c, "t")?.unwrap();
            assert_eq!(latest2.0, "plan-2");
            assert!(!latest2.2);

            c.execute("INSERT INTO messages_fts(messages_fts) VALUES('integrity-check')", [])?;
            Ok(())
        })
        .await
        .unwrap();
    }
}
