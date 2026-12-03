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
