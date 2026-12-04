//! Persisted sub-agent graph nodes per thread (live updates + reloadable history).
//!
//! New sessions persist each sub-agent node in `thread_subagents` as events arrive. For older chats created
//! before migration 0016 (no rows in `thread_subagents`), [`list_for_thread`] falls back to reconstructing the
//! graph from persisted `tool_calls`.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::agents::events::{SubagentSource, SubagentStatus};
use crate::agents::subagents as cli_subagents;
use crate::db::chat::ToolStatus;
use crate::error::AppResult;

/// One sub-agent node in a chat's Agents graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SubagentNode {
    pub id: String,
    /// Parent sub-agent node id; `None` means the chat's main agent.
    pub parent_node_id: Option<String>,
    pub source: SubagentSource,
    /// Agent CLI key (`claude`, `antigravity`, `codex`, `gemini`…).
    pub agent: Option<String>,
    /// Model used by this sub-agent when known (e.g. `claude-haiku-4-5`, `gemini-4-neon-high`).
    #[serde(default)]
    pub model: Option<String>,
    /// Role or short description displayed on the graph pill.
    pub role: String,
    pub subagent_type: Option<String>,
    pub status: SubagentStatus,
    pub prompt: Option<String>,
    pub output: Option<String>,
    pub command: Option<String>,
    #[ts(type = "number | null")]
    pub tool_uses: Option<u64>,
    #[ts(type = "number | null")]
    pub tokens: Option<u64>,
    pub last_tool: Option<String>,
    pub message_count: u32,
    #[ts(type = "number")]
    pub started_at: i64,
    #[ts(type = "number | null")]
    pub ended_at: Option<i64>,
}

/// Partial update persisted into `thread_subagents`. `None` fields keep their existing value on conflict.
#[derive(Debug, Clone)]
pub struct SubagentUpsert {
    pub thread_id: String,
    pub node_id: String,
    pub parent_node_id: Option<String>,
    pub source: SubagentSource,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub role: Option<String>,
    pub subagent_type: Option<String>,
    pub status: SubagentStatus,
    pub prompt: Option<String>,
    pub output: Option<String>,
    pub command: Option<String>,
    pub tool_uses: Option<u64>,
    pub tokens: Option<u64>,
    pub last_tool: Option<String>,
    pub message_count: Option<u32>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub updated_at: i64,
}

/// Insert or merge a sub-agent node update.
pub fn upsert(conn: &Connection, u: &SubagentUpsert) -> AppResult<()> {
    let role = u.role.as_deref().map(str::trim).unwrap_or("");
    let message_count = i64::from(u.message_count.unwrap_or(1).max(1));
    let tool_uses = u.tool_uses.map(|v| i64::try_from(v).unwrap_or(i64::MAX));
    let tokens = u.tokens.map(|v| i64::try_from(v).unwrap_or(i64::MAX));
    conn.execute(
        "INSERT INTO thread_subagents (
            thread_id, node_id, parent_node_id, source, agent, model, role, subagent_type,
            status, prompt, output, command, tool_uses, tokens, last_tool,
            message_count, started_at, ended_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
         ON CONFLICT(thread_id, node_id) DO UPDATE SET
            parent_node_id = COALESCE(excluded.parent_node_id, thread_subagents.parent_node_id),
            agent          = COALESCE(excluded.agent, thread_subagents.agent),
            model          = COALESCE(excluded.model, thread_subagents.model),
            role           = CASE WHEN excluded.role != '' THEN excluded.role ELSE thread_subagents.role END,
            subagent_type  = COALESCE(excluded.subagent_type, thread_subagents.subagent_type),
            status         = excluded.status,
            prompt         = COALESCE(excluded.prompt, thread_subagents.prompt),
            output         = COALESCE(excluded.output, thread_subagents.output),
            command        = COALESCE(excluded.command, thread_subagents.command),
            tool_uses      = COALESCE(excluded.tool_uses, thread_subagents.tool_uses),
            tokens         = COALESCE(excluded.tokens, thread_subagents.tokens),
            last_tool      = COALESCE(excluded.last_tool, thread_subagents.last_tool),
            message_count  = MAX(thread_subagents.message_count, excluded.message_count),
            ended_at       = CASE
                               WHEN excluded.status = 'running' THEN NULL
                               ELSE COALESCE(excluded.ended_at, thread_subagents.ended_at, excluded.updated_at)
                             END,
            updated_at     = excluded.updated_at",
        params![
            u.thread_id,
            u.node_id,
            u.parent_node_id,
            u.source.as_str(),
            u.agent,
            u.model,
            role,
            u.subagent_type,
            u.status.as_str(),
            u.prompt,
            u.output,
            u.command,
            tool_uses,
            tokens,
            u.last_tool,
            message_count,
            u.started_at,
            u.ended_at,
            u.updated_at,
        ],
    )?;
    Ok(())
}

