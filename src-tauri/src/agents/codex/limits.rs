//! Codex subscription limits. `codex exec --json` doesn't stream them, but Codex writes them in its session
//! file (`$CODEX_HOME/sessions/YYYY/MM/DD/rollout-…-<thread_id>.jsonl`, `token_count` events):
//! `rate_limits.primary` / `secondary` = `{ used_percent, window_minutes, resets_at (s) }`.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agents::RateLimitWindow;

pub fn codex_home() -> Option<PathBuf> {
    match std::env::var_os("CODEX_HOME") {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(|h| PathBuf::from(h).join(".codex")),
    }
}

/// Window name shared with Claude's (`five_hour`, `seven_day`) plus `thirty_day` / `<n>_min`.
pub fn window_name(minutes: u64) -> String {
    match minutes {
        300 => "five_hour".into(),
        10_080 => "seven_day".into(),
        43_200 => "thirty_day".into(),
        n => format!("{n}_min"),
    }
}

/// Windows from a `rate_limits` object written at `at` (Unix ms, for relative reset times).
pub fn parse_rate_limits(limits: &Value, at: i64) -> Vec<RateLimitWindow> {
    ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let w = limits.get(*key)?;
            let used = w.get("used_percent")?.as_f64()?;
            let minutes = w.get("window_minutes")?.as_u64()?;
            let resets_at = w
                .get("resets_at")
                .and_then(Value::as_i64)
                .map(|s| s * 1000)
                .or_else(|| w.get("resets_in_seconds").and_then(Value::as_i64).map(|s| at + s * 1000));
            Some(RateLimitWindow {
                window: window_name(minutes),
                utilization: (used / 100.0).clamp(0.0, 1.0),
                resets_at,
                ..Default::default()
            })
        })
        .collect()
}

/// Session file of a Codex thread (newest days first; bounded walk).
fn find_session(root: &Path, thread_id: &str) -> Option<PathBuf> {
    let suffix = format!("{thread_id}.jsonl");
    let mut dirs = vec![root.to_path_buf()];
    for _depth in 0..4 {
        let mut next = Vec::new();
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
            for entry in entries.into_iter().take(400) {
                let path = entry.path();
                if path.is_dir() {
                    next.push(path);
                } else if path.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&suffix)) {
                    return Some(path);
                }
            }
        }
        dirs = next;
    }
    None
}

/// Limits of one session-file line (`token_count` event) and when Codex wrote them (Unix ms).
pub fn from_log_line(line: &str) -> Option<(i64, Vec<RateLimitWindow>)> {
    if !line.contains("\"rate_limits\"") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    let limits = value.pointer("/payload/rate_limits").or_else(|| value.get("rate_limits"))?;
    let at = value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(crate::agents::antigravity::quota::parse_rfc3339)
        .unwrap_or_else(crate::util::now_ms);
    let windows = parse_rate_limits(limits, at);
    (!windows.is_empty()).then_some((at, windows))
}

/// Context window usage read from a Codex rollout `token_count` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodexContextUsage {
    pub used_tokens: i64,
    pub window_tokens: Option<i64>,
}

/// Latest rate limits and context usage recorded for a Codex thread.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThreadSnapshot {
    pub limits: Option<Vec<RateLimitWindow>>,
    pub context: Option<CodexContextUsage>,
}

