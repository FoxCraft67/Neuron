//! Claude Code subscription quota refresh via `claude --print /usage`.
//!
//! Claude Code's local `.jsonl` session logs do not record rate-limit windows; during interactive chats Neuron learns
//! them from `rate_limit_event` stream messages. Running `claude --print /usage --output-format stream-json --verbose
//! --no-session-persistence --strict-mcp-config --mcp-config={"mcpServers":{}}` invokes the local `/usage` command
//! (0 tokens, 0 API cost, no session saved, no MCP servers started) and emits `usage_report.rate_limits.limits`, so
//! usage from outside Neuron (claude.ai, terminal, another device) and window resets stay fresh on the dashboard.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use serde_json::Value;

use crate::agents::RateLimitWindow;
use crate::agents::antigravity::quota::{QUOTAS_CHANGED_EVENT, parse_rfc3339};
use crate::agents::events::AgentKind;
use crate::agents::process::{command, spawn_error};
use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::events::{self, EventSink};
use crate::util::now_ms;

const RUN_TIMEOUT: Duration = Duration::from_secs(30);
/// Background and on-demand refreshes are skipped when the last report/attempt is more recent than this.
const MIN_REFRESH_MS: i64 = 60_000;

static REFRESHING: AtomicBool = AtomicBool::new(false);
static LAST_REFRESH: AtomicI64 = AtomicI64::new(0);

pub fn binary() -> String {
    std::env::var("NEURON_CLAUDE_BIN").unwrap_or_else(|_| "claude".into())
}

/// Record that Claude Code's rate limits were just updated (e.g. from a live `rate_limit_event`).
pub fn mark_fresh() {
    LAST_REFRESH.store(now_ms(), Ordering::Relaxed);
}

fn capitalize_first(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") || trimmed.eq_ignore_ascii_case("all_models") {
        return None;
    }
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

/// Maps a `usage_report.rate_limits.limits[]` entry (`kind`, `group`, `scope`) to `(window, model_group)`.
fn map_usage_limit(kind: &str, group_raw: &str, scope: Option<&str>) -> Option<(String, Option<String>)> {
    let window =
        if group_raw == "session" || kind == "session" || kind.starts_with("five_hour") || kind.starts_with("session_")
        {
            "five_hour".to_string()
        } else if group_raw == "weekly" || kind.starts_with("weekly") || kind.starts_with("seven_day") {
            "seven_day".to_string()
        } else if group_raw == "monthly" || kind.starts_with("monthly") || kind.starts_with("thirty_day") {
            "thirty_day".to_string()
        } else if !kind.is_empty() {
            kind.to_string()
        } else {
            return None;
        };

    let model_group = scope.and_then(capitalize_first).or_else(|| {
        for prefix in ["weekly_", "seven_day_", "five_hour_", "session_", "monthly_", "thirty_day_"] {
            if let Some(rest) = kind.strip_prefix(prefix) {
                return capitalize_first(rest);
            }
        }
        None
    });

    Some((window, model_group))
}

fn parse_limit_entry(entry: &Value) -> Option<RateLimitWindow> {
    let percent = entry.get("percent").and_then(Value::as_f64)?;
    let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("");
    let group_raw = entry.get("group").and_then(Value::as_str).unwrap_or("");
    let scope = entry.get("scope").and_then(Value::as_str);
    let (window, group) = map_usage_limit(kind, group_raw, scope)?;
    let resets_at = entry
        .get("resets_at")
        .and_then(|v| v.as_str().and_then(parse_rfc3339).or_else(|| v.as_i64().map(|secs| secs * 1000)))
        .filter(|t| *t > 0);
    Some(RateLimitWindow {
        window,
        utilization: (percent / 100.0).clamp(0.0, 1.0),
        resets_at,
        group,
        models: Vec::new(),
    })
}

/// Subscription windows from an assistant message carrying `usage_report.rate_limits.limits`.
pub fn windows_from_usage_report(value: &Value) -> Vec<RateLimitWindow> {
    let Some(limits) = value.pointer("/usage_report/rate_limits/limits").and_then(Value::as_array) else {
        return Vec::new();
    };
    limits.iter().filter_map(parse_limit_entry).collect()
}

/// Extracts subscription windows from a `claude --print /usage --output-format stream-json --verbose` stdout stream.
pub fn parse_stream(stdout: &str) -> Vec<RateLimitWindow> {
    let mut found = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || (!trimmed.contains("\"usage_report\"") && !trimmed.contains("\"rate_limit_event\"")) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let list = windows_from_usage_report(&value);
        if !list.is_empty() {
            found = list;
        } else if value.get("type").and_then(Value::as_str) == Some("rate_limit_event") {
            let fallback = super::parser::parse_rate_limit_event(&value);
            if !fallback.is_empty() {
                found = fallback;
            }
        }
    }
    found
}

/// Text of the local command's answer in the same stream (what `/usage` shows in a chat).
fn command_text(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .filter(|l| l.contains("\"local_command\""))
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .filter(|v| v.get("local_command").and_then(Value::as_str).is_some_and(|n| !n.is_empty()))
        .find_map(|v| v.get("result").and_then(Value::as_str).map(|t| t.trim().to_string()))
        .filter(|t| !t.is_empty())
}

/// Answer of `claude --print /usage`.
pub struct UsageReport {
    pub windows: Vec<RateLimitWindow>,
    pub text: Option<String>,
}

