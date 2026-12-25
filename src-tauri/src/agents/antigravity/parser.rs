//! Pure parser for Antigravity (`agy acp`) JSON-RPC notifications and turn results.
//!
//! Translates ACP `session/update` payloads (`agent_thought_chunk`, `agent_message_chunk`, `usage_update`,
//! `tool_call`, `tool_call_update`, `current_mode_update`, `config_option_update`) and `session/prompt`
//! responses into Neuron's normalized [`AdapterEvent`] stream.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::agents::AdapterEvent;
use crate::agents::events::{DeltaChannel, PlanTaskStatus, SubagentStatus, ThreadStatus, TokenUsage};
use crate::agents::task_plan::{PlanTaskDraft, TaskPlanOp, parse_status};

#[derive(Debug, Clone)]
struct ActiveSubagent {
    id: String,
    role: Option<String>,
    conversation_id: Option<String>,
}

#[derive(Debug, Clone)]
struct OpenBlock {
    item_id: String,
    channel: DeltaChannel,
    message_id: Option<String>,
    text: String,
}

#[derive(Debug)]
pub struct AcpParser {
    /// Unique per process so generated item ids never collide across restarts.
    nonce: String,
    block_seq: u64,
    open_block: Option<OpenBlock>,
    started_tools: HashSet<String>,
    finished_tools: HashSet<String>,
    tool_names: HashMap<String, String>,
    tool_inputs: HashMap<String, Value>,
    /// Roles defined via `define_subagent` (`Name` → `Description`).
    defined_roles: HashMap<String, String>,
    /// Sub-agents launched during the active turn.
    subagents: Vec<ActiveSubagent>,
    /// Invocations / follow-up messages sent per sub-agent node id.
    message_counts: HashMap<String, u32>,
    /// Active concrete model id (used for pricing updates and sub-agent model inheritance).
    current_model: Option<String>,
    /// True when the chat is in Neuron's `bypassPermissions` mode (implemented via auto-approve on top of ACP `default`).
    bypass_mode: bool,
    /// Last non-empty ACP `messageId` observed on an assistant or thought chunk (for `session/fork` in `/btw`).
    last_message_id: Option<String>,
}

fn u(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn s_(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|t| !t.trim().is_empty()).map(str::to_string)
}

fn is_hex_8(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Strips an optional ACP collision suffix (`_<8hex>`) appended when a client MCP server shares a name
/// with a globally configured server (e.g. `neuron_58921966` → `neuron`).
fn strip_collision_suffix<'a>(prefix: &str, rest: &'a str) -> Option<&'a str> {
    let after = rest.strip_prefix(prefix)?;
    let after = after.strip_prefix('_')?;
    if let Some((head, tail)) = after.split_once('_')
        && is_hex_8(head)
        && !tail.is_empty()
    {
        return Some(tail);
    }
    (!after.is_empty()).then_some(after)
}

/// Normalizes Antigravity ACP MCP tool names to Neuron's `<server>.<tool>` convention so
/// `activity.rs`, `registry.rs` (`remote_write`/`remote_edit`), and UI tool cards recognize them.
///
/// Handles both:
/// - Lazy calls via `call_mcp_tool` (`{ ServerName, ToolName, Arguments }`)
/// - Eager ACP tools (`mcp_neuron_<tool>`, `mcp_neuron_<8hex>_<tool>`, `mcp_neuron_remote_<tool>`)
pub fn normalize_mcp_tool(raw_name: &str, raw_input: &Value) -> (String, Value) {
    if raw_name == "call_mcp_tool" {
        let server = raw_input.get("ServerName").and_then(Value::as_str).filter(|t| !t.is_empty());
        let tool = raw_input.get("ToolName").and_then(Value::as_str).filter(|t| !t.is_empty());
        let args = raw_input.get("Arguments").cloned().unwrap_or(Value::Null);
        return match (server, tool) {
            (Some(srv), Some(t)) => {
                let norm_srv = if srv == "neuron_remote" || srv.strip_prefix("neuron_remote_").is_some_and(is_hex_8) {
                    "neuron_remote"
                } else if srv == "neuron" || srv.strip_prefix("neuron_").is_some_and(is_hex_8) {
                    "neuron"
                } else {
                    srv
                };
                (format!("{norm_srv}.{t}"), args)
            }
            (None, Some(t)) => (t.to_string(), args),
            _ => (raw_name.to_string(), raw_input.clone()),
        };
    }

    if let Some(rest) = raw_name.strip_prefix("mcp_") {
        if let Some(tool) = strip_collision_suffix("neuron_remote", rest) {
            return (format!("neuron_remote.{tool}"), raw_input.clone());
        }
        if let Some(tool) = strip_collision_suffix("neuron", rest) {
            return (format!("neuron.{tool}"), raw_input.clone());
        }
    }

    (raw_name.to_string(), raw_input.clone())
}