/// Update only the model of an already-persisted sub-agent node (e.g. learned asynchronously from `log_uri`).
pub fn set_model(conn: &Connection, thread_id: &str, node_id: &str, model: &str, ts: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE thread_subagents
            SET model = ?3, updated_at = ?4
          WHERE thread_id = ?1 AND node_id = ?2",
        params![thread_id, node_id, model, ts],
    )?;
    Ok(())
}

/// Update `status`, optional `output`, and `ended_at` for an already-persisted node (no-op if absent).
pub fn finish_node(
    conn: &Connection,
    thread_id: &str,
    node_id: &str,
    status: SubagentStatus,
    output: Option<&str>,
    ts: i64,
) -> AppResult<()> {
    conn.execute(
        "UPDATE thread_subagents
            SET status = ?3,
                output = COALESCE(?4, output),
                ended_at = COALESCE(ended_at, ?5),
                updated_at = ?5
          WHERE thread_id = ?1 AND node_id = ?2",
        params![thread_id, node_id, status.as_str(), output, ts],
    )?;
    Ok(())
}

/// Close specific still-running sub-agents (e.g. turn ended, process exited, or stop requested).
pub fn finish_running_ids(
    conn: &Connection,
    thread_id: &str,
    node_ids: &[String],
    status: SubagentStatus,
    ts: i64,
) -> AppResult<()> {
    for node_id in node_ids {
        conn.execute(
            "UPDATE thread_subagents
                SET status = ?3, ended_at = ?4, updated_at = ?4
              WHERE thread_id = ?1 AND node_id = ?2 AND status = 'running'",
            params![thread_id, node_id, status.as_str(), ts],
        )?;
    }
    Ok(())
}

/// Close every still-running sub-agent of a thread (soft delete, stop, or crash cleanup).
pub fn close_running_for_thread(conn: &Connection, thread_id: &str, status: SubagentStatus, ts: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE thread_subagents
            SET status = ?2, ended_at = ?3, updated_at = ?3
          WHERE thread_id = ?1 AND status = 'running'",
        params![thread_id, status.as_str(), ts],
    )?;
    Ok(())
}

/// At startup no agent process is alive: mark any lingering running sub-agents as failed.
pub fn reset_stale_running(conn: &Connection, now: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE thread_subagents SET status = 'failed', ended_at = ?1, updated_at = ?1 WHERE status = 'running'",
        [now],
    )?;
    Ok(())
}

