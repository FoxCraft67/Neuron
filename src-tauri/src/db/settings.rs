//! Key/value settings (values are JSON).

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::error::AppResult;

pub fn get(conn: &Connection, key: &str) -> AppResult<Option<Value>> {
    let raw: Option<String> =
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?;
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
}

pub fn set(conn: &Connection, key: &str, value: &Value) -> AppResult<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value.to_string()],
    )?;
    Ok(())
}

pub fn delete(conn: &Connection, key: &str) -> AppResult<()> {
    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
    Ok(())
}

/// Latest Claude subscription windows reported by `rate_limit_event`.
pub const CLAUDE_RATE_LIMITS: &str = "claude.rate_limits";

/// Subscription windows reported by an agent (Claude: `rate_limit_event`; Codex: its session files).
#[cfg(feature = "desktop")]
pub fn rate_limits_key(agent: crate::agents::events::AgentKind) -> String {
    match agent {
        crate::agents::events::AgentKind::ClaudeCode => CLAUDE_RATE_LIMITS.to_string(),
        other => format!("{}.rate_limits", other.as_str()),
    }
}
/// Last working directory used to create a thread.
pub const LAST_CWD: &str = "threads.last_cwd";

/// Observed auto-compaction threshold (% of context window), per model id (`{ "<model>": 97 }`).
#[cfg(feature = "desktop")]
pub const AUTO_COMPACT_PERCENT: &str = "context.auto_compact_percent";

#[cfg(feature = "desktop")]
pub fn auto_compact_percents(conn: &Connection) -> AppResult<std::collections::HashMap<String, u8>> {
    let Some(Value::Object(map)) = get(conn, AUTO_COMPACT_PERCENT)? else {
        return Ok(std::collections::HashMap::new());
    };
    Ok(map
        .into_iter()
        .filter_map(|(k, v)| {
            let pct = v.as_u64().and_then(|n| u8::try_from(n).ok()).filter(|&n| (1..=100).contains(&n))?;
            Some((k, pct))
        })
        .collect())
}

#[cfg(feature = "desktop")]
pub fn auto_compact_percent_for(conn: &Connection, model: &str) -> AppResult<Option<u8>> {
    Ok(auto_compact_percents(conn)?.get(model).copied())
}

#[cfg(feature = "desktop")]
pub fn record_auto_compact_percent(conn: &Connection, model: &str, percent: u8) -> AppResult<()> {
    let percent = percent.clamp(1, 100);
    let mut map = match get(conn, AUTO_COMPACT_PERCENT)? {
        Some(Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    map.insert(model.to_string(), Value::from(percent));
    set(conn, AUTO_COMPACT_PERCENT, &Value::Object(map))
}

/// Built-in default tools reported by Claude Code's `system/init` (excluding MCP and Task* plan tools).
pub const CLAUDE_DEFAULT_TOOLS: &str = "claude.default_tools";

/// Claude Code's built-in tools as reported by a session launched WITHOUT `--tools` (only such a session lists the
/// real defaults), and the CLI version that reported them: another version → forgotten, learnt again next session.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClaudeDefaultTools {
    pub version: Option<String>,
    pub tools: Vec<String>,
}

pub fn claude_default_tools(conn: &Connection) -> AppResult<Option<ClaudeDefaultTools>> {
    Ok(get(conn, CLAUDE_DEFAULT_TOOLS)?.and_then(|v| serde_json::from_value(v).ok()))
}

/// Tools reported by a session's `system/init`. None known → they are the real defaults (that session was launched
/// without `--tools`): remember them. Known for another CLI version → forget them (the next session learns again).
/// Known for this version → the session ran with our own `--tools` list: nothing to learn.
pub fn learn_claude_default_tools(conn: &Connection, tools: Vec<String>, version: Option<String>) -> AppResult<()> {
    match claude_default_tools(conn)? {
        None => set(conn, CLAUDE_DEFAULT_TOOLS, &serde_json::to_value(ClaudeDefaultTools { version, tools })?),
        Some(known) if known.version != version => delete(conn, CLAUDE_DEFAULT_TOOLS),
        Some(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use serde_json::json;

    #[tokio::test]
    async fn roundtrip() {
        let db = Db::open_in_memory().unwrap();
        db.call(|c| {
            assert!(get(c, "x")?.is_none());
            set(c, "x", &json!({"a": 1}))?;
            set(c, "x", &json!({"a": 2}))?;
            assert_eq!(get(c, "x")?, Some(json!({"a": 2})));
            Ok(())
        })
        .await
        .unwrap();
    }
}

#[cfg(test)]
mod claude_default_tools_tests {
    use super::*;
    use crate::db::Db;

    #[tokio::test]
    async fn learns_keeps_then_forgets_on_a_new_cli_version() {
        let db = Db::open_in_memory().unwrap();
        db.call(|c| {
            let v = |s: &str| Some(s.to_string());
            let tools = |l: &[&str]| l.iter().map(|t| t.to_string()).collect::<Vec<_>>();
            learn_claude_default_tools(c, tools(&["Bash", "Read", "Write"]), v("2.1.333"))?;
            // A session launched with our `--tools` list (same version) teaches nothing.
            learn_claude_default_tools(c, tools(&["Bash"]), v("2.1.333"))?;
            assert_eq!(
                claude_default_tools(c)?,
                Some(ClaudeDefaultTools { version: v("2.1.333"), tools: tools(&["Bash", "Read", "Write"]) })
            );
            // Claude Code updated: forgotten, so the next session runs without `--tools` and learns the new list.
            learn_claude_default_tools(c, tools(&["Bash", "Read", "Write"]), v("2.2.0"))?;
            assert_eq!(claude_default_tools(c)?, None);
            learn_claude_default_tools(c, tools(&["Bash", "Read", "Write", "NewTool"]), v("2.2.0"))?;
            assert_eq!(claude_default_tools(c)?.map(|k| k.tools.len()), Some(4));
            Ok(())
        })
        .await
        .unwrap();
    }
}