/// Maps an ACP `modeId` to Neuron's permission mode id.
pub fn neuron_mode(acp_mode: &str) -> &'static str {
    match acp_mode {
        "accept-edits" => "acceptEdits",
        "auto" => "auto",
        "plan" => "plan",
        _ => "manual",
    }
}

/// Resolves the active concrete model id from an ACP `configOptions` array (e.g. `model="gemini-4-carbon"`
/// + `thought_level="low"` → `"gemini-4-carbon-low"`, fixed model `"gemini-pro-orchestrator-neon"` → as-is).
pub fn concrete_model_from_config_options(options: &[Value]) -> Option<String> {
    let model = options
        .iter()
        .find(|o| o.get("id").and_then(Value::as_str) == Some("model"))
        .and_then(|o| o.get("currentValue").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let thought_opt = options.iter().find(|o| o.get("id").and_then(Value::as_str) == Some("thought_level"));
    let thought = thought_opt
        .filter(|o| o.get("options").and_then(Value::as_array).is_some_and(|a| !a.is_empty()))
        .and_then(|o| o.get("currentValue").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "none");
    match thought {
        Some(level) if !model.ends_with(&format!("-{level}")) && !model.starts_with("gemini-pro-orchestrator") => {
            Some(format!("{model}-{level}"))
        }
        _ => Some(model.to_string()),
    }
}

/// Extracts readable tool output text from an ACP `tool_call` / `tool_call_update` payload.
fn extract_tool_output(update: &Value, is_error: bool) -> String {
    if let Some(raw) = update.get("rawOutput") {
        if let Some(s) = raw.as_str() {
            if !s.is_empty() {
                return s.to_string();
            }
        } else if let Some(obj) = raw.as_object() {
            for key in ["output", "error", "message", "text"] {
                if let Some(s) = obj.get(key).and_then(Value::as_str).filter(|t| !t.is_empty()) {
                    return s.to_string();
                }
            }
        }
    }

    if let Some(items) = update.get("content").and_then(Value::as_array) {
        let mut parts = Vec::new();
        for item in items {
            if item.get("type").and_then(Value::as_str) == Some("content")
                && let Some(text) = item.pointer("/content/text").and_then(Value::as_str)
                && !text.is_empty()
            {
                parts.push(text);
            }
        }
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }

    if is_error { crate::tr!("L'outil a échoué.", "Tool failed.") } else { String::new() }
}

fn extract_conversation_id(update: &Value, output: &str) -> Option<String> {
    let from_val = |v: &Value| {
        v.get("conversationId")
            .or_else(|| v.get("conversation_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    if let Some(raw) = update.get("rawOutput")
        && let Some(cid) = from_val(raw)
    {
        return Some(cid);
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(output.trim())
        && let Some(cid) = from_val(&parsed)
    {
        return Some(cid);
    }
    // Fallback: look for `"conversationId": "<id>"` or `conversationId: <id>` inside prose/formatted output.
    for needle in ["\"conversationId\"", "\"conversation_id\"", "conversationId", "conversation_id"] {
        if let Some(idx) = output.find(needle) {
            let after = &output[idx + needle.len()..];
            if let Some(colon) = after.find(':') {
                let rest = after[colon + 1..].trim_start();
                let cid = if let Some(rest) = rest.strip_prefix('"') {
                    rest.find('"').map(|end| rest[..end].trim())
                } else {
                    rest.split(|c: char| c.is_whitespace() || matches!(c, ',' | '}' | ']' | ')' | ';'))
                        .next()
                        .map(str::trim)
                };
                if let Some(cid) = cid.filter(|s| !s.is_empty()) {
                    return Some(cid.to_string());
                }
            }
        }
    }
    None
}

fn subagent_event(id: String, status: SubagentStatus) -> AdapterEvent {
    AdapterEvent::Subagent {
        tool_call_id: id,
        description: None,
        subagent_type: None,
        status,
        tool_uses: None,
        tokens: None,
        last_tool: None,
        agent: Some("antigravity".into()),
        model: None,
        parent_id: None,
        parent_node_id: None,
        prompt: None,
        output: None,
        message_count: None,
    }
}

fn resolve_subagent_model(requested: Option<&str>, parent_model: Option<&str>) -> Option<String> {
    match requested.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("inherit") => parent_model.map(str::to_string),
        Some(explicit) => Some(explicit.to_string()),
    }
}

impl AcpParser {
    pub fn new(nonce: impl Into<String>) -> Self {
        Self {
            nonce: nonce.into(),
            block_seq: 0,
            open_block: None,
            started_tools: HashSet::new(),
            finished_tools: HashSet::new(),
            tool_names: HashMap::new(),
            tool_inputs: HashMap::new(),
            defined_roles: HashMap::new(),
            subagents: Vec::new(),
            message_counts: HashMap::new(),
            current_model: None,
            bypass_mode: false,
            last_message_id: None,
        }
    }

    pub fn set_current_model(&mut self, model: Option<String>) {
        self.current_model = model;
    }

    pub fn set_bypass_mode(&mut self, bypass: bool) {
        self.bypass_mode = bypass;
    }

    pub fn last_message_id(&self) -> Option<&str> {
        self.last_message_id.as_deref()
    }

    fn next_block_id(&mut self) -> String {
        self.block_seq += 1;
        format!("agy:{}:b{}", self.nonce, self.block_seq)
    }

    pub fn flush_open_block(&mut self, out: &mut Vec<AdapterEvent>) {
        if let Some(block) = self.open_block.take() {
            if !block.text.trim().is_empty() {
                out.push(AdapterEvent::BlockCompleted {
                    item_id: block.item_id,
                    channel: block.channel,
                    text: block.text.trim_end().to_string(),
                });
            }
        }
    }

    fn on_chunk(&mut self, channel: DeltaChannel, update: &Value, out: &mut Vec<AdapterEvent>) {
        let Some(text) = update.pointer("/content/text").and_then(Value::as_str).filter(|t| !t.is_empty()) else {
            return;
        };
        let message_id = update.get("messageId").and_then(Value::as_str).map(str::to_string);
        if let Some(mid) = message_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            self.last_message_id = Some(mid.to_string());
        }
        let same_block = self.open_block.as_ref().is_some_and(|b| b.channel == channel && b.message_id == message_id);

        if !same_block {
            self.flush_open_block(out);
            let item_id = self.next_block_id();
            out.push(AdapterEvent::Status { status: ThreadStatus::Thinking, detail: None });
            self.open_block = Some(OpenBlock { item_id, channel, message_id, text: String::new() });
        }

        if let Some(block) = self.open_block.as_mut() {
            block.text.push_str(text);
            out.push(AdapterEvent::TextDelta { item_id: block.item_id.clone(), channel, text: text.to_string() });
        }
    }

    /// Processes an ACP `session/update` notification's `params.update` object.
    pub fn on_update(&mut self, update: &Value) -> Vec<AdapterEvent> {
        let mut out = Vec::new();
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("agent_thought_chunk") => self.on_chunk(DeltaChannel::Thinking, update, &mut out),
            Some("agent_message_chunk") => self.on_chunk(DeltaChannel::Text, update, &mut out),
            Some("usage_update") => {
                let used = update.get("used").and_then(Value::as_i64).unwrap_or(0);
                let size = update.get("size").and_then(Value::as_i64).filter(|&s| s > 0);
                if used > 0 {
                    out.push(AdapterEvent::ContextUsage { used_tokens: used, window_tokens: size });
                }
            }
            Some("tool_call" | "tool_call_update") => self.on_tool(update, &mut out),
            Some("current_mode_update") => {
                if let Some(mode_id) = update.get("currentModeId").and_then(Value::as_str)
                    && !(self.bypass_mode && mode_id == "default")
                {
                    out.push(AdapterEvent::ModeChanged(neuron_mode(mode_id).to_string()));
                }
            }
            Some("config_option_update") => {
                if let Some(opts) = update.get("configOptions").and_then(Value::as_array)
                    && let Some(model) = concrete_model_from_config_options(opts)
                    && self.current_model.as_deref() != Some(model.as_str())
                {
                    self.current_model = Some(model.clone());
                    out.push(AdapterEvent::ModelChanged(model));
                }
            }
            _ => {}
        }
        out
    }

    fn on_tool(&mut self, update: &Value, out: &mut Vec<AdapterEvent>) {
        let Some(tool_id) = update.get("toolCallId").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return;
        };
        let raw_name = update
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self.tool_names.get(tool_id).cloned())
            .unwrap_or_else(|| "outil".into());
        let raw_input = update
            .get("rawInput")
            .or_else(|| update.get("args"))
            .cloned()
            .or_else(|| self.tool_inputs.get(tool_id).cloned())
            .unwrap_or(Value::Null);
        let (name, input) = normalize_mcp_tool(&raw_name, &raw_input);
        let status = update.get("status").and_then(Value::as_str).unwrap_or("");

        if self.started_tools.insert(tool_id.to_string()) {
            self.flush_open_block(out);
            self.tool_names.insert(tool_id.to_string(), name.clone());
            self.tool_inputs.insert(tool_id.to_string(), input.clone());

            match name.as_str() {
                "define_subagent" => {
                    if let (Some(role_name), Some(desc)) = (s_(&input, "Name"), s_(&input, "Description")) {
                        self.defined_roles.insert(role_name, desc);
                    }
                }
                "invoke_subagent" => {
                    let role = s_(&input, "Role");
                    let type_name = s_(&input, "TypeName");
                    let label = role
                        .clone()
                        .or_else(|| type_name.as_deref().and_then(|t| self.defined_roles.get(t)).cloned())
                        .or_else(|| type_name.clone());
                    let model = resolve_subagent_model(s_(&input, "Model").as_deref(), self.current_model.as_deref());
                    let prompt = s_(&input, "Prompt");
                    self.subagents.push(ActiveSubagent {
                        id: tool_id.to_string(),
                        role: role.or_else(|| label.clone()),
                        conversation_id: None,
                    });
                    self.message_counts.insert(tool_id.to_string(), 1);
                    let mut event = subagent_event(tool_id.to_string(), SubagentStatus::Running);
                    if let AdapterEvent::Subagent {
                        description,
                        subagent_type,
                        model: ev_model,
                        prompt: ev_prompt,
                        message_count,
                        ..
                    } = &mut event
                    {
                        *description = label;
                        *subagent_type = type_name;
                        *ev_model = model;
                        *ev_prompt = prompt;
                        *message_count = Some(1);
                    }
                    out.push(event);
                }
                "browser_subagent" => {
                    self.subagents.push(ActiveSubagent {
                        id: tool_id.to_string(),
                        role: Some("browser_subagent".into()),
                        conversation_id: None,
                    });
                    self.message_counts.insert(tool_id.to_string(), 1);
                    let mut event = subagent_event(tool_id.to_string(), SubagentStatus::Running);
                    if let AdapterEvent::Subagent { description, subagent_type, message_count, .. } = &mut event {
                        *description = Some("browser_subagent".into());
                        *subagent_type = Some("browser_subagent".into());
                        *message_count = Some(1);
                    }
                    out.push(event);
                }
                "send_message" => {
                    let target = s_(&input, "Recipient").or_else(|| s_(&input, "recipient"));
                    let matched_id = if let Some(t) = target.as_deref() {
                        self.subagents
                            .iter()
                            .find(|sub| sub.conversation_id.as_deref() == Some(t) || sub.role.as_deref() == Some(t))
                            .map(|sub| sub.id.clone())
                    } else {
                        None
                    }
                    .or_else(|| (self.subagents.len() == 1).then(|| self.subagents[0].id.clone()));

                    if let Some(node_id) = matched_id {
                        let count = self.message_counts.entry(node_id.clone()).or_insert(1);
                        *count = count.saturating_add(1);
                        let mut event = subagent_event(node_id, SubagentStatus::Running);
                        if let AdapterEvent::Subagent { prompt, message_count, .. } = &mut event {
                            *prompt = s_(&input, "Message").or_else(|| s_(&input, "message"));
                            *message_count = Some(*count);
                        }
                        out.push(event);
                    }
                }
                _ => {}
            }

            out.push(AdapterEvent::ToolCallStart {
                id: tool_id.to_string(),
                name: name.clone(),
                input: input.clone(),
                parent_id: None,
            });
        }

        if matches!(status, "completed" | "failed") && self.finished_tools.insert(tool_id.to_string()) {
            let is_error = status == "failed";
            let final_output = extract_tool_output(update, is_error);

            if name == "update_steps" && !is_error {
                let drafts: Vec<PlanTaskDraft> = input
                    .get("steps")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|step_val| {
                        let title = step_val
                            .get("title")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|t| !t.is_empty())?
                            .to_string();
                        let st = step_val
                            .get("status")
                            .and_then(Value::as_str)
                            .and_then(parse_status)
                            .unwrap_or(PlanTaskStatus::Pending);
                        Some(PlanTaskDraft { id: None, title, active_label: None, status: st })
                    })
                    .collect();
                if !drafts.is_empty() {
                    out.push(AdapterEvent::TaskPlan(TaskPlanOp::ReplaceList(drafts)));
                }
            } else if name == "manage_subagents" && !is_error {
                let action = input.get("Action").and_then(Value::as_str);
                let kill_all = action == Some("kill_all");
                let kill_ids: Vec<&str> = input
                    .get("ConversationIds")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if kill_all {
                    out.extend(self.end_subagents(SubagentStatus::Completed));
                } else if action == Some("kill") && !kill_ids.is_empty() {
                    let mut ended = Vec::new();
                    self.subagents.retain(|sub| {
                        let matched = sub.conversation_id.as_deref().is_some_and(|cid| kill_ids.contains(&cid));
                        if matched {
                            ended.push(sub.id.clone());
                        }
                        !matched
                    });
                    if ended.is_empty() && !self.subagents.is_empty() && kill_ids.len() >= self.subagents.len() {
                        out.extend(self.end_subagents(SubagentStatus::Completed));
                    } else {
                        out.extend(ended.into_iter().map(|id| subagent_event(id, SubagentStatus::Completed)));
                    }
                }
            } else if name == "invoke_subagent" {
                if is_error {
                    self.subagents.retain(|s| s.id != tool_id);
                    out.push(subagent_event(tool_id.to_string(), SubagentStatus::Failed));
                } else if let Some(cid) = extract_conversation_id(update, &final_output)
                    && let Some(sub) = self.subagents.iter_mut().find(|s| s.id == tool_id)
                {
                    sub.conversation_id = Some(cid);
                }
            } else if name == "browser_subagent" {
                self.subagents.retain(|s| s.id != tool_id);
                let mut event = subagent_event(
                    tool_id.to_string(),
                    if is_error { SubagentStatus::Failed } else { SubagentStatus::Completed },
                );
                if let AdapterEvent::Subagent { output: sub_out, .. } = &mut event {
                    *sub_out = (!final_output.trim().is_empty()).then(|| final_output.clone());
                }
                out.push(event);
            }

            out.push(AdapterEvent::ToolCallResult { id: tool_id.to_string(), output: final_output, is_error });
            out.push(AdapterEvent::Status { status: ThreadStatus::Thinking, detail: None });
        }
    }

    fn end_subagents(&mut self, status: SubagentStatus) -> Vec<AdapterEvent> {
        self.subagents.drain(..).map(|sub| subagent_event(sub.id, status)).collect()
    }

    /// Processes the JSON-RPC response (`result` or `error`) to a `session/prompt` request.
    pub fn on_prompt_result(
        &mut self,
        result: Option<&Value>,
        error: Option<&Value>,
        duration_ms: Option<i64>,
    ) -> Vec<AdapterEvent> {
        let mut out = Vec::new();
        self.flush_open_block(&mut out);

        // `ask_question` stays `pending` at `end_turn` while waiting for the user's next message: close its
        // tool block cleanly so the timeline does not leave a dangling running badge.
        let pending_questions: Vec<String> = self
            .started_tools
            .iter()
            .filter(|id| {
                !self.finished_tools.contains(*id)
                    && self.tool_names.get(*id).map(String::as_str) == Some("ask_question")
            })
            .cloned()
            .collect();
        for qid in pending_questions {
            self.finished_tools.insert(qid.clone());
            out.push(AdapterEvent::ToolCallResult { id: qid, output: String::new(), is_error: false });
        }

        let stop_reason = result.and_then(|r| r.get("stopReason")).and_then(Value::as_str);
        let cancelled = stop_reason == Some("cancelled");
        let err_msg = error.map(format_rpc_error);

        let sub_status =
            if err_msg.is_some() || cancelled { SubagentStatus::Failed } else { SubagentStatus::Completed };
        out.extend(self.end_subagents(sub_status));

        // ACP `usage.outputTokens` already includes `thoughtTokens` (`inputTokens + outputTokens = totalTokens`).
        let usage = result
            .and_then(|r| r.get("usage"))
            .map(|u_| TokenUsage {
                input: u(u_, "inputTokens"),
                output: u(u_, "outputTokens"),
                cache_read: u(u_, "cachedReadTokens"),
                cache_write: u(u_, "cachedWriteTokens"),
                cost_usd: 0.0,
            })
            .unwrap_or_default();

        out.push(AdapterEvent::TurnComplete { usage, duration_ms, error: err_msg });
        out
    }
}

