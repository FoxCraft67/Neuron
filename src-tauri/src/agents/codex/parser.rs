//! Pure parser for `codex exec --json` (one process per turn).
//!
//! Events: `thread.started` (thread id, used to resume), `turn.started`, `item.started` / `item.completed`
//! (`command_execution`, `file_change`, `mcp_tool_call`, `web_search`, `reasoning`, `agent_message`, `error`),
//! `turn.completed` (usage) / `turn.failed`.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::agents::AdapterEvent;
use crate::agents::events::{DeltaChannel, PlanTaskStatus, ThreadStatus, TokenUsage};
use crate::agents::task_plan::{PlanTaskDraft, TaskPlanOp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemPhase {
    Started,
    Updated,
    Completed,
}

#[derive(Debug)]
pub struct CodexParser {
    /// Unique per turn: Codex item ids (`item_0`…) restart every turn.
    nonce: String,
    started: HashSet<String>,
}

fn u(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// `"C:\…\powershell.exe" -Command 'echo hi'` → `echo hi`.
pub fn display_command(raw: &str) -> String {
    for marker in ["-Command '", "-c '", "-lc '"] {
        if let Some(i) = raw.find(marker) {
            let inner = &raw[i + marker.len()..];
            return inner.strip_suffix('\'').unwrap_or(inner).to_string();
        }
    }
    raw.to_string()
}

/// Codex error payloads are often a JSON string with a nested `error.message`.
fn error_message(raw: &str) -> String {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| raw.to_string())
}

impl CodexParser {
    pub fn new(nonce: impl Into<String>) -> Self {
        Self { nonce: nonce.into(), started: HashSet::new() }
    }

    fn id(&self, item: &Value) -> String {
        format!("codex:{}:{}", self.nonce, item.get("id").and_then(Value::as_str).unwrap_or("?"))
    }

    pub fn feed(&mut self, line: &str) -> Vec<AdapterEvent> {
        let line = line.trim();
        if line.is_empty() {
            return Vec::new();
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return vec![AdapterEvent::Warning(format!(
                "ligne non JSON : {}",
                line.chars().take(200).collect::<String>()
            ))];
        };
        match v.get("type").and_then(Value::as_str) {
            Some("thread.started") => v
                .get("thread_id")
                .and_then(Value::as_str)
                .map(|id| vec![AdapterEvent::SessionInit { session_ref: id.to_string(), model: None }])
                .unwrap_or_default(),
            Some("turn.started") => vec![AdapterEvent::Status { status: ThreadStatus::Thinking, detail: None }],
            Some("item.started") => v.get("item").map(|i| self.on_item(i, ItemPhase::Started)).unwrap_or_default(),
            Some("item.updated") => v.get("item").map(|i| self.on_item(i, ItemPhase::Updated)).unwrap_or_default(),
            Some("item.completed") => v.get("item").map(|i| self.on_item(i, ItemPhase::Completed)).unwrap_or_default(),
            Some("turn.completed") => {
                let usage = v.get("usage").cloned().unwrap_or(Value::Null);
                let input = u(&usage, "input_tokens");
                let cached = u(&usage, "cached_input_tokens");
                vec![AdapterEvent::TurnComplete {
                    usage: TokenUsage {
                        input: input.saturating_sub(cached),
                        // `output_tokens` already includes the reasoning tokens.
                        output: u(&usage, "output_tokens"),
                        cache_read: cached,
                        cache_write: u(&usage, "cache_write_input_tokens"),
                        cost_usd: 0.0,
                    },
                    duration_ms: None,
                    error: None,
                }]
            }
            Some("turn.failed") => vec![AdapterEvent::TurnComplete {
                usage: TokenUsage::default(),
                duration_ms: None,
                error: Some(error_message(
                    v.pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or(crate::i18n::pick("Échec du tour Codex", "Codex turn failed")),
                )),
            }],
            Some("error") => vec![AdapterEvent::Warning(
                v.get("message").and_then(Value::as_str).map(error_message).unwrap_or_default(),
            )],
            _ => Vec::new(),
        }
    }

    fn tool(&mut self, id: String, name: &str, input: Value) -> Vec<AdapterEvent> {
        if self.started.insert(id.clone()) {
            vec![AdapterEvent::ToolCallStart { id, name: name.to_string(), input, parent_id: None }]
        } else {
            Vec::new()
        }
    }

    fn on_item(&mut self, item: &Value, phase: ItemPhase) -> Vec<AdapterEvent> {
        let id = self.id(item);
        let completed = phase == ItemPhase::Completed;
        let failed = item.get("status").and_then(Value::as_str) == Some("failed");
        let kind = item.get("type").and_then(Value::as_str);
        if phase == ItemPhase::Updated && kind != Some("todo_list") {
            return Vec::new();
        }
        match kind {
            Some("command_execution") => {
                let command = display_command(item.get("command").and_then(Value::as_str).unwrap_or(""));
                let mut out = self.tool(id.clone(), "Shell", json!({ "command": command }));
                if completed {
                    let exit = item.get("exit_code").and_then(Value::as_i64);
                    out.push(AdapterEvent::ToolCallResult {
                        id,
                        output: item.get("aggregated_output").and_then(Value::as_str).unwrap_or("").to_string(),
                        is_error: failed || exit.is_some_and(|c| c != 0),
                    });
                    out.push(AdapterEvent::Status { status: ThreadStatus::Thinking, detail: None });
                }
                out
            }
            Some("file_change") => {
                let mut out = self.tool(
                    id.clone(),
                    "FileChange",
                    json!({ "changes": item.get("changes").cloned().unwrap_or(Value::Null) }),
                );
                if completed {
                    let summary = item
                        .get("changes")
                        .and_then(Value::as_array)
                        .map(|cs| {
                            cs.iter()
                                .filter_map(|c| {
                                    Some(format!("{} {}", c.get("kind")?.as_str()?, c.get("path")?.as_str()?))
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default();
                    out.push(AdapterEvent::ToolCallResult { id, output: summary, is_error: failed });
                }
                out
            }
            Some("mcp_tool_call") => {
                let name = format!(
                    "{}.{}",
                    item.get("server").and_then(Value::as_str).unwrap_or("mcp"),
                    item.get("tool").and_then(Value::as_str).unwrap_or("outil")
                );
                let mut out = self.tool(id.clone(), &name, item.get("arguments").cloned().unwrap_or(Value::Null));
                if completed {
                    let err = item.get("error").filter(|e| !e.is_null());
                    let res = item.get("result").filter(|r| !r.is_null());
                    let output = if let Some(e) = err {
                        e.get("message")
                            .and_then(Value::as_str)
                            .or_else(|| e.as_str())
                            .map(str::to_string)
                            .unwrap_or_else(|| e.to_string())
                    } else if let Some(r) = res {
                        r.get("content")
                            .and_then(Value::as_array)
                            .map(|blocks| {
                                blocks
                                    .iter()
                                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .filter(|s| !s.is_empty())
                            .or_else(|| r.as_str().map(str::to_string))
                            .unwrap_or_else(|| r.to_string())
                    } else {
                        String::new()
                    };
                    out.push(AdapterEvent::ToolCallResult { id, output, is_error: failed || err.is_some() });
                }
                out
            }
            Some("web_search") => {
                let mut out = self.tool(id.clone(), "WebSearch", json!({ "query": item.get("query") }));
                if completed {
                    out.push(AdapterEvent::ToolCallResult { id, output: String::new(), is_error: false });
                }
                out
            }
            Some("todo_list") => {
                let raw_items = item.get("items").cloned().unwrap_or(Value::Null);
                let mut out = self.tool(id.clone(), "todo_list", json!({ "items": raw_items }));
                let mut drafts = Vec::new();
                if let Some(entries) = item.get("items").and_then(Value::as_array) {
                    let mut saw_current = false;
                    for entry in entries {
                        let Some(text) =
                            entry.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                        else {
                            continue;
                        };
                        let done = entry.get("completed").and_then(Value::as_bool).unwrap_or(false);
                        // Codex has no in-progress state: the first non-completed item is the current one.
                        let status = if done {
                            PlanTaskStatus::Completed
                        } else if !saw_current && !failed {
                            saw_current = true;
                            PlanTaskStatus::InProgress
                        } else {
                            PlanTaskStatus::Pending
                        };
                        drafts.push(PlanTaskDraft { id: None, title: text.to_string(), active_label: None, status });
                    }
                }
                if !drafts.is_empty() {
                    out.push(AdapterEvent::TaskPlan(TaskPlanOp::ReplaceList(drafts)));
                }
                if completed {
                    out.push(AdapterEvent::ToolCallResult { id, output: String::new(), is_error: failed });
                }
                out
            }
            Some(kind @ ("agent_message" | "reasoning")) if completed => {
                let text = item.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                if text.trim().is_empty() {
                    return Vec::new();
                }
                let channel = if kind == "agent_message" { DeltaChannel::Text } else { DeltaChannel::Thinking };
                vec![
                    AdapterEvent::TextDelta { item_id: id.clone(), channel, text: text.clone() },
                    AdapterEvent::BlockCompleted { item_id: id, channel, text },
                ]
            }
            Some("error") if completed => {
                vec![AdapterEvent::Warning(item.get("message").and_then(Value::as_str).unwrap_or("").to_string())]
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(fixture: &str) -> Vec<AdapterEvent> {
        let mut p = CodexParser::new("n");
        fixture.lines().flat_map(|l| p.feed(l)).collect()
    }

    #[test]
    fn parses_commands_message_and_usage() {
        let events = run(include_str!("fixtures/turn_tools.jsonl"));
        assert!(matches!(&events[0], AdapterEvent::SessionInit { session_ref, .. } if !session_ref.is_empty()));
        let commands: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::ToolCallStart { input, .. } => input["command"].as_str().map(str::to_string),
                _ => None,
            })
            .collect();
        assert_eq!(commands[0], "echo neuron-probe");
        assert!(events.iter().any(|e| matches!(e, AdapterEvent::ToolCallResult { output, is_error: false, .. } if output.contains("neuron-probe"))));
        assert!(events.iter().any(|e| matches!(e, AdapterEvent::BlockCompleted { text, .. } if text == "DONE")));
        let usage = events.iter().find_map(|e| match e {
            AdapterEvent::TurnComplete { usage, error: None, .. } => Some(*usage),
            _ => None,
        });
        let usage = usage.expect("turn completed");
        assert_eq!(usage.cache_read, 28416);
        assert_eq!(usage.input, 43345 - 28416);
    }

    #[test]
    fn failed_turn_extracts_message() {
        let events = run(include_str!("fixtures/turn_failed.jsonl"));
        let err = events.iter().find_map(|e| match e {
            AdapterEvent::TurnComplete { error: Some(e), .. } => Some(e.clone()),
            _ => None,
        });
        assert!(err.expect("error").contains("not supported"), "nested message is extracted");
    }

    #[test]
    fn command_display() {
        assert_eq!(display_command(r#""C:\ps.exe" -Command 'npm test'"#), "npm test");
        assert_eq!(display_command("ls -la"), "ls -la");
    }

    #[test]
    fn todo_list_tracks_progress_across_started_updated_completed() {
        use crate::agents::task_plan::TaskPlanTracker;

        let mut p = CodexParser::new("n");
        let mut tracker = TaskPlanTracker::default();

        let started = p.feed(r#"{"type":"item.started","item":{"id":"item_1","type":"todo_list","items":[{"text":"Write a.txt","completed":false},{"text":"Write b.txt","completed":false},{"text":"List files","completed":false}]}}"#);
        assert!(started.iter().any(|e| matches!(e, AdapterEvent::ToolCallStart { id, name, .. } if id == "codex:n:item_1" && name == "todo_list")));
        for ev in started {
            if let AdapterEvent::TaskPlan(op) = ev {
                tracker.apply(op, 1000);
            }
        }
        assert_eq!(tracker.tasks().len(), 3);
        assert_eq!(tracker.tasks()[0].status, PlanTaskStatus::InProgress);
        assert_eq!(tracker.tasks()[0].started_at, Some(1000));
        assert_eq!(tracker.tasks()[1].status, PlanTaskStatus::Pending);
        assert_eq!(tracker.tasks()[2].status, PlanTaskStatus::Pending);

        let updated = p.feed(r#"{"type":"item.updated","item":{"id":"item_1","type":"todo_list","items":[{"text":"Write a.txt","completed":true},{"text":"Write b.txt","completed":false},{"text":"List files","completed":false}]}}"#);
        // No duplicate ToolCallStart for the same item id.
        assert!(!updated.iter().any(|e| matches!(e, AdapterEvent::ToolCallStart { .. })));
        for ev in updated {
            if let AdapterEvent::TaskPlan(op) = ev {
                tracker.apply(op, 3000);
            }
        }
        assert_eq!(tracker.tasks()[0].status, PlanTaskStatus::Completed);
        assert_eq!((tracker.tasks()[0].started_at, tracker.tasks()[0].ended_at), (Some(1000), Some(3000)));
        assert_eq!(tracker.tasks()[1].status, PlanTaskStatus::InProgress);
        assert_eq!(tracker.tasks()[1].started_at, Some(3000));

        let completed = p.feed(r#"{"type":"item.completed","item":{"id":"item_1","type":"todo_list","items":[{"text":"Write a.txt","completed":true},{"text":"Write b.txt","completed":true},{"text":"List files","completed":true}]}}"#);
        assert!(
            completed.iter().any(
                |e| matches!(e, AdapterEvent::ToolCallResult { id, is_error: false, .. } if id == "codex:n:item_1")
            )
        );
        for ev in completed {
            if let AdapterEvent::TaskPlan(op) = ev {
                tracker.apply(op, 6000);
            }
        }
        assert!(tracker.tasks().iter().all(|t| t.status == PlanTaskStatus::Completed));
        assert_eq!((tracker.tasks()[1].started_at, tracker.tasks()[1].ended_at), (Some(3000), Some(6000)));
    }
}