/// Sub-agent graph nodes of a thread, ordered by launch time.
/// Falls back to deriving nodes from `tool_calls` for chats created before migration 0016.
pub fn list_for_thread(conn: &Connection, thread_id: &str) -> AppResult<Vec<SubagentNode>> {
    let alive = conn
        .query_row("SELECT 1 FROM threads WHERE id = ?1 AND deleted_at IS NULL", [thread_id], |_| Ok(()))
        .optional()?
        .is_some();
    if !alive {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT node_id, parent_node_id, source, agent, model, role, subagent_type, status,
                prompt, output, command, tool_uses, tokens, last_tool, message_count,
                started_at, ended_at
           FROM thread_subagents
          WHERE thread_id = ?1
          ORDER BY started_at ASC, rowid ASC",
    )?;
    let rows = stmt.query_map([thread_id], |r| {
        let tool_uses: Option<i64> = r.get(11)?;
        let tokens: Option<i64> = r.get(12)?;
        let message_count: i64 = r.get(14)?;
        Ok(SubagentNode {
            id: r.get(0)?,
            parent_node_id: r.get(1)?,
            source: SubagentSource::parse(&r.get::<_, String>(2)?),
            agent: r.get(3)?,
            model: r.get(4)?,
            role: r.get(5)?,
            subagent_type: r.get(6)?,
            status: SubagentStatus::parse(&r.get::<_, String>(7)?),
            prompt: r.get(8)?,
            output: r.get(9)?,
            command: r.get(10)?,
            tool_uses: tool_uses.and_then(|v| u64::try_from(v).ok()),
            tokens: tokens.and_then(|v| u64::try_from(v).ok()),
            last_tool: r.get(13)?,
            message_count: u32::try_from(message_count.max(1)).unwrap_or(1),
            started_at: r.get(15)?,
            ended_at: r.get(16)?,
        })
    })?;
    let nodes: Vec<SubagentNode> = rows.collect::<Result<_, _>>()?;
    if !nodes.is_empty() {
        return Ok(nodes);
    }
    derive_from_tool_calls(conn, thread_id)
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn status_from_tool(status: ToolStatus) -> SubagentStatus {
    match status {
        ToolStatus::Running | ToolStatus::Background => SubagentStatus::Running,
        ToolStatus::Ok => SubagentStatus::Completed,
        ToolStatus::Error | ToolStatus::Denied | ToolStatus::Cancelled => SubagentStatus::Failed,
    }
}

fn parse_usage_u64(output: &str, prefix: &str) -> Option<u64> {
    output.lines().find_map(|line| {
        let trimmed = line.trim();
        let trimmed = trimmed.strip_prefix("<usage>").unwrap_or(trimmed).trim();
        let rest = trimmed.strip_prefix(prefix)?;
        let token = rest.split_whitespace().next()?;
        let token = token.strip_suffix("</usage>").unwrap_or(token);
        token.parse::<u64>().ok()
    })
}

fn parse_agent_id(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let trimmed = line.trim();
        let rest = trimmed.strip_prefix("agentId:")?;
        let id = rest.split_whitespace().next()?;
        (!id.is_empty()).then(|| id.to_string())
    })
}