/// Runs `claude --print /usage` without saving a session or launching MCP servers (0 tokens, 0 API cost).
pub async fn run(cwd: &Path) -> AppResult<UsageReport> {
    let bin = binary();
    let args: Vec<String> = [
        "--print",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--strict-mcp-config",
        r#"--mcp-config={"mcpServers":{}}"#,
        "/usage",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let child = command(&bin, &args, cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| spawn_error(&bin, e))?;
    let output = tokio::time::timeout(RUN_TIMEOUT, child.wait_with_output()).await.map_err(|_| {
        let secs = RUN_TIMEOUT.as_secs();
        AppError::Other(crate::tr!(
            "claude /usage n'a pas répondu en {secs} s",
            "claude /usage did not answer within {secs} s"
        ))
    })??;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let windows = parse_stream(&stdout);
    if !windows.is_empty() || output.status.success() {
        return Ok(UsageReport { windows, text: command_text(&stdout) });
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(crate::i18n::pick("réponse illisible", "unreadable answer"));
    Err(AppError::Other(crate::tr!("claude /usage : {}", "claude /usage: {}", detail.trim())))
}

/// `/usage` typed while the chat's agent works: answered by a separate process, because the session would only run
/// it after the current turn.
pub async fn run_for_chat(db: &Db, events: &dyn EventSink) -> AppResult<String> {
    let report = run(&std::env::temp_dir()).await?;
    store(db, events, report.windows).await;
    report.text.ok_or_else(|| {
        AppError::Other(crate::tr!("claude /usage : réponse illisible", "claude /usage: unreadable answer"))
    })
}

/// Save `/usage` windows and tell the UI.
pub async fn store(db: &Db, events: &dyn EventSink, windows: Vec<RateLimitWindow>) {
    if windows.is_empty() {
        return;
    }
    mark_fresh();
    let saved =
        db.call(move |c| crate::db::providers::store_live_windows(c, AgentKind::ClaudeCode, &windows, now_ms())).await;
    match saved {
        Ok(()) => events::emit(events, QUOTAS_CHANGED_EVENT, &()),
        Err(err) => tracing::warn!(%err, "claude quota not saved"),
    }
}

/// Background refresh (at startup, periodically, and when opening Home). Silent when `claude` is missing or logged out.
pub async fn refresh(db: Db, events: Arc<dyn EventSink>) {
    if now_ms() - LAST_REFRESH.load(Ordering::Relaxed) < MIN_REFRESH_MS || REFRESHING.swap(true, Ordering::AcqRel) {
        return;
    }
    struct ResetRefreshing;
    impl Drop for ResetRefreshing {
        fn drop(&mut self) {
            REFRESHING.store(false, Ordering::Release);
        }
    }
    let _guard = ResetRefreshing;
    let cwd = std::env::temp_dir();
    match run(&cwd).await {
        Ok(report) if !report.windows.is_empty() => store(&db, events.as_ref(), report.windows).await,
        Ok(_) => {
            mark_fresh();
            tracing::debug!("claude /usage returned no rate limit windows");
        }
        Err(err) => {
            mark_fresh();
            tracing::debug!(%err, "claude quota unavailable");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL_COMMAND: &str = include_str!("fixtures/local_command.jsonl");

    #[test]
    fn parses_usage_report_stream() {
        let windows = parse_stream(LOCAL_COMMAND);
        assert_eq!(windows.len(), 2);
        let session = windows.iter().find(|w| w.window == "five_hour").unwrap();
        assert!((session.utilization - 0.02).abs() < 1e-9);
        assert_eq!(session.group, None);
        assert_eq!(session.resets_at, parse_rfc3339("2026-11-23T21:00:00.520226+00:00"));

        let weekly = windows.iter().find(|w| w.window == "seven_day").unwrap();
        assert!((weekly.utilization - 0.25).abs() < 1e-9);
        assert_eq!(weekly.group, None);
        assert_eq!(weekly.resets_at, parse_rfc3339("2026-11-24T23:00:00.520251+00:00"));
    }

    #[test]
    fn reads_the_command_text() {
        let text = command_text(LOCAL_COMMAND).unwrap();
        assert!(text.contains("Current session: 2% used"));
        assert_eq!(command_text(r#"{"type":"result","result":"plain answer"}"#), None);
    }

    #[test]
    fn parses_model_scoped_and_clamped_limits() {
        let v = serde_json::json!({
            "usage_report": {
                "rate_limits": {
                    "limits": [
                        {"kind": "session", "group": "session", "percent": 100, "resets_at": "2026-12-11T22:40:00+00:00", "scope": null},
                        {"kind": "weekly_sonnet", "group": "weekly", "percent": 42.5, "resets_at": null, "scope": null},
                        {"kind": "weekly_opus", "group": "weekly", "percent": 115, "resets_at": "2026-12-16T00:00:00Z", "scope": "opus"}
                    ]
                }
            }
        });
        let w = windows_from_usage_report(&v);
        assert_eq!(w.len(), 3);
        assert_eq!((w[0].window.as_str(), w[0].utilization, w[0].group.as_deref()), ("five_hour", 1.0, None));
        assert_eq!(
            (w[1].window.as_str(), w[1].utilization, w[1].group.as_deref()),
            ("seven_day", 0.425, Some("Sonnet"))
        );
        assert_eq!(w[1].resets_at, None);
        assert_eq!((w[2].window.as_str(), w[2].utilization, w[2].group.as_deref()), ("seven_day", 1.0, Some("Opus")));
        assert!(w[2].resets_at.is_some());
    }
}
