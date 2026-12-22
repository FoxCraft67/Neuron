//! Pure parser for Claude Code `--output-format stream-json --verbose --include-partial-messages` output.
//! One line in → zero or more [`AdapterEvent`]s out. No I/O, fully unit-tested against captured sessions.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::agents::events::{DeltaChannel, PlanTaskStatus, SubagentStatus, ThreadStatus, TokenUsage};
use crate::agents::task_plan::{PlanTaskDraft, TaskPlanOp, parse_status};
use crate::agents::{AdapterEvent, BackgroundTaskStatus, RateLimitWindow};

/// Parsed `<task-notification>` block injected by Claude Code when a background task finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTaskNotification {
    pub task_id: Option<String>,
    pub tool_use_id: Option<String>,
    pub output_file: Option<String>,
    pub status: BackgroundTaskStatus,
    pub summary: Option<String>,
}

fn xml_tag(block: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)? + start;
    let value = block[start..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Shell command that stops processes (`Stop-Process`, `taskkill`, `kill`, `pkill`, `killall`, `Stop-Job`).
fn looks_like_kill(command: &str) -> bool {
    command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '{' | '}' | '`' | '"' | '\''))
        .map(str::to_ascii_lowercase)
        .any(|w| {
            matches!(
                w.as_str(),
                "stop-process" | "taskkill" | "taskkill.exe" | "kill" | "pkill" | "killall" | "stop-job"
            )
        })
}

/// "exit code N" where N means the process was killed (SIGINT / SIGKILL / SIGTERM, Ctrl+C on Windows, -1).
fn killed_exit_code(summary: &str) -> bool {
    let lower = summary.to_ascii_lowercase();
    let Some(pos) = lower.find("exit code") else { return false };
    let code: String = lower[pos + "exit code".len()..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    matches!(code.as_str(), "130" | "137" | "143" | "-1" | "3221225786" | "0xc000013a")
}

/// Extract all `<task-notification>…</task-notification>` blocks from a message text.
pub fn parse_task_notifications(text: &str) -> Vec<ParsedTaskNotification> {
    const OPEN: &str = "<task-notification>";
    const CLOSE: &str = "</task-notification>";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        let after_open = &rest[start + OPEN.len()..];
        let Some(end) = after_open.find(CLOSE) else { break };
        let block = &after_open[..end];
        out.push(ParsedTaskNotification {
            task_id: xml_tag(block, "task-id"),
            tool_use_id: xml_tag(block, "tool-use-id"),
            output_file: xml_tag(block, "output-file"),
            status: BackgroundTaskStatus::parse(xml_tag(block, "status").as_deref()),
            summary: xml_tag(block, "summary"),
        });
        rest = &after_open[end + CLOSE.len()..];
    }
    out
}

/// Extract the background task id from a `tool_result` envelope or launch notice text
/// (e.g. `"Command running in background with ID: bdtktrowu. Output is being written to: …"`).
fn extract_task_id(parent: &Value, output: &str) -> Option<String> {
    if let Some(res) = parent.get("tool_use_result") {
        for key in ["backgroundTaskId", "task_id", "taskId", "agentId", "shell_id", "shellId"] {
            if let Some(id) = res.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                return Some(id.to_string());
            }
        }
    }
    let lower = output.to_ascii_lowercase();
    for marker in ["with id:", "task id:", "task_id:", "agentid:", "agent_id:", "shell id:", "shell_id:"] {
        if let Some(pos) = lower.find(marker) {
            let after = &output[pos + marker.len()..];
            if let Some(tok) = after.split_whitespace().next() {
                let id = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
                if !id.is_empty() {
                    return Some(id.to_string());
                }
            }
        }
    }
    None
}

#[derive(Debug)]
struct Block {
    channel: DeltaChannel,
    text: String,
}

#[derive(Debug, Clone)]
struct PendingTaskCreate {
    subject: Option<String>,
    active_form: Option<String>,
}

#[derive(Debug, Clone)]
struct PendingTaskUpdate {
    task_id: Option<String>,
    status: Option<String>,
    subject: Option<String>,
    active_form: Option<String>,
}

#[derive(Debug, Default)]
pub struct ClaudeParser {
    /// Message id of the message currently being streamed (from `message_start`).
    current_message: Option<String>,
    /// Streaming text/thinking blocks, keyed by item id (`<message id>:<block index>`).
    blocks: HashMap<String, Block>,
    /// Messages whose text arrived through stream deltas (their full `assistant` copy is then ignored).
    streamed_messages: HashSet<String>,
    /// Tool calls already announced (assistant events can repeat content).
    started_tools: HashSet<String>,
    /// Tool calls launched with `run_in_background: true` awaiting their initial `tool_result`.
    background_tools: HashSet<String>,
    /// `tool_use_id` → `task_id` learned from `system/task_started` before `tool_result` arrives.
    tool_task_ids: HashMap<String, String>,
    /// `task_id` → `tool_use_id` for running background tasks (resolves `KillShell`/`TaskStop` and notifications).
    task_to_tool: HashMap<String, String>,
    /// Pending `KillShell`/`TaskStop` tool calls: `tool_use_id` → target `task_id` / `shell_id`.
    stop_tools: HashMap<String, String>,
    /// Background tasks running when the agent ran a kill command (`Stop-Process`, `kill`, `taskkill`…): a `failed`
    /// notification for them is a stop, not an error.
    kill_requested: HashSet<String>,
    /// Pending top-level `TaskCreate` calls: `tool_use_id` → input metadata (carries `activeForm`).
    task_creates: HashMap<String, PendingTaskCreate>,
    /// Pending top-level `TaskUpdate` calls: `tool_use_id` → input metadata.
    task_updates: HashMap<String, PendingTaskUpdate>,
    /// Pending top-level `TaskList` calls awaiting their `tool_result`.
    task_list_tools: HashSet<String>,
    /// Pending top-level `TaskGet` calls awaiting their `tool_result`.
    task_get_tools: HashSet<String>,
    /// Tasks that are not sub-agents, by tool call id: the CLI also reports a long Bash command as a task
    /// (`task_type: local_bash`), its progress and end without the type.
    other_tasks: HashSet<String>,
    /// Nested sub-agents: `tool_use_id` → parent sub-agent's `tool_use_id`.
    subagent_parents: HashMap<String, String>,
    /// `task_id` / `agentId` / sub-agent name → launching `tool_use_id` (resolves `SendMessage`).
    agent_id_to_node: HashMap<String, String>,
    /// Number of invocations / follow-up messages sent to each sub-agent node id.
    subagent_msg_counts: HashMap<String, u32>,
    /// Model used by each sub-agent node id (learned from tool input, sub-agent assistant messages, or resolvedModel).
    subagent_models: HashMap<String, String>,
    /// Text of `<synthetic>` messages (written by the CLI, not the model), held until the `result` says whether
    /// it was a local command's output (`local_command`) or an ordinary notice. `(item id, text)`.
    synthetic: Vec<(String, String)>,
    /// `total_cost_usd` of the previous `result`: the CLI reports the cost of the whole process so far (it starts
    /// again from zero in a new process, `--resume` included), a turn costs the difference.
    cost_so_far: f64,
    /// Main model id seen from `system/init` or main `assistant` messages (selects the right entry in `modelUsage`).
    model: Option<String>,
    /// Context window size learned from `result.modelUsage`.
    context_window: Option<i64>,
    /// Last context token count from a main `assistant` message (or `compact_boundary.postTokens`).
    last_context_tokens: Option<i64>,
}