/// Formats a JSON-RPC `error` object into a readable message (preserving "session not found" hints for `-32002`).
pub fn format_rpc_error(err: &Value) -> String {
    let code = err.get("code").and_then(Value::as_i64);
    let msg = err.get("message").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let detail = err
        .pointer("/data/details")
        .or_else(|| err.get("data"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if code == Some(-32002) {
        return match (msg, detail) {
            (Some(m), Some(d)) if !m.contains(d) => format!("session not found: {m} ({d})"),
            (Some(m), _) => {
                let lower = m.to_lowercase();
                if lower.contains("not found")
                    && (lower.contains("session") || lower.contains("conversation") || lower.contains("thread"))
                {
                    m.to_string()
                } else {
                    format!("session not found: {m}")
                }
            }
            _ => "session not found".to_string(),
        };
    }

    match (msg, detail) {
        (Some(m), Some(d)) if !m.contains(d) => format!("{m}: {d}"),
        (Some(m), _) => m.to_string(),
        (None, Some(d)) => d.to_string(),
        (None, None) => crate::tr!("Erreur Antigravity", "Antigravity error"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_lazy_and_eager_mcp_tool_names() {
        // Lazy `call_mcp_tool`
        let (name, args) = normalize_mcp_tool(
            "call_mcp_tool",
            &json!({"ServerName": "neuron_remote", "ToolName": "remote_read", "Arguments": {"path": "a.rs"}}),
        );
        assert_eq!(name, "neuron_remote.remote_read");
        assert_eq!(args["path"], "a.rs");

        // Eager without collision
        let (name, _) = normalize_mcp_tool("mcp_neuron_remote_remote_edit", &json!({"path": "b.rs"}));
        assert_eq!(name, "neuron_remote.remote_edit");
        let (name, _) = normalize_mcp_tool("mcp_neuron_neuron_memory", &json!({"action": "read"}));
        assert_eq!(name, "neuron.neuron_memory");

        // Eager with ACP 8-hex collision suffix (observed when global `neuron` MCP is also registered)
        let (name, _) = normalize_mcp_tool("mcp_neuron_58921966_neuron_chats_send", &json!({"action": "send"}));
        assert_eq!(name, "neuron.neuron_chats_send");
        let (name, _) = normalize_mcp_tool("mcp_neuron_remote_deadbeef_remote_run", &json!({"command": "ls"}));
        assert_eq!(name, "neuron_remote.remote_run");

        // Unrelated external MCP server stays intact
        let (name, _) = normalize_mcp_tool("mcp_Roblox_Studio_execute_luau", &json!({}));
        assert_eq!(name, "mcp_Roblox_Studio_execute_luau");
    }

    #[test]
    fn streams_thinking_text_and_usage_without_double_counting_thoughts() {
        let mut p = AcpParser::new("t1");
        let e1 = p.on_update(&json!({
            "sessionUpdate": "agent_thought_chunk",
            "messageId": "step-1",
            "content": {"type": "text", "text": "Thinking "}
        }));
        let e2 = p.on_update(&json!({
            "sessionUpdate": "agent_thought_chunk",
            "messageId": "step-1",
            "content": {"type": "text", "text": "hard."}
        }));
        let e3 = p.on_update(&json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": "step-1",
            "content": {"type": "text", "text": "Done."}
        }));
        let e4 = p.on_update(&json!({
            "sessionUpdate": "usage_update",
            "used": 13_778,
            "size": 1_048_576,
            "_meta": {"antigravity": {"turnUsage": {"inputTokens": 13443, "outputTokens": 335, "thoughtTokens": 330}}}
        }));
        let e5 = p.on_prompt_result(
            Some(&json!({
                "stopReason": "end_turn",
                "usage": {
                    "inputTokens": 13443,
                    "outputTokens": 335,
                    "cachedReadTokens": 4096,
                    "cachedWriteTokens": 0,
                    "thoughtTokens": 330,
                    "totalTokens": 13778
                }
            })),
            None,
            Some(1200),
        );

        let all: Vec<AdapterEvent> = [e1, e2, e3, e4, e5].into_iter().flatten().collect();
        assert!(all.iter().any(|e| matches!(
            e,
            AdapterEvent::BlockCompleted { channel: DeltaChannel::Thinking, text, .. } if text == "Thinking hard."
        )));
        assert!(all.iter().any(|e| matches!(
            e,
            AdapterEvent::BlockCompleted { channel: DeltaChannel::Text, text, .. } if text == "Done."
        )));
        assert!(
            all.iter().any(|e| matches!(
                e,
                AdapterEvent::ContextUsage { used_tokens: 13_778, window_tokens: Some(1_048_576) }
            ))
        );
        // `output` is 335 (NOT 335 + 330) because ACP `outputTokens` already includes `thoughtTokens`.
        assert!(all.iter().any(|e| matches!(
            e,
            AdapterEvent::TurnComplete { usage, duration_ms: Some(1200), error: None }
                if usage.input == 13443 && usage.output == 335 && usage.cache_read == 4096
        )));
    }

    #[test]
    fn handles_instant_completed_update_steps_and_subagents() {
        let mut p = AcpParser::new("t2");
        p.set_current_model(Some("gemini-4-carbon-low".into()));

        // Tool arriving ALREADY completed (observed on second `update_steps` in ACP)
        let evs = p.on_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_1",
            "name": "update_steps",
            "status": "completed",
            "rawInput": {"steps": [{"title": "Check note", "status": "done"}, {"title": "Report", "status": "in_progress"}]}
        }));
        assert!(evs.iter().any(
            |e| matches!(e, AdapterEvent::ToolCallStart { id, name, .. } if id == "call_1" && name == "update_steps")
        ));
        assert!(
            evs.iter().any(|e| matches!(e, AdapterEvent::TaskPlan(TaskPlanOp::ReplaceList(list)) if list.len() == 2))
        );
        assert!(
            evs.iter().any(|e| matches!(e, AdapterEvent::ToolCallResult { id, is_error: false, .. } if id == "call_1"))
        );

        // Sub-agent launched with inherited model, then killed via `manage_subagents`
        let sub_start = p.on_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_sub",
            "name": "invoke_subagent",
            "status": "in_progress",
            "rawInput": {"Role": "Note Reader", "TypeName": "research", "Prompt": "Read note.txt"}
        }));
        assert!(sub_start.iter().any(|e| matches!(
            e,
            AdapterEvent::Subagent {
                tool_call_id,
                description: Some(d),
                subagent_type: Some(t),
                model: Some(m),
                status: SubagentStatus::Running,
                ..
            } if tool_call_id == "call_sub" && d == "Note Reader" && t == "research" && m == "gemini-4-carbon-low"
        )));

        let kill = p.on_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_kill",
            "name": "manage_subagents",
            "status": "completed",
            "rawInput": {"Action": "kill", "ConversationIds": ["770df6b0-2c2a-411a-be50-af699e666cee"]}
        }));
        assert!(kill.iter().any(|e| matches!(
            e,
            AdapterEvent::Subagent { tool_call_id, status: SubagentStatus::Completed, .. } if tool_call_id == "call_sub"
        )));
        assert!(p.subagents.is_empty());
    }

    #[test]
    fn closes_pending_ask_question_at_end_turn_and_keeps_bypass_mode() {
        let mut p = AcpParser::new("t3");
        p.set_bypass_mode(true);
        // `default` mode update from ACP must not override Neuron's `bypassPermissions`.
        assert!(p.on_update(&json!({"sessionUpdate": "current_mode_update", "currentModeId": "default"})).is_empty());

        let _ = p.on_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_q",
            "name": "ask_question",
            "status": "in_progress",
            "rawInput": {"questions": [{"question": "Pick one", "options": ["A", "B"]}]}
        }));
        let _ = p.on_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_q",
            "name": "ask_question",
            "status": "pending"
        }));
        let _ = p.on_update(&json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": null,
            "content": {"type": "text", "text": "\nPick one\n- [1] A\n- [2] B\n"}
        }));
        let end = p.on_prompt_result(Some(&json!({"stopReason": "end_turn", "usage": {}})), None, None);
        assert!(end.iter().any(|e| matches!(
            e,
            AdapterEvent::ToolCallResult { id, is_error: false, .. } if id == "call_q"
        )));
        assert!(end.iter().any(|e| matches!(
            e,
            AdapterEvent::BlockCompleted { channel: DeltaChannel::Text, text, .. } if text.contains("Pick one")
        )));
    }

    #[test]
    fn extracts_concrete_model_from_config_options() {
        let opts = json!([
            {"id": "model", "currentValue": "gemini-4-carbon"},
            {"id": "thought_level", "currentValue": "low", "options": [{"value": "low"}, {"value": "medium"}]}
        ]);
        assert_eq!(
            concrete_model_from_config_options(opts.as_array().unwrap()).as_deref(),
            Some("gemini-4-carbon-low")
        );

        let orch = json!([
            {"id": "model", "currentValue": "gemini-pro-orchestrator-neon"},
            {"id": "thought_level", "currentValue": "high", "options": [{"value": "high"}]}
        ]);
        assert_eq!(
            concrete_model_from_config_options(orch.as_array().unwrap()).as_deref(),
            Some("gemini-pro-orchestrator-neon")
        );
    }

    #[test]
    fn formats_rpc_not_found_error_for_stale_session_detection() {
        let err = json!({"code": -32002, "message": "Resource not found"});
        let msg = format_rpc_error(&err);
        assert!(msg.to_lowercase().contains("not found") && msg.to_lowercase().contains("session"));
    }

    #[test]
    fn tracks_invoke_subagent_conversation_id_for_send_message_and_selective_kill() {
        let mut p = AcpParser::new("test");

        // Spawn two concurrent Antigravity subagents via invoke_subagent.
        let s1 = p.on_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_1",
            "name": "invoke_subagent",
            "status": "in_progress",
            "rawInput": {"TypeName": "research", "Role": "Backend Auditor", "Prompt": "Audit Rust"}
        }));
        assert!(s1.iter().any(|e| matches!(
            e,
            AdapterEvent::Subagent { tool_call_id, status: SubagentStatus::Running, agent, .. }
                if tool_call_id == "call_1" && agent.as_deref() == Some("antigravity")
        )));

        let s2 = p.on_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_2",
            "name": "invoke_subagent",
            "status": "in_progress",
            "rawInput": {"TypeName": "research", "Role": "Frontend Auditor", "Prompt": "Audit React"}
        }));
        assert!(
            s2.iter().any(|e| matches!(e, AdapterEvent::Subagent { tool_call_id, .. } if tool_call_id == "call_2"))
        );

        // Immediate ToolCallResult carries conversationId and must NOT finish the async subagent.
        let r1 = p.on_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_1",
            "status": "completed",
            "rawOutput": {"conversationId": "conv-aaa"}
        }));
        assert!(!r1.iter().any(|e| matches!(e, AdapterEvent::Subagent { .. })));

        let r2 = p.on_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_2",
            "status": "completed",
            "rawOutput": "Launched subagent conversationId: conv-bbb"
        }));
        assert!(!r2.iter().any(|e| matches!(e, AdapterEvent::Subagent { .. })));

        // send_message routes precisely to conv-bbb -> call_2 and increments message_count.
        let msg = p.on_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_msg",
            "name": "send_message",
            "status": "in_progress",
            "rawInput": {"Recipient": "conv-bbb", "Message": "Check Zustand stores"}
        }));
        assert!(msg.iter().any(|e| matches!(
            e,
            AdapterEvent::Subagent { tool_call_id, status: SubagentStatus::Running, message_count: Some(2), .. }
                if tool_call_id == "call_2"
        )));

        // Selective kill of conv-aaa closes ONLY call_1, keeping call_2 active.
        let kill = p.on_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_kill",
            "name": "manage_subagents",
            "status": "completed",
            "rawInput": {"Action": "kill", "ConversationIds": ["conv-aaa"]},
            "rawOutput": "killed"
        }));
        assert!(kill.iter().any(|e| matches!(
            e,
            AdapterEvent::Subagent { tool_call_id, status: SubagentStatus::Completed, .. } if tool_call_id == "call_1"
        )));
        assert!(
            !kill.iter().any(|e| matches!(e, AdapterEvent::Subagent { tool_call_id, .. } if tool_call_id == "call_2"))
        );
        assert_eq!(p.subagents.len(), 1);
        assert_eq!(p.subagents[0].id, "call_2");
    }

    #[test]
    fn tracks_last_non_empty_message_id() {
        let mut p = AcpParser::new("test");
        assert_eq!(p.last_message_id(), None);

        let _ = p.on_update(&json!({
            "sessionUpdate": "agent_thought_chunk",
            "messageId": "step-1",
            "content": {"type": "text", "text": "thinking"}
        }));
        assert_eq!(p.last_message_id(), Some("step-1"));

        let _ = p.on_update(&json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": null,
            "content": {"type": "text", "text": "more"}
        }));
        assert_eq!(p.last_message_id(), Some("step-1"));

        let _ = p.on_update(&json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": "   ",
            "content": {"type": "text", "text": "blank id"}
        }));
        assert_eq!(p.last_message_id(), Some("step-1"));

        let _ = p.on_update(&json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": "step-2",
            "content": {"type": "text", "text": "done"}
        }));
        assert_eq!(p.last_message_id(), Some("step-2"));
    }
}