fn shorten(text: &str, max: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        format!("{}…", flat.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

/// Reconstruct sub-agent graph nodes from persisted `tool_calls` (for pre-0016 chats).
fn derive_from_tool_calls(conn: &Connection, thread_id: &str) -> AppResult<Vec<SubagentNode>> {
    // Only fetch tool calls that can actually launch or interact with a sub-agent (avoids parsing every Read/Edit).
    let mut stmt = conn.prepare_cached(
        "SELECT id, name, input_json, output, status, started_at, ended_at
           FROM tool_calls
          WHERE thread_id = ?1
            AND LOWER(name) IN (
                'define_subagent', 'agent', 'task', 'sendmessage', 'invoke_subagent', 'send_message',
                'browser_subagent', 'bash', 'powershell', 'shell', 'exec', 'run_command',
                'execute_command', 'run_shell_command'
            )
          ORDER BY COALESCE(seq, 0) ASC, started_at ASC",
    )?;
    struct RawTool {
        id: String,
        name: String,
        input: Value,
        output: Option<String>,
        status: ToolStatus,
        started_at: i64,
        ended_at: Option<i64>,
    }
    let tools: Vec<RawTool> = stmt
        .query_map([thread_id], |r| {
            let raw_input: Option<String> = r.get(2)?;
            let input = raw_input.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
            Ok(RawTool {
                id: r.get(0)?,
                name: r.get(1)?,
                input,
                output: r.get(3)?,
                status: ToolStatus::parse(&r.get::<_, String>(4)?),
                started_at: r.get(5)?,
                ended_at: r.get(6)?,
            })
        })?
        .collect::<Result<_, _>>()?;

    let mut nodes: Vec<SubagentNode> = Vec::new();
    let mut defined_roles: HashMap<String, String> = HashMap::new();
    let mut ref_to_index: HashMap<String, usize> = HashMap::new();

    for t in tools {
        match t.name.as_str() {
            "define_subagent" => {
                if let (Some(name), Some(desc)) = (str_field(&t.input, "Name"), str_field(&t.input, "Description")) {
                    defined_roles.insert(name, desc);
                }
            }
            "Agent" | "Task" => {
                let subagent_type = str_field(&t.input, "subagent_type");
                let role = str_field(&t.input, "description")
                    .or_else(|| str_field(&t.input, "name"))
                    .or_else(|| subagent_type.clone())
                    .unwrap_or_else(|| t.name.clone());
                let prompt = str_field(&t.input, "prompt");
                let out_ref = t.output.as_deref().unwrap_or("");
                let tokens = parse_usage_u64(out_ref, "subagent_tokens:");
                let tool_uses = parse_usage_u64(out_ref, "tool_uses:");
                let agent_id = parse_agent_id(out_ref);
                let idx = nodes.len();
                ref_to_index.insert(t.id.clone(), idx);
                if let Some(aid) = agent_id {
                    ref_to_index.insert(aid, idx);
                }
                if let Some(named) = str_field(&t.input, "name") {
                    ref_to_index.insert(named, idx);
                }
                nodes.push(SubagentNode {
                    id: t.id,
                    parent_node_id: None,
                    source: SubagentSource::Task,
                    agent: Some("claude".into()),
                    model: str_field(&t.input, "model"),
                    role,
                    subagent_type,
                    status: status_from_tool(t.status),
                    prompt,
                    output: t.output.filter(|s| !s.trim().is_empty()),
                    command: None,
                    tool_uses,
                    tokens,
                    last_tool: None,
                    message_count: 1,
                    started_at: t.started_at,
                    ended_at: t.ended_at,
                });
            }
            "SendMessage" => {
                let target = str_field(&t.input, "to");
                if let Some(idx) = target.as_deref().and_then(|k| ref_to_index.get(k).copied())
                    && let Some(node) = nodes.get_mut(idx)
                {
                    node.message_count = node.message_count.saturating_add(1);
                    if let Some(msg) = str_field(&t.input, "message")
                        .or_else(|| str_field(&t.input, "prompt"))
                        .or_else(|| str_field(&t.input, "summary"))
                    {
                        node.prompt = Some(msg);
                    }
                }
            }
            "invoke_subagent" => {
                let subs = t.input.get("subagents").and_then(Value::as_array);
                if let Some(list) = subs.filter(|l| !l.is_empty()) {
                    for (i, sub) in list.iter().enumerate() {
                        let node_id = format!("{}:{i}", t.id);
                        let subagent_type = str_field(sub, "type_name");
                        let role = str_field(sub, "role")
                            .or_else(|| subagent_type.as_deref().and_then(|k| defined_roles.get(k)).cloned())
                            .or_else(|| subagent_type.clone())
                            .unwrap_or_else(|| "Sub-agent".into());
                        let prompt = str_field(sub, "initial_prompt");
                        let idx = nodes.len();
                        ref_to_index.insert(node_id.clone(), idx);
                        if let Some(cid) = str_field(sub, "conversation_id") {
                            ref_to_index.insert(cid, idx);
                        }
                        nodes.push(SubagentNode {
                            id: node_id,
                            parent_node_id: None,
                            source: SubagentSource::Task,
                            agent: Some("antigravity".into()),
                            model: str_field(sub, "model"),
                            role,
                            subagent_type,
                            status: status_from_tool(t.status),
                            prompt,
                            output: None,
                            command: None,
                            tool_uses: None,
                            tokens: None,
                            last_tool: None,
                            message_count: 1,
                            started_at: t.started_at,
                            ended_at: t.ended_at,
                        });
                    }
                }
            }
            "send_message" => {
                let target = str_field(&t.input, "Recipient").or_else(|| str_field(&t.input, "recipient"));
                if let Some(idx) = target.as_deref().and_then(|k| ref_to_index.get(k).copied())
                    && let Some(node) = nodes.get_mut(idx)
                {
                    node.message_count = node.message_count.saturating_add(1);
                    if let Some(msg) = str_field(&t.input, "Message").or_else(|| str_field(&t.input, "message")) {
                        node.prompt = Some(msg);
                    }
                }
            }
            "browser_subagent" => {
                let idx = nodes.len();
                ref_to_index.insert(t.id.clone(), idx);
                nodes.push(SubagentNode {
                    id: t.id,
                    parent_node_id: None,
                    source: SubagentSource::Task,
                    agent: Some("antigravity".into()),
                    model: None,
                    role: "browser_subagent".into(),
                    subagent_type: Some("browser_subagent".into()),
                    status: status_from_tool(t.status),
                    prompt: None,
                    output: t.output.filter(|s| !s.trim().is_empty()),
                    command: None,
                    tool_uses: None,
                    tokens: None,
                    last_tool: None,
                    message_count: 1,
                    started_at: t.started_at,
                    ended_at: t.ended_at,
                });
            }
            other if cli_subagents::is_shell_tool(other) => {
                if let Some(cmd) = cli_subagents::shell_command(&t.input)
                    && let Some(found) = cli_subagents::detect_cli(cmd)
                {
                    let cmd_short = shorten(cmd, 240);
                    let role = found.prompt.clone().unwrap_or_else(|| found.program.clone());
                    let tail = t.output.as_deref().map(|o| cli_subagents::output_tail(o, 20)).filter(|s| !s.is_empty());
                    let idx = nodes.len();
                    ref_to_index.insert(t.id.clone(), idx);
                    nodes.push(SubagentNode {
                        id: t.id,
                        parent_node_id: None,
                        source: SubagentSource::Command,
                        agent: Some(found.key.to_string()),
                        model: found.model,
                        role,
                        subagent_type: None,
                        status: status_from_tool(t.status),
                        prompt: found.prompt,
                        output: tail,
                        command: Some(cmd_short),
                        tool_uses: None,
                        tokens: None,
                        last_tool: None,
                        message_count: 1,
                        started_at: t.started_at,
                        ended_at: t.ended_at,
                    });
                }
            }
            _ => {}
        }
    }

    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, chat};
    use serde_json::json;

    #[tokio::test]
    async fn upsert_merges_updates_and_preserves_nested_hierarchy() {
        let db = Db::open_in_memory().unwrap();
        db.call(|c| {
            c.execute(
                "INSERT INTO threads (id, agent, title, status, created_at, updated_at) VALUES ('t1', 'claude_code', 'Graph', 'running', 1, 1)",
                [],
            )?;
            upsert(
                c,
                &SubagentUpsert {
                    thread_id: "t1".into(),
                    node_id: "root_sub".into(),
                    parent_node_id: None,
                    source: SubagentSource::Task,
                    agent: Some("claude".into()),
                    model: Some("claude-haiku-4-5".into()),
                    role: Some("Code Reviewer".into()),
                    subagent_type: Some("general-purpose".into()),
                    status: SubagentStatus::Running,
                    prompt: Some("Review parser.rs".into()),
                    output: None,
                    command: None,
                    tool_uses: None,
                    tokens: None,
                    last_tool: None,
                    message_count: Some(1),
                    started_at: 100,
                    ended_at: None,
                    updated_at: 100,
                },
            )?;
            // Progress update without role/prompt keeps existing role/prompt and updates stats.
            upsert(
                c,
                &SubagentUpsert {
                    thread_id: "t1".into(),
                    node_id: "root_sub".into(),
                    parent_node_id: None,
                    source: SubagentSource::Task,
                    agent: None,
                    model: None,
                    role: None,
                    subagent_type: None,
                    status: SubagentStatus::Running,
                    prompt: None,
                    output: None,
                    command: None,
                    tool_uses: Some(3),
                    tokens: Some(12_000),
                    last_tool: Some("Read".into()),
                    message_count: Some(2),
                    started_at: 120,
                    ended_at: None,
                    updated_at: 120,
                },
            )?;
            // Nested sub-agent launched by root_sub.
            upsert(
                c,
                &SubagentUpsert {
                    thread_id: "t1".into(),
                    node_id: "nested_sub".into(),
                    parent_node_id: Some("root_sub".into()),
                    source: SubagentSource::Command,
                    agent: Some("codex".into()),
                    model: Some("gpt-5.4".into()),
                    role: Some("Fix tests".into()),
                    subagent_type: None,
                    status: SubagentStatus::Completed,
                    prompt: Some("Fix tests".into()),
                    output: Some("all green".into()),
                    command: Some("codex exec \"Fix tests\"".into()),
                    tool_uses: None,
                    tokens: None,
                    last_tool: None,
                    message_count: Some(1),
                    started_at: 150,
                    ended_at: Some(200),
                    updated_at: 200,
                },
            )?;
            finish_running_ids(c, "t1", &["root_sub".into()], SubagentStatus::Completed, 250)?;

            let list = list_for_thread(c, "t1")?;
            assert_eq!(list.len(), 2);
            assert_eq!(list[0].id, "root_sub");
            assert_eq!(list[0].parent_node_id, None);
            assert_eq!(list[0].role, "Code Reviewer");
            assert_eq!(list[0].model.as_deref(), Some("claude-haiku-4-5"));
            assert_eq!(list[0].prompt.as_deref(), Some("Review parser.rs"));
            assert_eq!(list[0].tool_uses, Some(3));
            assert_eq!(list[0].tokens, Some(12_000));
            assert_eq!(list[0].message_count, 2);
            assert_eq!(list[0].status, SubagentStatus::Completed);
            assert_eq!(list[0].started_at, 100);
            assert_eq!(list[0].ended_at, Some(250));

            assert_eq!(list[1].id, "nested_sub");
            assert_eq!(list[1].parent_node_id.as_deref(), Some("root_sub"));
            assert_eq!(list[1].source, SubagentSource::Command);
            assert_eq!(list[1].agent.as_deref(), Some("codex"));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn derives_history_from_legacy_tool_calls() {
        let db = Db::open_in_memory().unwrap();
        db.call(|c| {
            c.execute(
                "INSERT INTO threads (id, agent, title, status, created_at, updated_at) VALUES ('legacy', 'claude_code', 'Old', 'done', 1, 1)",
                [],
            )?;
            chat::insert_tool_call(
                c,
                "tool_agent",
                "legacy",
                "Agent",
                &json!({"description": "Read a.txt", "subagent_type": "general-purpose", "prompt": "Read a.txt"}),
                10,
            )?;
            chat::finish_tool_call(
                c,
                "tool_agent",
                "hello\nagentId: ag_123 (use SendMessage)\n<usage>subagent_tokens: 29283\ntool_uses: 1\n</usage>",
                ToolStatus::Ok,
                &[],
                20,
            )?;
            chat::insert_tool_call(
                c,
                "tool_msg",
                "legacy",
                "SendMessage",
                &json!({"to": "ag_123", "message": "Also check b.txt"}),
                25,
            )?;
            chat::finish_tool_call(c, "tool_msg", "sent", ToolStatus::Ok, &[], 26)?;
            chat::insert_tool_call(
                c,
                "tool_cli",
                "legacy",
                "Bash",
                &json!({"command": "codex exec \"check lint\""}),
                30,
            )?;
            chat::finish_tool_call(c, "tool_cli", "ok", ToolStatus::Ok, &[], 40)?;

            let list = list_for_thread(c, "legacy")?;
            assert_eq!(list.len(), 2);
            assert_eq!(list[0].id, "tool_agent");
            assert_eq!(list[0].role, "Read a.txt");
            assert_eq!(list[0].tokens, Some(29_283));
            assert_eq!(list[0].tool_uses, Some(1));
            assert_eq!(list[0].message_count, 2);
            assert_eq!(list[0].prompt.as_deref(), Some("Also check b.txt"));
            assert_eq!(list[1].id, "tool_cli");
            assert_eq!(list[1].source, SubagentSource::Command);
            assert_eq!(list[1].agent.as_deref(), Some("codex"));
            Ok(())
        })
        .await
        .unwrap();
    }
}