fn s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn id_field(v: &Value, key: &str) -> Option<String> {
    match v.get(key) {
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// Extracts `"1"` from `"Task #1 created successfully: …"`.
fn parse_created_task_id(output: &str) -> Option<String> {
    let pos = output.find('#')?;
    let rest = &output[pos + 1..];
    let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    (!id.is_empty()).then_some(id)
}

fn parse_task_draft(obj: &Value) -> Option<PlanTaskDraft> {
    let id = id_field(obj, "id").or_else(|| id_field(obj, "taskId"))?;
    let title = s(obj, "subject").or_else(|| s(obj, "title"))?;
    let title = title.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let active_label = s(obj, "activeForm").filter(|a| !a.trim().is_empty());
    let status = s(obj, "status").as_deref().and_then(parse_status).unwrap_or(PlanTaskStatus::Pending);
    Some(PlanTaskDraft { id: Some(id), title, active_label, status })
}

fn u(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// Text of a `tool_result.content` (string, or array of `{type:"text", text}` parts).
fn tool_result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => {
            parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n")
        }
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Response to a control request of ours, as the answer of a side question. The other requests (mode, interrupt) also
/// end up here when they fail: the registry ignores the ids it is not waiting for.
fn side_answer(v: &Value) -> Option<AdapterEvent> {
    let response = v.get("response")?;
    let request_id = s(response, "request_id")?;
    let answer = if response.get("subtype").and_then(Value::as_str) == Some("error") {
        Err(s(response, "error").unwrap_or_default())
    } else {
        Ok(response.pointer("/response/response")?.as_str()?.to_string())
    };
    Some(AdapterEvent::SideAnswer { request_id, answer })
}

impl ClaudeParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, line: &str) -> Vec<AdapterEvent> {
        let line = line.trim();
        if line.is_empty() {
            return Vec::new();
        }
        let value: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return vec![AdapterEvent::Warning(format!("ligne non JSON : {}", truncate(line, 200)))],
        };
        match value.get("type").and_then(Value::as_str) {
            Some("system") => self.on_system(&value),
            Some("stream_event") => value.get("event").map(|e| self.on_stream_event(e)).unwrap_or_default(),
            Some("assistant") => self.on_assistant(&value),
            Some("user") => self.on_user(&value),
            Some("control_request") => self.on_control_request(&value),
            Some("control_response") => side_answer(&value).into_iter().collect(),
            Some("result") => self.on_result(&value),
            Some("rate_limit_event") => self.on_rate_limit(&value),
            _ => Vec::new(), // keep_alive, hook events…
        }
    }

    fn on_system(&mut self, v: &Value) -> Vec<AdapterEvent> {
        match v.get("subtype").and_then(Value::as_str) {
            Some("init") => {
                let mut out = Vec::new();
                if let Some(session_ref) = s(v, "session_id") {
                    let model = s(v, "model");
                    if let Some(m) = model.as_deref().filter(|m| !m.starts_with('<')) {
                        self.model = Some(m.to_string());
                    }
                    out.push(AdapterEvent::SessionInit { session_ref, model });
                }
                if let Some(tools) = v.get("tools").and_then(Value::as_array) {
                    let raw: Vec<String> = tools.iter().filter_map(Value::as_str).map(str::to_string).collect();
                    let defaults = super::filter_default_tools(&raw);
                    if !defaults.is_empty() {
                        out.push(AdapterEvent::ClaudeDefaultTools {
                            tools: defaults,
                            version: s(v, "claude_code_version"),
                        });
                    }
                }
                out
            }
            Some("compact_boundary") => self.on_compact_boundary(v),
            Some("status") => {
                let mut out = Vec::new();
                // Plan approved with a mode, EnterPlanMode, live switch: `{"subtype":"status","permissionMode":"..."}`.
                if let Some(mode) = v.get("permissionMode").and_then(Value::as_str) {
                    out.push(AdapterEvent::ModeChanged(super::neuron_mode(mode).to_string()));
                }
                if v.get("status").and_then(Value::as_str) == Some("requesting") {
                    out.push(AdapterEvent::Status { status: ThreadStatus::Thinking, detail: None });
                }
                out
            }
            Some(sub @ ("task_started" | "task_progress" | "task_notification")) => self.on_task(sub, v),
            _ => Vec::new(),
        }
    }

    fn on_compact_boundary(&mut self, v: &Value) -> Vec<AdapterEvent> {
        let meta = v.get("compact_metadata").or_else(|| v.get("compactMetadata"));
        let trigger = meta.and_then(|m| s(m, "trigger"));
        let pre_tokens = meta
            .and_then(|m| m.get("pre_tokens").or_else(|| m.get("preTokens")))
            .and_then(Value::as_i64)
            .filter(|&n| n > 0);
        let post_tokens = meta
            .and_then(|m| m.get("post_tokens").or_else(|| m.get("postTokens")))
            .and_then(Value::as_i64)
            .filter(|&n| n >= 0);
        if let Some(post) = post_tokens {
            self.last_context_tokens = Some(post);
        }
        vec![AdapterEvent::ContextCompacted { trigger, pre_tokens, post_tokens }]
    }

    /// Sub-agent lifecycle (`task_started` / `task_progress` / `task_notification`).
    fn on_task(&mut self, subtype: &str, v: &Value) -> Vec<AdapterEvent> {
        let Some(tool_call_id) = s(v, "tool_use_id") else { return Vec::new() };
        if subtype == "task_started" {
            if let Some(task_id) = s(v, "task_id").filter(|t| !t.is_empty()) {
                self.agent_id_to_node.insert(task_id, tool_call_id.clone());
            }
            self.subagent_msg_counts.entry(tool_call_id.clone()).or_insert(1);
            let backgrounded = v.get("is_backgrounded").and_then(Value::as_bool) == Some(true)
                || self.background_tools.contains(&tool_call_id);
            if backgrounded {
                self.background_tools.insert(tool_call_id.clone());
                if let Some(task_id) = s(v, "task_id") {
                    self.tool_task_ids.insert(tool_call_id.clone(), task_id.clone());
                    self.task_to_tool.insert(task_id, tool_call_id.clone());
                }
            }
        }
        // In stream-json, the end of a background task arrives as `system/task_notification` (then a new turn
        // without any user message), not as a `<task-notification>` user message.
        let mut finished = Vec::new();
        if subtype == "task_notification" {
            let task_id = s(v, "task_id");
            let known = task_id.as_deref().is_some_and(|t| self.task_to_tool.contains_key(t))
                || self.task_to_tool.values().any(|t| *t == tool_call_id)
                || self.background_tools.contains(&tool_call_id);
            if known {
                if let Some(t) = &task_id {
                    self.task_to_tool.remove(t);
                }
                self.task_to_tool.retain(|_, t| *t != tool_call_id);
                self.background_tools.remove(&tool_call_id);
                self.tool_task_ids.remove(&tool_call_id);
                let summary = s(v, "summary");
                let status = self.final_status(
                    &tool_call_id,
                    BackgroundTaskStatus::parse(s(v, "status").as_deref()),
                    summary.as_deref(),
                );
                finished.push(AdapterEvent::BackgroundTaskFinished {
                    tool_call_id: Some(tool_call_id.clone()),
                    task_id,
                    status,
                    summary,
                    output_file: s(v, "output_file"),
                    from_notification: true,
                });
            }
        }
        if !finished.is_empty() && self.other_tasks.remove(&tool_call_id) {
            return finished;
        }
        if s(v, "task_type").is_some_and(|t| !t.ends_with("_agent")) {
            self.other_tasks.insert(tool_call_id);
            return Vec::new();
        }
        if self.other_tasks.contains(&tool_call_id) {
            if subtype == "task_notification" {
                self.other_tasks.remove(&tool_call_id);
            }
            return Vec::new();
        }
        let status = match (subtype, v.get("status").and_then(Value::as_str)) {
            ("task_notification", Some("completed")) => SubagentStatus::Completed,
            ("task_notification", _) => SubagentStatus::Failed,
            _ => SubagentStatus::Running,
        };
        let usage = v.get("usage");
        let parent_node_id = self.subagent_parents.get(&tool_call_id).cloned();
        let message_count = self.subagent_msg_counts.get(&tool_call_id).copied();
        let sub_model = self.subagent_models.get(&tool_call_id).cloned();
        let prompt = (subtype == "task_started").then(|| s(v, "prompt").filter(|p| !p.trim().is_empty())).flatten();
        let output =
            (subtype == "task_notification").then(|| s(v, "summary").filter(|o| !o.trim().is_empty())).flatten();
        // A background sub-agent: its card finishes too (after the background task itself).
        let mut out = finished;
        out.push(AdapterEvent::Subagent {
            tool_call_id,
            description: s(v, "description"),
            subagent_type: s(v, "subagent_type"),
            status,
            tool_uses: usage.and_then(|u| u.get("tool_uses")).and_then(Value::as_u64),
            tokens: usage.and_then(|u| u.get("total_tokens")).and_then(Value::as_u64),
            last_tool: s(v, "last_tool_name"),
            agent: None,
            model: sub_model,
            parent_id: None,
            parent_node_id,
            prompt,
            output,
            message_count,
        });
        out
    }

    fn on_stream_event(&mut self, e: &Value) -> Vec<AdapterEvent> {
        let index = e.get("index").and_then(Value::as_u64);
        match e.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                self.current_message = e.get("message").and_then(|m| s(m, "id"));
                Vec::new()
            }
            Some("content_block_start") => {
                let (Some(msg), Some(index)) = (self.current_message.clone(), index) else {
                    return Vec::new();
                };
                let kind = e.get("content_block").and_then(|b| s(b, "type"));
                let channel = match kind.as_deref() {
                    Some("text") => DeltaChannel::Text,
                    Some("thinking") => DeltaChannel::Thinking,
                    _ => return Vec::new(),
                };
                self.blocks.insert(format!("{msg}:{index}"), Block { channel, text: String::new() });
                Vec::new()
            }
            Some("content_block_delta") => {
                let (Some(msg), Some(index)) = (self.current_message.clone(), index) else {
                    return Vec::new();
                };
                let Some(delta) = e.get("delta") else { return Vec::new() };
                let (channel, text) = match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => (DeltaChannel::Text, s(delta, "text")),
                    Some("thinking_delta") => (DeltaChannel::Thinking, s(delta, "thinking")),
                    _ => return Vec::new(),
                };
                let Some(text) = text.filter(|t| !t.is_empty()) else { return Vec::new() };
                let item_id = format!("{msg}:{index}");
                self.streamed_messages.insert(msg);
                self.blocks
                    .entry(item_id.clone())
                    .or_insert_with(|| Block { channel, text: String::new() })
                    .text
                    .push_str(&text);
                vec![AdapterEvent::TextDelta { item_id, channel, text }]
            }
            Some("content_block_stop") => {
                let (Some(msg), Some(index)) = (self.current_message.clone(), index) else {
                    return Vec::new();
                };
                match self.blocks.remove(&format!("{msg}:{index}")) {
                    Some(block) if !block.text.trim().is_empty() => vec![AdapterEvent::BlockCompleted {
                        item_id: format!("{msg}:{index}"),
                        channel: block.channel,
                        text: block.text,
                    }],
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn on_assistant(&mut self, v: &Value) -> Vec<AdapterEvent> {
        let Some(message) = v.get("message") else { return Vec::new() };
        let msg_id = s(message, "id").unwrap_or_default();
        let streamed = self.streamed_messages.contains(&msg_id);
        // Messages written by a sub-agent carry the id of the call that launched it.
        let parent = s(v, "parent_tool_use_id");
        let synthetic = s(message, "model").as_deref() == Some("<synthetic>") && parent.is_none() && !streamed;
        let mut out = if synthetic { Vec::new() } else { self.flush_synthetic() };
        let usage_windows = super::quota::windows_from_usage_report(v);
        if !usage_windows.is_empty() {
            out.push(AdapterEvent::RateLimits(usage_windows));
        }
        // Track the main agent's context size from its latest request (skip sub-agent and synthetic messages).
        if parent.is_none() && !synthetic {
            if let Some(m) = s(message, "model").filter(|m| !m.starts_with('<')) {
                self.model = Some(m);
            }
            if let Some(usage) = message.get("usage") {
                let used = u(usage, "input_tokens")
                    + u(usage, "cache_read_input_tokens")
                    + u(usage, "cache_creation_input_tokens")
                    + u(usage, "output_tokens");
                if used > 0 {
                    let used_tokens = i64::try_from(used).unwrap_or(i64::MAX);
                    self.last_context_tokens = Some(used_tokens);
                    out.push(AdapterEvent::ContextUsage { used_tokens, window_tokens: self.context_window });
                }
            }
        } else if let Some(ref parent_id) = parent
            && let Some(m) = s(message, "model").filter(|m| !m.trim().is_empty() && !m.starts_with('<'))
        {
            // Learn the sub-agent's actual running model from its own assistant messages.
            let changed = self.subagent_models.get(parent_id).map(String::as_str) != Some(m.as_str());
            if changed {
                self.subagent_models.insert(parent_id.clone(), m.clone());
                out.push(AdapterEvent::Subagent {
                    tool_call_id: parent_id.clone(),
                    description: None,
                    subagent_type: None,
                    status: SubagentStatus::Running,
                    tool_uses: None,
                    tokens: None,
                    last_tool: None,
                    agent: None,
                    model: Some(m),
                    parent_id: None,
                    parent_node_id: self.subagent_parents.get(parent_id).cloned(),
                    prompt: None,
                    output: None,
                    message_count: None,
                });
            }
        }
        let Some(content) = message.get("content").and_then(Value::as_array) else { return out };
        for (n, block) in content.iter().enumerate() {
            match block.get("type").and_then(Value::as_str) {
                Some("tool_use") => {
                    let Some(id) = s(block, "id") else { continue };
                    if !self.started_tools.insert(id.clone()) {
                        continue;
                    }
                    let name = s(block, "name").unwrap_or_else(|| "outil".into());
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    if input.get("run_in_background").and_then(Value::as_bool) == Some(true) {
                        self.background_tools.insert(id.clone());
                    }
                    if matches!(name.as_str(), "Agent" | "Task") {
                        if let Some(p) = &parent {
                            self.subagent_parents.insert(id.clone(), p.clone());
                        }
                        self.subagent_msg_counts.entry(id.clone()).or_insert(1);
                        if let Some(named) = s(&input, "name").filter(|n| !n.trim().is_empty()) {
                            self.agent_id_to_node.insert(named, id.clone());
                        }
                        if let Some(m) = s(&input, "model").filter(|m| !m.trim().is_empty()) {
                            self.subagent_models.insert(id.clone(), m);
                        }
                    } else if name == "SendMessage" {
                        if let Some(target) = s(&input, "to").filter(|t| !t.trim().is_empty()) {
                            let node_id = self
                                .agent_id_to_node
                                .get(&target)
                                .cloned()
                                .or_else(|| self.subagent_msg_counts.contains_key(&target).then_some(target));
                            if let Some(target_node_id) = node_id {
                                let count = self.subagent_msg_counts.entry(target_node_id.clone()).or_insert(1);
                                *count = count.saturating_add(1);
                                let msg_text = s(&input, "message")
                                    .or_else(|| s(&input, "prompt"))
                                    .or_else(|| s(&input, "summary"))
                                    .filter(|m| !m.trim().is_empty());
                                out.push(AdapterEvent::Subagent {
                                    tool_call_id: target_node_id.clone(),
                                    description: None,
                                    subagent_type: None,
                                    status: SubagentStatus::Running,
                                    tool_uses: None,
                                    tokens: None,
                                    last_tool: None,
                                    agent: None,
                                    model: self.subagent_models.get(&target_node_id).cloned(),
                                    parent_id: None,
                                    parent_node_id: self.subagent_parents.get(&target_node_id).cloned(),
                                    prompt: msg_text,
                                    output: None,
                                    message_count: Some(*count),
                                });
                            }
                        }
                    }
                    if matches!(name.as_str(), "Bash" | "PowerShell")
                        && s(&input, "command").is_some_and(|c| looks_like_kill(&c))
                    {
                        let running: Vec<String> = self
                            .task_to_tool
                            .values()
                            .chain(self.background_tools.iter())
                            .chain(self.tool_task_ids.keys())
                            .cloned()
                            .collect();
                        self.kill_requested.extend(running);
                    }
                    if matches!(name.as_str(), "KillShell" | "TaskStop") {
                        if let Some(target) = input
                            .get("task_id")
                            .or_else(|| input.get("shell_id"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            self.stop_tools.insert(id.clone(), target.to_string());
                        }
                    }
                    if parent.is_none() {
                        match name.as_str() {
                            "TaskCreate" => {
                                self.task_creates.insert(
                                    id.clone(),
                                    PendingTaskCreate {
                                        subject: s(&input, "subject"),
                                        active_form: s(&input, "activeForm"),
                                    },
                                );
                            }
                            "TaskUpdate" => {
                                self.task_updates.insert(
                                    id.clone(),
                                    PendingTaskUpdate {
                                        task_id: id_field(&input, "taskId"),
                                        status: s(&input, "status"),
                                        subject: s(&input, "subject"),
                                        active_form: s(&input, "activeForm"),
                                    },
                                );
                            }
                            "TaskList" => {
                                self.task_list_tools.insert(id.clone());
                            }
                            "TaskGet" => {
                                self.task_get_tools.insert(id.clone());
                            }
                            _ => {}
                        }
                    }
                    out.push(AdapterEvent::ToolCallStart { id, name, input, parent_id: parent.clone() });
                }
                // Fallback when partial messages are not streamed. A sub-agent's own text is not the answer:
                // it reaches the conversation through the launching tool's result.
                Some(kind @ ("text" | "thinking")) if !streamed && parent.is_none() => {
                    let channel = if kind == "text" { DeltaChannel::Text } else { DeltaChannel::Thinking };
                    let text = s(block, kind).unwrap_or_default();
                    if text.trim().is_empty() {
                        continue;
                    }
                    let item_id = format!("{msg_id}:a{n}");
                    if synthetic && kind == "text" {
                        self.synthetic.push((item_id, text));
                        continue;
                    }
                    out.push(AdapterEvent::TextDelta { item_id: item_id.clone(), channel, text: text.clone() });
                    out.push(AdapterEvent::BlockCompleted { item_id, channel, text });
                }
                _ => {}
            }
        }
        out
    }

    /// A `failed` background task the agent killed itself (kill command, or an exit code meaning "killed by a
    /// signal") is reported as stopped.
    fn final_status(
        &mut self,
        tool_call_id: &str,
        status: BackgroundTaskStatus,
        summary: Option<&str>,
    ) -> BackgroundTaskStatus {
        let kill_requested = self.kill_requested.remove(tool_call_id);
        if status == BackgroundTaskStatus::Failed && (kill_requested || summary.is_some_and(killed_exit_code)) {
            BackgroundTaskStatus::Killed
        } else {
            status
        }
    }

    fn on_user(&mut self, v: &Value) -> Vec<AdapterEvent> {
        let Some(raw_content) = v.get("message").and_then(|m| m.get("content")) else {
            return Vec::new();
        };
        let is_notif_origin = v.get("origin").and_then(|o| o.get("kind")).and_then(Value::as_str)
            == Some("task-notification")
            || v.get("turnOrigin").and_then(Value::as_str) == Some("task_notification");
        let text_content = match raw_content {
            Value::String(text) => Some(text.clone()),
            Value::Array(parts) => {
                let joined = parts
                    .iter()
                    .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n");
                (!joined.is_empty()).then_some(joined)
            }
            _ => None,
        };
        if let Some(text) = text_content {
            let parsed = parse_task_notifications(&text);
            if !parsed.is_empty() || is_notif_origin {
                // Already finished by its `system/task_notification` (the stream-json path): never twice.
                return parsed
                    .into_iter()
                    .filter_map(|n| {
                        let mapped = n.task_id.as_deref().and_then(|tid| self.task_to_tool.remove(tid));
                        let known_tool = n
                            .tool_use_id
                            .clone()
                            .filter(|t| self.background_tools.contains(t) || self.tool_task_ids.contains_key(t));
                        let tool_call_id = mapped.or(known_tool)?;
                        self.task_to_tool.retain(|_, t| *t != tool_call_id);
                        self.background_tools.remove(&tool_call_id);
                        self.tool_task_ids.remove(&tool_call_id);
                        let status = self.final_status(&tool_call_id, n.status, n.summary.as_deref());
                        Some(AdapterEvent::BackgroundTaskFinished {
                            tool_call_id: Some(tool_call_id),
                            task_id: n.task_id,
                            status,
                            summary: n.summary,
                            output_file: n.output_file,
                            from_notification: true,
                        })
                    })
                    .collect();
            }
        }
        let Some(content) = raw_content.as_array() else {
            return Vec::new();
        };
        let tool_results: Vec<&Value> =
            content.iter().filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result")).collect();
        let single_result = tool_results.len() == 1;
        let mut out = Vec::new();
        for b in tool_results {
            let Some(id) = s(b, "tool_use_id") else { continue };
            if let Some(agent_id) =
                v.pointer("/tool_use_result/agentId").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
            {
                self.agent_id_to_node.insert(agent_id.to_string(), id.clone());
            }
            if single_result
                && let Some(resolved) = v
                    .pointer("/tool_use_result/resolvedModel")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|m| !m.is_empty() && !m.starts_with('<'))
            {
                let changed = self.subagent_models.get(&id).map(String::as_str) != Some(resolved);
                if changed {
                    self.subagent_models.insert(id.clone(), resolved.to_string());
                    let is_err = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                    out.push(AdapterEvent::Subagent {
                        tool_call_id: id.clone(),
                        description: None,
                        subagent_type: None,
                        status: if is_err { SubagentStatus::Failed } else { SubagentStatus::Completed },
                        tool_uses: None,
                        tokens: None,
                        last_tool: None,
                        agent: None,
                        model: Some(resolved.to_string()),
                        parent_id: None,
                        parent_node_id: self.subagent_parents.get(&id).cloned(),
                        prompt: None,
                        output: None,
                        message_count: None,
                    });
                }
            }
            let output = tool_result_text(b.get("content").unwrap_or(&Value::Null));
            let is_error = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            if self.background_tools.remove(&id) {
                if is_error {
                    self.tool_task_ids.remove(&id);
                    out.push(AdapterEvent::ToolCallResult { id, output, is_error: true });
                } else {
                    let task_id = self.tool_task_ids.remove(&id).or_else(|| extract_task_id(v, &output));
                    if let Some(tid) = &task_id {
                        self.task_to_tool.insert(tid.clone(), id.clone());
                    }
                    out.push(AdapterEvent::BackgroundTaskStarted { tool_call_id: id, task_id, output });
                }
            } else {
                out.push(AdapterEvent::ToolCallResult { id: id.clone(), output: output.clone(), is_error });
                if let Some(target_task_id) = self.stop_tools.remove(&id) {
                    if !is_error {
                        let tool_call_id = self.task_to_tool.remove(&target_task_id);
                        out.push(AdapterEvent::BackgroundTaskFinished {
                            tool_call_id,
                            task_id: Some(target_task_id),
                            status: BackgroundTaskStatus::Killed,
                            summary: None,
                            output_file: None,
                            from_notification: false,
                        });
                    }
                }
                let res = single_result.then(|| v.get("tool_use_result")).flatten();
                if let Some(op) = self.on_task_tool_result(&id, &output, is_error, res) {
                    out.push(AdapterEvent::TaskPlan(op));
                }
            }
        }
        if !out.is_empty() {
            out.push(AdapterEvent::Status { status: ThreadStatus::Thinking, detail: None });
        }
        out
    }

    fn on_task_tool_result(
        &mut self,
        tool_use_id: &str,
        output: &str,
        is_error: bool,
        res: Option<&Value>,
    ) -> Option<TaskPlanOp> {
        if let Some(pending) = self.task_creates.remove(tool_use_id) {
            if is_error {
                return None;
            }
            let task_obj = res.and_then(|r| r.get("task"));
            let task_id = task_obj.and_then(|t| id_field(t, "id")).or_else(|| parse_created_task_id(output))?;
            let title = task_obj.and_then(|t| s(t, "subject")).or(pending.subject)?;
            let active_label = task_obj.and_then(|t| s(t, "activeForm")).or(pending.active_form);
            return Some(TaskPlanOp::Create { id: task_id, title, active_label });
        }
        if let Some(pending) = self.task_updates.remove(tool_use_id) {
            if is_error || res.and_then(|r| r.get("success")).and_then(Value::as_bool) == Some(false) {
                return None;
            }
            let task_obj = res.and_then(|r| r.get("task"));
            let task_id = pending
                .task_id
                .or_else(|| res.and_then(|r| id_field(r, "taskId")))
                .or_else(|| task_obj.and_then(|t| id_field(t, "id")))?;
            let status_str = res
                .and_then(|r| r.pointer("/statusChange/to"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| task_obj.and_then(|t| s(t, "status")))
                .or(pending.status);
            let status = status_str.as_deref().and_then(parse_status);
            let title = pending.subject.or_else(|| task_obj.and_then(|t| s(t, "subject")));
            let active_label = pending.active_form.or_else(|| task_obj.and_then(|t| s(t, "activeForm")));
            return Some(TaskPlanOp::Update { id: task_id, title, active_label, status });
        }
        if self.task_list_tools.remove(tool_use_id) {
            if is_error {
                return None;
            }
            let items = res.and_then(|r| r.get("tasks").and_then(Value::as_array).or_else(|| r.as_array()))?;
            let drafts: Vec<PlanTaskDraft> = items.iter().filter_map(parse_task_draft).collect();
            return (!drafts.is_empty()).then_some(TaskPlanOp::SyncList(drafts));
        }
        if self.task_get_tools.remove(tool_use_id) {
            if is_error {
                return None;
            }
            let task_obj = res.and_then(|r| r.get("task").or(Some(r)))?;
            let draft = parse_task_draft(task_obj)?;
            let task_id = draft.id?;
            return Some(TaskPlanOp::Update {
                id: task_id,
                title: Some(draft.title),
                active_label: draft.active_label,
                status: Some(draft.status),
            });
        }
        None
    }

    fn on_control_request(&mut self, v: &Value) -> Vec<AdapterEvent> {
        let Some(req) = v.get("request") else { return Vec::new() };
        if req.get("subtype").and_then(Value::as_str) != Some("can_use_tool") {
            return Vec::new();
        }
        let Some(request_id) = s(v, "request_id") else { return Vec::new() };
        let tool_name = s(req, "tool_name").unwrap_or_else(|| "outil".into());
        vec![AdapterEvent::PermissionRequest {
            description: s(req, "description").unwrap_or_else(|| tool_name.clone()),
            tool_name,
            request_id,
            input: req.get("input").cloned().unwrap_or(Value::Null),
            tool_use_id: s(req, "tool_use_id"),
        }]
    }

    /// Held `<synthetic>` text, emitted as ordinary assistant text.
    fn flush_synthetic(&mut self) -> Vec<AdapterEvent> {
        self.synthetic
            .drain(..)
            .flat_map(|(item_id, text)| {
                [
                    AdapterEvent::TextDelta {
                        item_id: item_id.clone(),
                        channel: DeltaChannel::Text,
                        text: text.clone(),
                    },
                    AdapterEvent::BlockCompleted { item_id, channel: DeltaChannel::Text, text },
                ]
            })
            .collect()
    }

    fn on_result(&mut self, v: &Value) -> Vec<AdapterEvent> {
        self.current_message = None;
        self.blocks.clear();
        // Local slash command (`/usage`, `/context`…): its synthetic message is the command's output.
        let mut out = match s(v, "local_command").filter(|n| !n.is_empty()) {
            Some(name) => {
                let held = std::mem::take(&mut self.synthetic);
                let item_id = held
                    .first()
                    .map(|(id, _)| id.clone())
                    .unwrap_or_else(|| format!("cmd-{name}-{}", s(v, "uuid").unwrap_or_default()));
                let text = held.into_iter().map(|(_, t)| t).collect::<Vec<_>>().join(
                    "

",
                );
                vec![AdapterEvent::CommandOutput { item_id, name: name.trim_start_matches('/').to_string(), text }]
            }
            None => self.flush_synthetic(),
        };
        let usage = v.get("usage").cloned().unwrap_or(Value::Null);
        let tokens = TokenUsage {
            input: u(&usage, "input_tokens"),
            output: u(&usage, "output_tokens"),
            cache_read: u(&usage, "cache_read_input_tokens"),
            cache_write: u(&usage, "cache_creation_input_tokens"),
            cost_usd: self.turn_cost(v.get("total_cost_usd").and_then(Value::as_f64)),
        };
        let is_error = v.get("is_error").and_then(Value::as_bool).unwrap_or(false)
            || v.get("subtype").and_then(Value::as_str).is_some_and(|st| st != "success");
        let error = is_error.then(|| {
            s(v, "result")
                .filter(|r| !r.trim().is_empty())
                .or_else(|| s(v, "subtype"))
                .unwrap_or_else(|| crate::i18n::pick("Erreur inconnue", "Unknown error").into())
        });
        if let Some(window) = self.extract_context_window(v) {
            let changed = self.context_window != Some(window);
            self.context_window = Some(window);
            if changed {
                if let Some(used_tokens) = self.last_context_tokens {
                    out.push(AdapterEvent::ContextUsage { used_tokens, window_tokens: Some(window) });
                }
            }
        }
        out.push(AdapterEvent::TurnComplete {
            usage: tokens,
            duration_ms: v.get("duration_ms").and_then(Value::as_i64),
            error,
        });
        out
    }

    /// Context window size for the chat's main model from `result.modelUsage`.
    fn extract_context_window(&self, result: &Value) -> Option<i64> {
        let map = result.get("modelUsage").or_else(|| result.get("model_usage")).and_then(Value::as_object)?;
        let read_window = |entry: &Value| {
            entry
                .get("contextWindow")
                .or_else(|| entry.get("context_window"))
                .and_then(Value::as_i64)
                .filter(|&w| w > 0)
        };
        if let Some(model) = self.model.as_deref() {
            if let Some(w) = map.get(model).and_then(read_window) {
                return Some(w);
            }
            if let Some(w) = map
                .values()
                .find(|entry| entry.get("canonicalModel").and_then(Value::as_str) == Some(model))
                .and_then(read_window)
            {
                return Some(w);
            }
        }
        if map.len() == 1 {
            return map.values().next().and_then(read_window);
        }
        map.values()
            .filter_map(|entry| {
                let w = read_window(entry)?;
                let activity = u(entry, "inputTokens")
                    + u(entry, "cacheReadInputTokens")
                    + u(entry, "cacheCreationInputTokens")
                    + u(entry, "outputTokens");
                Some((activity, w))
            })
            .max_by_key(|(activity, _)| *activity)
            .map(|(_, w)| w)
    }

    /// Cost of this turn from the process' running total.
    fn turn_cost(&mut self, total: Option<f64>) -> f64 {
        let Some(total) = total else { return 0.0 };
        let turn = (total - self.cost_so_far).max(0.0);
        self.cost_so_far = total;
        turn
    }

    fn on_rate_limit(&mut self, v: &Value) -> Vec<AdapterEvent> {
        let list = parse_rate_limit_event(v);
        if list.is_empty() { Vec::new() } else { vec![AdapterEvent::RateLimits(list)] }
    }
}

pub(crate) fn parse_rate_limit_event(v: &Value) -> Vec<RateLimitWindow> {
    let Some(windows) = v.get("rate_limit_info").and_then(|i| i.get("unifiedWindows")).and_then(Value::as_object)
    else {
        return Vec::new();
    };
    windows
        .iter()
        .filter_map(|(name, w)| {
            let (window, group) = claude_window(name);
            Some(RateLimitWindow {
                window,
                utilization: w.get("utilization").and_then(Value::as_f64)?,
                resets_at: w.get("resetsAt").and_then(Value::as_i64).map(|secs| secs * 1000),
                group,
                models: Vec::new(),
            })
        })
        .collect()
}

/// `five_hour` / `seven_day` as they are; a model-specific limit (`seven_day_opus`, `seven_day_sonnet`) is the
/// weekly window of a quota group (« Opus »), shown next to the all-models one.
fn claude_window(name: &str) -> (String, Option<String>) {
    for base in ["five_hour", "seven_day"] {
        if let Some(model) = name.strip_prefix(base).and_then(|rest| rest.strip_prefix('_')).filter(|m| !m.is_empty()) {
            let mut chars = model.chars();
            let label = chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default();
            return (base.to_string(), Some(label));
        }
    }
    (name.to_string(), None)
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}

#[cfg(test)]
mod kill_tests {
    use super::{killed_exit_code, looks_like_kill};

    #[test]
    fn recognises_kill_commands_and_exit_codes() {
        assert!(looks_like_kill(
            "Get-CimInstance Win32_Process | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }"
        ));
        assert!(looks_like_kill("taskkill /PID 1234 /T /F"));
        assert!(looks_like_kill("kill -9 $(cat pid)"));
        assert!(looks_like_kill("pkill -f vite"));
        assert!(!looks_like_kill("cargo test kill_tests"));
        assert!(!looks_like_kill("grep -n skill src"));
        assert!(killed_exit_code("Command failed with exit code 137"));
        assert!(killed_exit_code("exit code 3221225786"));
        assert!(!killed_exit_code("Build failed (exit code 1)"));
        assert!(!killed_exit_code("failed with exit code 127"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(fixture: &str) -> Vec<AdapterEvent> {
        let mut parser = ClaudeParser::new();
        fixture.lines().flat_map(|l| parser.feed(l)).collect()
    }

    const BASH: &str = include_str!("fixtures/bash_two_turns.jsonl");
    const PERMISSION: &str = include_str!("fixtures/permission_write.jsonl");
    const SUBAGENT: &str = include_str!("fixtures/subagent.jsonl");
    const LOCAL_COMMAND: &str = include_str!("fixtures/local_command.jsonl");
    const BACKGROUND_TASK: &str = include_str!("fixtures/background_task.jsonl");

    #[test]
    fn background_task_lifecycle_from_fixture() {
        let events = run(BACKGROUND_TASK);

        let tool_id = "toolu_013oAGzxteTJ3LjaDGhnHQAL";
        assert!(events.iter().any(|e| matches!(
            e,
            AdapterEvent::ToolCallStart { id, name, input, .. }
                if id == tool_id && name == "Bash" && input["run_in_background"] == true
        )));
        // Launch tool_result produces BackgroundTaskStarted, NOT ToolCallResult.
        assert!(!events.iter().any(|e| matches!(e, AdapterEvent::ToolCallResult { id, .. } if id == tool_id)));
        assert!(events.iter().any(|e| matches!(
            e,
            AdapterEvent::BackgroundTaskStarted { tool_call_id, task_id, output }
                if tool_call_id == tool_id
                    && task_id.as_deref() == Some("bdtktrowu")
                    && output.contains("bdtktrowu")
        )));
        // local_bash must not emit Subagent events.
        assert!(!events.iter().any(|e| matches!(e, AdapterEvent::Subagent { .. })));

        // Notification turn emits one BackgroundTaskFinished with parsed fields.
        let finished: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::BackgroundTaskFinished {
                    tool_call_id,
                    task_id,
                    status,
                    summary,
                    output_file,
                    from_notification,
                } => Some((tool_call_id, task_id, *status, summary, output_file, *from_notification)),
                _ => None,
            })
            .collect();
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].0.as_deref(), Some(tool_id));
        assert_eq!(finished[0].1.as_deref(), Some("bdtktrowu"));
        assert_eq!(finished[0].2, BackgroundTaskStatus::Completed);
        assert_eq!(
            finished[0].3.as_deref(),
            Some("Background command \"Wait for the Android workflow run to finish\" completed (exit code 0)")
        );
        assert_eq!(finished[0].4.as_deref(), Some("C:\\work\\tasks\\bdtktrowu.output"));
        assert!(finished[0].5);

        let turn_count = events.iter().filter(|e| matches!(e, AdapterEvent::TurnComplete { error: None, .. })).count();
        assert_eq!(turn_count, 2);
    }

    #[test]
    fn background_task_error_failed_and_kill_tools() {
        let mut p = ClaudeParser::new();

        // A background tool whose launch tool_result errors immediately is a normal error ToolCallResult.
        let _ = p.feed(r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_err","name":"Bash","input":{"command":"bad","run_in_background":true}}]}}"#);
        let ev = p.feed(r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_err","type":"tool_result","content":"Permission denied","is_error":true}]}}"#);
        assert!(
            ev.iter()
                .any(|e| matches!(e, AdapterEvent::ToolCallResult { id, is_error: true, .. } if id == "toolu_err"))
        );
        assert!(!ev.iter().any(|e| matches!(e, AdapterEvent::BackgroundTaskStarted { .. })));

        // Launch a background task (without system task_started: task_id extracted from tool_result text),
        // then stop it with TaskStop.
        let _ = p.feed(r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"toolu_bg2","name":"Bash","input":{"command":"sleep 99","run_in_background":true}}]}}"#);
        let started = p.feed(r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_bg2","type":"tool_result","content":"Command running in background with ID: task99. Output is being written to: /tmp/task99.out","is_error":false}]}}"#);
        assert!(started.iter().any(|e| matches!(
            e,
            AdapterEvent::BackgroundTaskStarted { tool_call_id, task_id, .. }
                if tool_call_id == "toolu_bg2" && task_id.as_deref() == Some("task99")
        )));

        let _ = p.feed(r#"{"type":"assistant","message":{"id":"m3","content":[{"type":"tool_use","id":"toolu_stop","name":"TaskStop","input":{"task_id":"task99"}}]}}"#);
        let stopped = p.feed(r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_stop","type":"tool_result","content":"Stopped task task99","is_error":false}]}}"#);
        assert!(
            stopped
                .iter()
                .any(|e| matches!(e, AdapterEvent::ToolCallResult { id, is_error: false, .. } if id == "toolu_stop"))
        );
        assert!(stopped.iter().any(|e| matches!(
            e,
            AdapterEvent::BackgroundTaskFinished { tool_call_id, task_id, status: BackgroundTaskStatus::Killed, from_notification: false, .. }
                if tool_call_id.as_deref() == Some("toolu_bg2") && task_id.as_deref() == Some("task99")
        )));

        // Failed & stopped <task-notification> user messages (including array content form), for tasks this
        // parser saw start.
        for (tool, task) in [("toolu_f", "t2"), ("toolu_k", "t3")] {
            let _ = p.feed(&format!(
                r#"{{"type":"assistant","message":{{"id":"m-{tool}","content":[{{"type":"tool_use","id":"{tool}","name":"Bash","input":{{"command":"x","run_in_background":true}}}}]}}}}"#
            ));
            let _ = p.feed(&format!(
                r#"{{"type":"user","message":{{"role":"user","content":[{{"tool_use_id":"{tool}","type":"tool_result","content":"Command running in background with ID: {task}.","is_error":false}}]}}}}"#
            ));
        }
        let failed = p.feed(r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"<task-notification>\n<task-id>t2</task-id>\n<tool-use-id>toolu_f</tool-use-id>\n<status>failed</status>\n<summary>Build failed (exit code 1)</summary>\n</task-notification>"}]}}"#);
        assert!(matches!(
            failed.as_slice(),
            [AdapterEvent::BackgroundTaskFinished {
                tool_call_id: Some(id),
                task_id: Some(tid),
                status: BackgroundTaskStatus::Failed,
                summary: Some(sum),
                from_notification: true,
                ..
            }] if id == "toolu_f" && tid == "t2" && sum == "Build failed (exit code 1)"
        ));

        let killed = p.feed(r#"{"type":"user","message":{"role":"user","content":"<task-notification>\n<task-id>t3</task-id>\n<tool-use-id>toolu_k</tool-use-id>\n<status>stopped</status>\n<summary>Command stopped</summary>\n</task-notification>"}}"#);
        assert!(matches!(
            killed.as_slice(),
            [AdapterEvent::BackgroundTaskFinished {
                status: BackgroundTaskStatus::Killed,
                from_notification: true,
                ..
            }]
        ));

        // A task killed by the agent's own command (`Stop-Process`…) reports `failed`: it is a stop.
        let _ = p.feed(r#"{"type":"assistant","message":{"id":"m9","content":[{"type":"tool_use","id":"toolu_dev","name":"Bash","input":{"command":"npm run dev","run_in_background":true}}]}}"#);
        let _ = p.feed(r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_dev","type":"tool_result","content":"Command running in background with ID: t4.","is_error":false}]}}"#);
        let _ = p.feed(r#"{"type":"assistant","message":{"id":"m10","content":[{"type":"tool_use","id":"toolu_kill","name":"PowerShell","input":{"command":"Get-Process neuron | Stop-Process -Force"}}]}}"#);
        let stopped_by_cmd = p.feed(r#"{"type":"user","message":{"role":"user","content":"<task-notification>\n<task-id>t4</task-id>\n<tool-use-id>toolu_dev</tool-use-id>\n<status>failed</status>\n<summary>Background command failed with exit code 127</summary>\n</task-notification>"}}"#);
        assert!(
            matches!(
                stopped_by_cmd.as_slice(),
                [AdapterEvent::BackgroundTaskFinished { status: BackgroundTaskStatus::Killed, .. }]
            ),
            "{stopped_by_cmd:?}"
        );

        // Already finished (or never seen): a repeated notification is ignored, never a second line.
        let again = p.feed(
            r#"{"type":"user","message":{"role":"user","content":"<task-notification>\n<task-id>t3</task-id>\n<tool-use-id>toolu_k</tool-use-id>\n<status>stopped</status>\n</task-notification>"}}"#,
        );
        assert!(again.is_empty());
    }

    #[test]
    fn permission_mode_changes_are_reported() {
        let mut p = ClaudeParser::new();
        let ev = p.feed(r#"{"type":"system","subtype":"status","status":null,"permissionMode":"acceptEdits"}"#);
        assert!(matches!(ev.as_slice(), [AdapterEvent::ModeChanged(m)] if m == "acceptEdits"));
        let ev = p.feed(r#"{"type":"system","subtype":"status","status":null,"permissionMode":"default"}"#);
        assert!(matches!(ev.as_slice(), [AdapterEvent::ModeChanged(m)] if m == "manual"));
    }

    #[test]
    fn side_question_answers() {
        let mut p = ClaudeParser::new();
        let ok = r#"{"type":"control_response","response":{"subtype":"success","request_id":"q1","response":{"response":"CORBEAU","synthetic":false}}}"#;
        assert!(matches!(p.feed(ok).as_slice(),
            [AdapterEvent::SideAnswer { request_id, answer: Ok(t) }] if request_id == "q1" && t == "CORBEAU"));
        let err = r#"{"type":"control_response","response":{"subtype":"error","request_id":"q2","error":"nope"}}"#;
        assert!(matches!(p.feed(err).as_slice(), [AdapterEvent::SideAnswer { answer: Err(e), .. }] if e == "nope"));
        let mode = r#"{"type":"control_response","response":{"subtype":"success","request_id":"m","response":{"mode":"plan"}}}"#;
        assert!(p.feed(mode).is_empty());
    }

    #[test]
    fn local_command_output_is_not_assistant_text() {
        let events = run(LOCAL_COMMAND);
        assert!(events.iter().any(|e| matches!(e,
            AdapterEvent::CommandOutput { name, text, .. } if name == "usage" && text.contains("Current session"))));
        assert!(events.iter().any(|e| matches!(
            e,
            AdapterEvent::RateLimits(w)
                if w.iter().any(|x| x.window == "five_hour" && (x.utilization - 0.02).abs() < 1e-9)
                    && w.iter().any(|x| x.window == "seven_day" && (x.utilization - 0.25).abs() < 1e-9)
        )));
        assert!(
            !events.iter().any(|e| matches!(e, AdapterEvent::TextDelta { .. } | AdapterEvent::BlockCompleted { .. }))
        );
        assert!(matches!(events.last(), Some(AdapterEvent::TurnComplete { error: None, .. })));
    }

    #[test]
    fn synthetic_notice_without_local_command_stays_text() {
        let mut p = ClaudeParser::new();
        let mut events = p.feed(r#"{"type":"assistant","message":{"id":"s1","model":"<synthetic>","content":[{"type":"text","text":"No response requested."}]}}"#);
        assert!(events.is_empty());
        events.extend(p.feed(r#"{"type":"result","subtype":"success","is_error":false,"result":"","usage":{}}"#));
        assert!(matches!(&events[1], AdapterEvent::BlockCompleted { text, .. } if text == "No response requested."));
        assert!(matches!(events.last(), Some(AdapterEvent::TurnComplete { .. })));
    }

    #[test]
    fn long_bash_commands_are_not_subagents() {
        // What the CLI sends for a foreground Bash command of a few seconds.
        let bash = r#"{"type":"system","subtype":"task_started","task_id":"bek7z4x06","tool_use_id":"toolu_b","description":"Probe sleep","is_backgrounded":false,"task_type":"local_bash"}
{"type":"system","subtype":"task_progress","task_id":"bek7z4x06","tool_use_id":"toolu_b","description":"Probe sleep"}
{"type":"system","subtype":"task_notification","task_id":"bek7z4x06","tool_use_id":"toolu_b","status":"completed","output_file":"","summary":"Probe sleep"}"#;
        let mut parser = ClaudeParser::new();
        let events: Vec<AdapterEvent> = bash.lines().flat_map(|l| parser.feed(l)).collect();
        assert!(!events.iter().any(|e| matches!(e, AdapterEvent::Subagent { .. })), "{events:?}");
        assert!(parser.other_tasks.is_empty());
    }

    #[test]
    fn subagent_calls_are_attached_to_their_launcher() {
        let events = run(SUBAGENT);
        let launcher = events
            .iter()
            .find_map(|e| match e {
                AdapterEvent::ToolCallStart { id, name, parent_id: None, .. } if name == "Agent" => Some(id.clone()),
                _ => None,
            })
            .expect("Agent call");
        // The sub-agent's own Read is attached to the Agent call.
        assert!(events.iter().any(|e| matches!(e,
            AdapterEvent::ToolCallStart { name, parent_id: Some(p), .. } if name == "Read" && *p == launcher)));
        // Lifecycle: started → progress → completed, all on the launcher id.
        let statuses: Vec<SubagentStatus> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::Subagent { tool_call_id, status, .. } if *tool_call_id == launcher => Some(*status),
                _ => None,
            })
            .collect();
        assert_eq!(statuses.first(), Some(&SubagentStatus::Running));
        assert_eq!(statuses.last(), Some(&SubagentStatus::Completed));
        assert!(events.iter().any(|e| matches!(e,
            AdapterEvent::Subagent { tool_uses: Some(1), last_tool: Some(t), .. } if t == "Read")));
        assert!(events.iter().any(|e| matches!(e,
            AdapterEvent::Subagent { prompt: Some(p), message_count: Some(1), .. } if p.contains("a.txt"))));
        assert!(events.iter().any(|e| matches!(e,
            AdapterEvent::Subagent { status: SubagentStatus::Completed, output: Some(o), .. } if o.contains("hello"))));
        // The final answer is still the main agent's.
        assert!(
            events.iter().any(|e| matches!(e, AdapterEvent::BlockCompleted { text, .. } if text.contains("hello")))
        );
    }

    #[test]
    fn nested_subagent_and_send_message_increment_counts() {
        let mut parser = ClaudeParser::new();
        let _ = parser.feed(r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"tool_p","name":"Agent","input":{"description":"Lead","subagent_type":"general-purpose","prompt":"Coordinate"}}]},"parent_tool_use_id":null}"#);
        let _ = parser.feed(r#"{"type":"system","subtype":"task_started","task_id":"agent_p","tool_use_id":"tool_p","description":"Lead","subagent_type":"general-purpose","task_type":"local_agent","prompt":"Coordinate"}"#);
        // Nested sub-agent launched by tool_p.
        let _ = parser.feed(r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"tool_c","name":"Agent","input":{"description":"Worker","subagent_type":"Explore","prompt":"Scan"}}]},"parent_tool_use_id":"tool_p"}"#);
        let child_ev = parser.feed(r#"{"type":"system","subtype":"task_started","task_id":"agent_c","tool_use_id":"tool_c","description":"Worker","subagent_type":"Explore","task_type":"local_agent","prompt":"Scan"}"#);
        assert!(child_ev.iter().any(|e| matches!(e, AdapterEvent::Subagent {
            tool_call_id,
            parent_node_id: Some(parent),
            message_count: Some(1),
            ..
        } if tool_call_id == "tool_c" && parent == "tool_p")));

        // Follow-up SendMessage to agent_p increments message_count to 2 on tool_p.
        let msg_ev = parser.feed(r#"{"type":"assistant","message":{"id":"m3","content":[{"type":"tool_use","id":"tool_sm","name":"SendMessage","input":{"to":"agent_p","message":"Summarize results"}}]},"parent_tool_use_id":null}"#);
        assert!(msg_ev.iter().any(|e| matches!(e, AdapterEvent::Subagent {
            tool_call_id,
            prompt: Some(pr),
            message_count: Some(2),
            ..
        } if tool_call_id == "tool_p" && pr == "Summarize results")));
    }

    #[test]
    fn parses_tool_turn_and_second_turn() {
        let events = run(BASH);

        assert!(matches!(&events[0], AdapterEvent::SessionInit { session_ref, .. } if !session_ref.is_empty()));

        let tool_start = events.iter().find_map(|e| match e {
            AdapterEvent::ToolCallStart { id, name, input, .. } => Some((id.clone(), name.clone(), input.clone())),
            _ => None,
        });
        let (tool_id, name, input) = tool_start.expect("tool start");
        assert_eq!(name, "Bash");
        assert_eq!(input["command"], "echo neuron-probe");

        assert!(events.iter().any(|e| matches!(e,
            AdapterEvent::ToolCallResult { id, output, is_error: false } if *id == tool_id && output.contains("neuron-probe"))));

        let texts: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::BlockCompleted { channel: DeltaChannel::Text, text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["DONE", "SECOND"], "one completed text block per turn, no duplicates");

        let turns: Vec<&TokenUsage> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::TurnComplete { usage, error: None, .. } => Some(usage),
                _ => None,
            })
            .collect();
        assert_eq!(turns.len(), 2);
        assert!(turns[0].cache_read > 0 && turns[0].output > 0 && turns[0].cost_usd > 0.0);
        // `total_cost_usd` is the process' running total (0.00426553 then 0.0046316): each turn its own share.
        assert!((turns[0].cost_usd - 0.00426553).abs() < 1e-9);
        assert!((turns[1].cost_usd - (0.0046316 - 0.00426553)).abs() < 1e-9);

        assert!(
            events
                .iter()
                .any(|e| matches!(e, AdapterEvent::RateLimits(w) if w.iter().any(|w| w.window == "five_hour")))
        );
    }

    #[test]
    fn model_specific_weekly_limits_are_groups() {
        assert_eq!(claude_window("seven_day"), ("seven_day".to_string(), None));
        assert_eq!(claude_window("seven_day_opus"), ("seven_day".to_string(), Some("Opus".to_string())));
        assert_eq!(claude_window("five_hour"), ("five_hour".to_string(), None));
        assert_eq!(claude_window("overage"), ("overage".to_string(), None));
    }

    #[test]
    fn deltas_concatenate_to_completed_block() {
        let events = run(BASH);
        let mut streamed: HashMap<String, String> = HashMap::new();
        for e in &events {
            if let AdapterEvent::TextDelta { item_id, text, .. } = e {
                streamed.entry(item_id.clone()).or_default().push_str(text);
            }
        }
        for e in &events {
            if let AdapterEvent::BlockCompleted { item_id, text, .. } = e {
                assert_eq!(streamed.get(item_id), Some(text));
            }
        }
    }

    #[test]
    fn parses_permission_request() {
        let events = run(PERMISSION);
        let perm = events.iter().find_map(|e| match e {
            AdapterEvent::PermissionRequest { request_id, tool_name, input, tool_use_id, .. } => {
                Some((request_id.clone(), tool_name.clone(), input.clone(), tool_use_id.clone()))
            }
            _ => None,
        });
        let (request_id, tool_name, input, tool_use_id) = perm.expect("permission request");
        assert!(!request_id.is_empty());
        assert_eq!(tool_name, "Write");
        assert_eq!(input["content"], "hi");
        assert!(tool_use_id.is_some());
    }

    #[test]
    fn tolerates_garbage_and_errors() {
        let mut p = ClaudeParser::new();
        assert!(matches!(p.feed("not json").as_slice(), [AdapterEvent::Warning(_)]));
        assert!(p.feed("").is_empty());
        let err = p.feed(r#"{"type":"result","subtype":"error_during_execution","is_error":true,"usage":{}}"#);
        assert!(
            matches!(err.as_slice(), [AdapterEvent::TurnComplete { error: Some(e), .. }] if e == "error_during_execution")
        );
    }

    #[test]
    fn parses_context_usage_model_window_and_compact_boundary() {
        let events = run(include_str!("fixtures/context_compact.jsonl"));

        let ctx: Vec<(i64, Option<i64>)> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::ContextUsage { used_tokens, window_tokens } => Some((*used_tokens, *window_tokens)),
                _ => None,
            })
            .collect();
        // 1) Main assistant message (sub-agent assistant message skipped): 12 + 120000 + 4000 + 388 = 124400, window unknown yet.
        // 2) Result learns claude-opus-5-5's 1_000_000 window (ignoring haiku's 200_000) and re-emits 124400 / 1_000_000.
        // 3) Post-compact assistant message drops to 10 + 50000 + 2500 + 190 = 52700 / 1_000_000.
        assert_eq!(ctx, [(124_400, None), (124_400, Some(1_000_000)), (52_700, Some(1_000_000))]);

        let compacted: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::ContextCompacted { trigger, pre_tokens, post_tokens } => {
                    Some((trigger.as_deref(), *pre_tokens, *post_tokens))
                }
                _ => None,
            })
            .collect();
        assert_eq!(compacted, [(Some("auto"), Some(968_828), Some(52_208))]);

        // Also accepts snake_case compact_metadata / pre_tokens / post_tokens.
        let mut p = ClaudeParser::new();
        let snake = p.feed(
            r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":180000,"post_tokens":24000}}"#,
        );
        assert_eq!(
            snake,
            vec![AdapterEvent::ContextCompacted {
                trigger: Some("manual".into()),
                pre_tokens: Some(180_000),
                post_tokens: Some(24_000),
            }]
        );
    }

    const TASK_PLAN: &str = include_str!("fixtures/task_plan.jsonl");

    #[test]
    fn task_plan_lifecycle_from_fixture() {
        use crate::agents::task_plan::TaskPlanTracker;

        let events = run(TASK_PLAN);
        // `system/init` extracts built-in default tools without `mcp__*` or `TaskCreate/Get/List/Update`,
        // while preserving `Task` and `TaskStop`.
        let defaults = events
            .iter()
            .find_map(|e| match e {
                AdapterEvent::ClaudeDefaultTools { tools, .. } => Some(tools.as_slice()),
                _ => None,
            })
            .expect("default tools");
        assert_eq!(defaults, ["Task", "Bash", "Edit", "Glob", "Grep", "Read", "TaskStop", "Write"]);

        // Replay all emitted TaskPlan ops through TaskPlanTracker with deterministic timestamps.
        let mut tracker = TaskPlanTracker::default();
        let mut t = 1_000_i64;
        let mut updates = Vec::new();
        for ev in &events {
            if let AdapterEvent::TaskPlan(op) = ev {
                t += 1_000;
                if let Some(list) = tracker.apply(op.clone(), t) {
                    updates.push(list);
                }
            }
        }
        assert_eq!(updates.len(), 9, "3 creates + 6 status transitions");

        let final_plan = tracker.tasks();
        assert_eq!(final_plan.len(), 3);
        assert_eq!(final_plan[0].id, "1");
        assert_eq!(final_plan[0].title, "Write a.txt containing A");
        assert_eq!(final_plan[0].active_label.as_deref(), Some("Writing a.txt"));
        assert_eq!(final_plan[0].status, PlanTaskStatus::Completed);
        assert!(final_plan[0].started_at.is_some() && final_plan[0].ended_at > final_plan[0].started_at);

        assert_eq!(final_plan[1].id, "2");
        assert_eq!(final_plan[1].active_label.as_deref(), Some("Writing b.txt"));
        assert_eq!(final_plan[1].status, PlanTaskStatus::Completed);

        assert_eq!(final_plan[2].id, "3");
        assert_eq!(final_plan[2].active_label.as_deref(), Some("Listing files"));
        assert_eq!(final_plan[2].status, PlanTaskStatus::Completed);
    }

    #[test]
    fn task_list_task_get_resync_and_subagent_tasks_ignored() {
        use crate::agents::task_plan::TaskPlanTracker;

        let mut p = ClaudeParser::new();
        let mut tracker = TaskPlanTracker::default();

        // Sub-agent TaskCreate must not pollute the main chat's task plan.
        let _ = p.feed(r#"{"type":"assistant","parent_tool_use_id":"toolu_agent","message":{"id":"ms","content":[{"type":"tool_use","id":"toolu_sub_tc","name":"TaskCreate","input":{"subject":"Sub step","activeForm":"Working"}}]}}"#);
        let sub_res = p.feed(r#"{"type":"user","parent_tool_use_id":"toolu_agent","message":{"role":"user","content":[{"tool_use_id":"toolu_sub_tc","type":"tool_result","content":"Task #1 created successfully: Sub step"}]},"tool_use_result":{"task":{"id":"1","subject":"Sub step"}}}"#);
        assert!(!sub_res.iter().any(|e| matches!(e, AdapterEvent::TaskPlan(_))));

        // Fallback id parsing when `tool_use_result` is absent.
        let _ = p.feed(r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_c4","name":"TaskCreate","input":{"subject":"Build app","activeForm":"Building app"}}]}}"#);
        let c4 = p.feed(r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_c4","type":"tool_result","content":"Task #4 created successfully: Build app"}]}}"#);
        for ev in c4 {
            if let AdapterEvent::TaskPlan(op) = ev {
                tracker.apply(op, 100);
            }
        }
        assert_eq!(tracker.tasks().len(), 1);
        assert_eq!(tracker.tasks()[0].id, "4");
        assert_eq!(tracker.tasks()[0].active_label.as_deref(), Some("Building app"));

        // TaskList resyncs tasks and preserves existing activeForm when omitted by TaskList.
        let _ = p.feed(r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"toolu_list","name":"TaskList","input":{}}]}}"#);
        let list_ev = p.feed(r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_list","type":"tool_result","content":"2 tasks"}]},"tool_use_result":{"tasks":[{"id":"4","subject":"Build app","status":"in_progress"},{"id":"5","subject":"Run tests","status":"pending"}]}}"#);
        for ev in list_ev {
            if let AdapterEvent::TaskPlan(op) = ev {
                tracker.apply(op, 200);
            }
        }
        assert_eq!(tracker.tasks().len(), 2);
        assert_eq!(tracker.tasks()[0].status, PlanTaskStatus::InProgress);
        assert_eq!(tracker.tasks()[0].started_at, Some(200));
        assert_eq!(tracker.tasks()[0].active_label.as_deref(), Some("Building app"));
        assert_eq!(tracker.tasks()[1].id, "5");

        // TaskGet resyncs a single task.
        let _ = p.feed(r#"{"type":"assistant","message":{"id":"m3","content":[{"type":"tool_use","id":"toolu_get","name":"TaskGet","input":{"taskId":"4"}}]}}"#);
        let get_ev = p.feed(r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_get","type":"tool_result","content":"Task #4"}]},"tool_use_result":{"task":{"id":"4","subject":"Build app","status":"completed"}}}"#);
        for ev in get_ev {
            if let AdapterEvent::TaskPlan(op) = ev {
                tracker.apply(op, 500);
            }
        }
        assert_eq!(tracker.tasks()[0].status, PlanTaskStatus::Completed);
        assert_eq!((tracker.tasks()[0].started_at, tracker.tasks()[0].ended_at), (Some(200), Some(500)));
    }
}