/// Context usage of one Codex rollout line (`event_msg` with `payload.type == "token_count"`).
///
/// `info.last_token_usage.input_tokens` already includes `cached_input_tokens` in Codex / OpenAI usage payloads;
/// `info.model_context_window` carries the active window size.
pub fn context_from_log_line(line: &str) -> Option<CodexContextUsage> {
    if !line.contains("\"token_count\"") || !line.contains("\"last_token_usage\"") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    if value.get("type").and_then(Value::as_str) != Some("event_msg") {
        return None;
    }
    let payload = value.get("payload")?;
    if payload.get("type").and_then(Value::as_str) != Some("token_count") {
        return None;
    }
    let info = payload.get("info")?;
    let last = info.get("last_token_usage")?;
    let input = last.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let cached = last.get("cached_input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let used = input.max(cached);
    if used == 0 {
        return None;
    }
    let window_tokens = info.get("model_context_window").and_then(Value::as_i64).filter(|&w| w > 0);
    Some(CodexContextUsage { used_tokens: i64::try_from(used).unwrap_or(i64::MAX), window_tokens })
}

fn read_snapshot_in(root: &Path, thread_id: &str) -> ThreadSnapshot {
    let Some(file) = find_session(root, thread_id) else {
        return ThreadSnapshot::default();
    };
    let Ok(text) = std::fs::read_to_string(file) else {
        return ThreadSnapshot::default();
    };
    let limits = text.lines().rev().find_map(from_log_line).map(|(_, windows)| windows);
    let context = text.lines().rev().find_map(context_from_log_line);
    ThreadSnapshot { limits, context }
}

/// Latest limits and context usage recorded for a Codex thread, if any.
pub fn read_thread_snapshot(thread_id: &str) -> ThreadSnapshot {
    let Some(home) = codex_home() else {
        return ThreadSnapshot::default();
    };
    read_snapshot_in(&home.join("sessions"), thread_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_primary_and_secondary() {
        let v: Value = serde_json::from_str(
            r#"{"primary":{"used_percent":42.0,"window_minutes":300,"resets_at":1800000000},
                "secondary":{"used_percent":7.5,"window_minutes":10080,"resets_at":1800500000},"credits":null}"#,
        )
        .unwrap();
        let w = parse_rate_limits(&v, 0);
        assert_eq!(w.len(), 2);
        assert_eq!((w[0].window.as_str(), w[0].resets_at), ("five_hour", Some(1_800_000_000_000)));
        assert!((w[0].utilization - 0.42).abs() < 1e-9);
        assert_eq!(w[1].window, "seven_day");
        let free: Value = serde_json::from_str(
            r#"{"primary":{"used_percent":1.0,"window_minutes":43200,"resets_at":1},"secondary":null}"#,
        )
        .unwrap();
        assert_eq!(parse_rate_limits(&free, 0)[0].window, "thirty_day");
        let relative: Value =
            serde_json::from_str(r#"{"primary":{"used_percent":5,"window_minutes":300,"resets_in_seconds":60}}"#)
                .unwrap();
        assert_eq!(parse_rate_limits(&relative, 1_000)[0].resets_at, Some(61_000));
    }

    #[test]
    fn limits_of_a_log_line() {
        let line = r#"{"timestamp":"1970-01-01T00:00:10Z","type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{"primary":{"used_percent":20,"window_minutes":10080,"resets_in_seconds":5}}}}"#;
        let (at, w) = from_log_line(line).unwrap();
        assert_eq!((at, w[0].window.as_str(), w[0].resets_at), (10_000, "seven_day", Some(15_000)));
        assert!(from_log_line(r#"{"type":"event_msg","payload":{"type":"agent_message"}}"#).is_none());
    }

    #[test]
    fn finds_the_thread_file() {
        let root = std::env::temp_dir().join(format!("neuron-codex-{}", uuid::Uuid::new_v4().simple()));
        let day = root.join("2026").join("11").join("22");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(
            day.join("rollout-2026-11-22T10-00-00-abc123.jsonl"),
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":10,\"window_minutes\":300,\"resets_at\":5}}}}\n",
        )
        .unwrap();
        assert!(find_session(&root, "abc123").is_some());
        assert!(find_session(&root, "zzz").is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reads_context_usage_from_rollout_token_count() {
        let root = std::env::temp_dir().join(format!("neuron-codex-ctx-{}", uuid::Uuid::new_v4().simple()));
        let day = root.join("2026").join("12").join("03");
        std::fs::create_dir_all(&day).unwrap();
        let rollout = concat!(
            "{\"timestamp\":\"2026-12-03T10:00:00Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"th-ctx\"}}\n",
            "{\"timestamp\":\"2026-12-03T10:01:00Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"total_token_usage\":{\"input_tokens\":40000,\"cached_input_tokens\":20000,\"output_tokens\":500},\"last_token_usage\":{\"input_tokens\":18400,\"cached_input_tokens\":12000,\"output_tokens\":210},\"model_context_window\":258400}}}\n",
            "{\"timestamp\":\"2026-12-03T10:02:00Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"total_token_usage\":{\"input_tokens\":190000,\"cached_input_tokens\":140000,\"output_tokens\":1500},\"last_token_usage\":{\"input_tokens\":152300,\"cached_input_tokens\":110000,\"output_tokens\":420},\"model_context_window\":258400},\"rate_limits\":{\"primary\":{\"used_percent\":15,\"window_minutes\":300,\"resets_at\":1800000000}}}}\n",
            // A trailing token_count with null info (rate-limit-only update) must not erase the last real usage.
            "{\"timestamp\":\"2026-12-03T10:02:05Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":null,\"rate_limits\":{\"primary\":{\"used_percent\":16,\"window_minutes\":300,\"resets_at\":1800000000}}}}\n",
        );
        std::fs::write(day.join("rollout-2026-12-03T10-00-00-th-ctx.jsonl"), rollout).unwrap();

        let snap = read_snapshot_in(&root, "th-ctx");
        assert_eq!(snap.context, Some(CodexContextUsage { used_tokens: 152_300, window_tokens: Some(258_400) }));
        assert_eq!(snap.limits.as_ref().map(|w| w.len()), Some(1));
        assert!(
            context_from_log_line(r#"{"type":"event_msg","payload":{"type":"token_count","info":null}}"#).is_none()
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
