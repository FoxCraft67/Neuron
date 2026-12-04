//! Pure parser for Antigravity (`agy`) `--output-format stream-json` output.
//!
//! Events: `init` (conversation id, model), `step_update` (user_input | agent_response with `text_delta` |
//! tool with `tool_info`; state ACTIVE → DONE; per-step `usage`), `result` (end of turn; its usage is
//! cumulative over the session, so per-turn usage is summed from the steps instead).
//!
//! Sub-agents: an `invoke_subagent` step (`step_type: subagent`, `subagent_info.subagents[]`: role, type, prompt)
//! launches them and is done as soon as they run; they work on their own until `manage_subagents` kills them
//! (`kill_all`, or the roles it lists) or the turn ends.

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

#[derive(Debug)]
pub struct AntigravityParser {
    /// Unique per process: step indexes may restart when a conversation is resumed.
    nonce: String,
    texts: HashMap<u64, String>,
    started_tools: HashSet<u64>,
    finished_tools: HashSet<u64>,
    turn_usage: TokenUsage,
    /// True once at least one step in the current turn reported per-step usage (used for context size).
    turn_saw_step_context: bool,
    /// Roles defined via `define_subagent` (`Name` → `Description`).
    defined_roles: HashMap<String, String>,
    /// Running sub-agents.
    subagents: Vec<ActiveSubagent>,
    /// Sub-agent `conversation_id` (learned on `invoke_subagent` DONE) → stable node id.
    conv_to_node: HashMap<String, String>,
    /// Invocations / follow-up messages sent per node id.
    message_counts: HashMap<String, u32>,
}

fn u(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// Context tokens from an Antigravity `usage` object (`step_update.usage` or fallback `result.usage`).
fn context_from_usage(usage: Option<&Value>) -> Option<i64> {
    let u_ = usage?;
    let input = u(u_, "input_tokens") + u(u_, "cache_read_tokens");
    let output = u(u_, "output_tokens");
    let used = if input > 0 { input + output } else { u(u_, "total_tokens") };
    (used > 0).then(|| i64::try_from(used).unwrap_or(i64::MAX))
}

fn s_(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|t| !t.trim().is_empty()).map(str::to_string)
}

/// An Antigravity sub-agent's state (fields left `None` keep their previous value in the UI).
fn subagent(id: String, status: SubagentStatus) -> AdapterEvent {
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

/// `Killed roles: A, B` in `manage_subagents`' output.
fn killed_roles(output: &str) -> Vec<&str> {
    output
        .lines()
        .find_map(|l| l.trim().strip_prefix("Killed roles:"))
        .map(|roles| roles.split(',').map(str::trim).filter(|r| !r.is_empty()).collect())
        .unwrap_or_default()
}

impl AntigravityParser {
    pub fn new(nonce: impl Into<String>) -> Self {
        Self {
            nonce: nonce.into(),
            texts: HashMap::new(),
            started_tools: HashSet::new(),
            finished_tools: HashSet::new(),
            turn_usage: TokenUsage::default(),
            turn_saw_step_context: false,
            defined_roles: HashMap::new(),
            subagents: Vec::new(),
            conv_to_node: HashMap::new(),
            message_counts: HashMap::new(),
        }
    }

    fn id(&self, step: u64) -> String {
        format!("agy:{}:{step}", self.nonce)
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
        match v.get("event").and_then(Value::as_str) {
            Some("init") => {
                let Some(session_ref) = v.get("conversation_id").and_then(Value::as_str) else { return Vec::new() };
                vec![AdapterEvent::SessionInit {
                    session_ref: session_ref.to_string(),
                    model: v.pointer("/init/model").and_then(Value::as_str).map(str::to_string),
                }]
            }
            Some("step_update") => v.get("step_update").map(|s| self.on_step(s)).unwrap_or_default(),
            Some("result") => self.on_result(v.get("result").unwrap_or(&Value::Null)),
            _ => Vec::new(),
        }
    }

    fn add_usage(&mut self, usage: Option<&Value>, out: &mut Vec<AdapterEvent>) {
        if let Some(u_) = usage {
            self.turn_usage.add(&TokenUsage {
                input: u(u_, "input_tokens"),
                output: u(u_, "output_tokens") + u(u_, "thinking_tokens"),
                cache_read: u(u_, "cache_read_tokens"),
                cache_write: 0,
                cost_usd: 0.0,
            });
            if let Some(used_tokens) = context_from_usage(Some(u_)) {
                self.turn_saw_step_context = true;
                out.push(AdapterEvent::ContextUsage { used_tokens, window_tokens: None });
            }
        }
    }

    fn on_step(&mut self, s: &Value) -> Vec<AdapterEvent> {
        let step = s.get("step_index").and_then(Value::as_u64).unwrap_or(0);
        let state = s.get("state").and_then(Value::as_str).unwrap_or("");
        let done = state != "ACTIVE";
        let mut out = Vec::new();
        match s.get("step_type").and_then(Value::as_str) {
            Some("agent_response") => {
                if !done && !self.texts.contains_key(&step) {
                    out.push(AdapterEvent::Status { status: ThreadStatus::Thinking, detail: None });
                }
                if let Some(delta) = s.get("text_delta").and_then(Value::as_str).filter(|d| !d.is_empty()) {
                    self.texts.entry(step).or_default().push_str(delta);
                    out.push(AdapterEvent::TextDelta {
                        item_id: self.id(step),
                        channel: DeltaChannel::Text,
                        text: delta.to_string(),
                    });
                }
                if done {
                    self.add_usage(s.get("usage"), &mut out);
                    if let Some(text) = self.texts.remove(&step).filter(|t| !t.trim().is_empty()) {
                        out.push(AdapterEvent::BlockCompleted {
                            item_id: self.id(step),
                            channel: DeltaChannel::Text,
                            text: text.trim_end().to_string(),
                        });
                    }
                }
            }
            Some("tool") => {
                let raw_name = s
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .or_else(|| s.pointer("/tool_info/name").and_then(Value::as_str))
                    .unwrap_or("outil");
                let raw_params = s.pointer("/tool_info/parameters").cloned().unwrap_or(Value::Null);
                let (name, input) = if raw_name == "call_mcp_tool" {
                    let server = raw_params.get("ServerName").and_then(Value::as_str).filter(|t| !t.is_empty());
                    let tool = raw_params.get("ToolName").and_then(Value::as_str).filter(|t| !t.is_empty());
                    match (server, tool) {
                        (Some(srv), Some(t)) => {
                            (format!("{srv}.{t}"), raw_params.get("Arguments").cloned().unwrap_or(Value::Null))
                        }
                        (None, Some(t)) => (t.to_string(), raw_params.get("Arguments").cloned().unwrap_or(Value::Null)),
                        _ => (raw_name.to_string(), raw_params),
                    }
                } else {
                    (raw_name.to_string(), raw_params)
                };
                if self.started_tools.insert(step) {
                    if name == "define_subagent" {
                        if let (Some(role_name), Some(desc)) = (s_(&input, "Name"), s_(&input, "Description")) {
                            self.defined_roles.insert(role_name, desc);
                        }
                    } else if name == "browser_subagent" {
                        let id = self.id(step);
                        self.subagents.push(ActiveSubagent {
                            id: id.clone(),
                            role: Some("browser_subagent".into()),
                            conversation_id: None,
                        });
                        self.message_counts.insert(id.clone(), 1);
                        let mut event = subagent(id, SubagentStatus::Running);
                        if let AdapterEvent::Subagent { description, subagent_type, message_count, .. } = &mut event {
                            *description = Some("browser_subagent".into());
                            *subagent_type = Some("browser_subagent".into());
                            *message_count = Some(1);
                        }
                        out.push(event);
                    } else if name == "send_message" {
                        let target = s_(&input, "Recipient").or_else(|| s_(&input, "recipient"));
                        if let Some(node_id) = target.as_deref().and_then(|c| self.conv_to_node.get(c)).cloned() {
                            let count = self.message_counts.entry(node_id.clone()).or_insert(1);
                            *count = count.saturating_add(1);
                            let mut event = subagent(node_id, SubagentStatus::Running);
                            if let AdapterEvent::Subagent { prompt, message_count, .. } = &mut event {
                                *prompt = s_(&input, "Message").or_else(|| s_(&input, "message"));
                                *message_count = Some(*count);
                            }
                            out.push(event);
                        }
                    }
                    out.push(AdapterEvent::ToolCallStart {
                        id: self.id(step),
                        name: name.clone(),
                        input,
                        parent_id: None,
                    });
                }
                if done && self.finished_tools.insert(step) {
                    self.add_usage(s.get("usage"), &mut out);
                    let is_error = state != "DONE";
                    let output = s.pointer("/tool_info/output").and_then(Value::as_str).unwrap_or_default();
                    if name == "manage_subagents" && !is_error {
                        let action = s.pointer("/tool_info/parameters/Action").and_then(Value::as_str);
                        let kill_all = action == Some("kill_all");
                        let roles = killed_roles(output);
                        let conv_ids: Vec<&str> = s
                            .pointer("/tool_info/parameters/ConversationIds")
                            .and_then(Value::as_array)
                            .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        out.extend(self.end_subagents(SubagentStatus::Completed, |sub| {
                            kill_all
                                || sub.role.as_deref().is_some_and(|r| roles.contains(&r))
                                || sub.conversation_id.as_deref().is_some_and(|c| conv_ids.contains(&c))
                        }));
                    }
                    if name == "update_steps" && !is_error {
                        let drafts: Vec<PlanTaskDraft> = s
                            .pointer("/tool_info/parameters/steps")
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
                                let status = step_val
                                    .get("status")
                                    .and_then(Value::as_str)
                                    .and_then(parse_status)
                                    .unwrap_or(PlanTaskStatus::Pending);
                                Some(PlanTaskDraft { id: None, title, active_label: None, status })
                            })
                            .collect();
                        if !drafts.is_empty() {
                            out.push(AdapterEvent::TaskPlan(TaskPlanOp::ReplaceList(drafts)));
                        }
                    }
                    let err_text = s
                        .get("error")
                        .and_then(Value::as_str)
                        .or_else(|| s.pointer("/tool_info/error/message").and_then(Value::as_str))
                        .or_else(|| s.pointer("/tool_info/error").and_then(Value::as_str))
                        .filter(|e| !e.trim().is_empty())
                        .map(str::to_string);
                    let final_output = err_text.unwrap_or_else(|| {
                        if is_error { crate::tr!("État : {state}", "State: {state}") } else { output.to_string() }
                    });
                    if name == "browser_subagent" {
                        let id = self.id(step);
                        self.subagents.retain(|sub| sub.id != id);
                        let mut event =
                            subagent(id, if is_error { SubagentStatus::Failed } else { SubagentStatus::Completed });
                        if let AdapterEvent::Subagent { output: sub_out, .. } = &mut event {
                            *sub_out = (!final_output.trim().is_empty()).then(|| final_output.clone());
                        }
                        out.push(event);
                    }
                    out.push(AdapterEvent::ToolCallResult { id: self.id(step), output: final_output, is_error });
                    out.push(AdapterEvent::Status { status: ThreadStatus::Thinking, detail: None });
                }
            }
            Some("subagent") => {
                let launcher = self.id(step);
                let tool_name = s_(s, "tool_name").unwrap_or_else(|| "invoke_subagent".into());
                let subs = s.pointer("/subagent_info/subagents").and_then(Value::as_array).cloned().unwrap_or_default();
                if self.started_tools.insert(step) {
                    out.push(AdapterEvent::ToolCallStart {
                        id: launcher.clone(),
                        name: tool_name.clone(),
                        input: s.get("subagent_info").cloned().unwrap_or(Value::Null),
                        parent_id: None,
                    });
                    if subs.is_empty() {
                        // Generic sub-agent step without a `subagents[]` payload (e.g. `browser_subagent`).
                        self.subagents.push(ActiveSubagent {
                            id: launcher.clone(),
                            role: Some(tool_name.clone()),
                            conversation_id: None,
                        });
                        self.message_counts.insert(launcher.clone(), 1);
                        let mut event = subagent(launcher.clone(), SubagentStatus::Running);
                        if let AdapterEvent::Subagent { description, subagent_type, message_count, .. } = &mut event {
                            *description = Some(tool_name.clone());
                            *subagent_type = Some(tool_name.clone());
                            *message_count = Some(1);
                        }
                        out.push(event);
                    } else {
                        for (i, sub) in subs.iter().enumerate() {
                            let id = format!("{launcher}:{i}");
                            let role = s_(sub, "role");
                            let type_name = s_(sub, "type_name");
                            let conv_id = s_(sub, "conversation_id");
                            if let Some(cid) = &conv_id {
                                self.conv_to_node.insert(cid.clone(), id.clone());
                            }
                            let label = role
                                .clone()
                                .or_else(|| type_name.as_deref().and_then(|t| self.defined_roles.get(t)).cloned())
                                .or_else(|| type_name.clone());
                            self.subagents.push(ActiveSubagent {
                                id: id.clone(),
                                role: role.or_else(|| label.clone()),
                                conversation_id: conv_id,
                            });
                            self.message_counts.insert(id.clone(), 1);
                            let mut event = subagent(id, SubagentStatus::Running);
                            if let AdapterEvent::Subagent {
                                description,
                                subagent_type,
                                model,
                                parent_id,
                                prompt,
                                message_count,
                                ..
                            } = &mut event
                            {
                                *description = label;
                                *subagent_type = type_name;
                                *model = s_(sub, "model");
                                *parent_id = Some(launcher.clone());
                                *prompt = s_(sub, "initial_prompt");
                                *message_count = Some(1);
                            }
                            out.push(event);
                            if s_(sub, "model").is_none()
                                && let Some(uri) = s_(sub, "log_uri")
                            {
                                out.push(AdapterEvent::SubagentLogUri {
                                    tool_call_id: format!("{launcher}:{i}"),
                                    log_uri: uri,
                                });
                            }
                        }
                    }
                }
                if done && self.finished_tools.insert(step) {
                    self.add_usage(s.get("usage"), &mut out);
                    let is_error = state != "DONE";
                    for (i, sub) in subs.iter().enumerate() {
                        let node_id = format!("{launcher}:{i}");
                        if let Some(cid) = s_(sub, "conversation_id") {
                            self.conv_to_node.insert(cid.clone(), node_id.clone());
                            if let Some(active) = self.subagents.iter_mut().find(|a| a.id == node_id) {
                                active.conversation_id = Some(cid);
                            }
                        }
                        if !is_error {
                            if let Some(sub_model) = s_(sub, "model") {
                                let mut ev = subagent(node_id.clone(), SubagentStatus::Running);
                                if let AdapterEvent::Subagent { model, parent_id, .. } = &mut ev {
                                    *model = Some(sub_model);
                                    *parent_id = Some(launcher.clone());
                                }
                                out.push(ev);
                            } else if let Some(uri) = s_(sub, "log_uri") {
                                out.push(AdapterEvent::SubagentLogUri { tool_call_id: node_id, log_uri: uri });
                            }
                        }
                    }
                    if is_error {
                        let prefix = format!("{launcher}:");
                        let ids: Vec<String> = self
                            .subagents
                            .iter()
                            .filter(|a| a.id == launcher || a.id.starts_with(&prefix))
                            .map(|a| a.id.clone())
                            .collect();
                        self.subagents.retain(|a| !ids.contains(&a.id));
                        out.extend(ids.into_iter().map(|id| subagent(id, SubagentStatus::Failed)));
                    } else if subs.is_empty() && self.subagents.iter().any(|a| a.id == launcher) {
                        self.subagents.retain(|a| a.id != launcher);
                        out.push(subagent(launcher.clone(), SubagentStatus::Completed));
                    }
                    let roles: Vec<&str> =
                        subs.iter().filter_map(|sub| sub.get("role").and_then(Value::as_str)).collect();
                    out.push(AdapterEvent::ToolCallResult {
                        id: launcher,
                        output: s.get("error").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| {
                            if is_error { crate::tr!("État : {state}", "State: {state}") } else { roles.join(", ") }
                        }),
                        is_error,
                    });
                    out.push(AdapterEvent::Status { status: ThreadStatus::Thinking, detail: None });
                }
            }
            _ => {}
        }
        out
    }

    /// Ends the running sub-agents matching the predicate.
    fn end_subagents(
        &mut self,
        status: SubagentStatus,
        matches: impl Fn(&ActiveSubagent) -> bool,
    ) -> Vec<AdapterEvent> {
        let mut out = Vec::new();
        self.subagents.retain(|sub| {
            let ends = matches(sub);
            if ends {
                out.push(subagent(sub.id.clone(), status));
            }
            !ends
        });
        out
    }

    fn on_result(&mut self, r: &Value) -> Vec<AdapterEvent> {
        // Sub-agents still listed: the turn is over, so are they.
        let mut out = self.end_subagents(SubagentStatus::Completed, |_| true);
        let usage = std::mem::take(&mut self.turn_usage);
        let saw_step = std::mem::take(&mut self.turn_saw_step_context);
        if !saw_step {
            if let Some(used_tokens) = context_from_usage(r.get("usage")) {
                out.push(AdapterEvent::ContextUsage { used_tokens, window_tokens: None });
            }
        }
        self.texts.clear();
        let ok = r.get("status").and_then(Value::as_str) == Some("SUCCESS");
        let empty_response = r.get("response").and_then(Value::as_str).unwrap_or_default().trim().is_empty();
        let mut denied: Vec<&str> = Vec::new();
        if let Some(list) = r.get("denied_actions").and_then(Value::as_array) {
            for item in list {
                if let Some(name) = item
                    .get("action")
                    .and_then(Value::as_str)
                    .or_else(|| item.get("display_name").and_then(Value::as_str))
                    .filter(|s| !s.is_empty())
                    && !denied.contains(&name)
                {
                    denied.push(name);
                }
            }
        }
        let error = if !ok {
            Some(
                r.get("error")
                    .and_then(Value::as_str)
                    .filter(|e| !e.is_empty())
                    .unwrap_or("Erreur Antigravity")
                    .to_string(),
            )
        } else if empty_response && !denied.is_empty() {
            let actions = denied.join(", ");
            Some(crate::tr!(
                "Antigravity a refusé une action ({actions}) : les validations interactives ne sont pas supportées pour Antigravity dans Neuron. Passe en mode « Auto » ou « Tout autoriser », ou ajoute la règle dans ~/.gemini/antigravity-cli/settings.json.",
                "Antigravity denied an action ({actions}): interactive permission prompts aren't supported for Antigravity in Neuron. Switch to “Auto” or “Allow all”, or add an allow rule in ~/.gemini/antigravity-cli/settings.json."
            ))
        } else {
            None
        };
        let duration_ms = r.get("duration_seconds").and_then(Value::as_f64).map(|s| (s * 1000.0) as i64);
        out.push(AdapterEvent::TurnComplete { usage, duration_ms, error });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO_TURNS: &str = include_str!("fixtures/two_turns.jsonl");

    #[test]
    fn parses_tool_text_and_per_turn_usage() {
        let mut p = AntigravityParser::new("n");
        let events: Vec<AdapterEvent> = TWO_TURNS.lines().flat_map(|l| p.feed(l)).collect();

        assert!(matches!(&events[0], AdapterEvent::SessionInit { model: Some(m), .. } if m == "gemini-4-neon-low"));
        assert!(events.iter().any(|e| matches!(e, AdapterEvent::ToolCallStart { name, input, .. }
            if name == "write_file" && input["Path"].as_str().is_some_and(|p| p.ends_with("hi.txt")))));
        assert!(events.iter().any(|e| matches!(e, AdapterEvent::ToolCallResult { is_error: false, .. })));

        let texts: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::BlockCompleted { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["DONE", "SECOND"]);

        let turns: Vec<&TokenUsage> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::TurnComplete { usage, error: None, .. } => Some(usage),
                _ => None,
            })
            .collect();
        assert_eq!(turns.len(), 2);
        // Turn 2 counts only its own step (2137 input), not the cumulative session total.
        assert_eq!(turns[1].input, 2137);
        assert_eq!(turns[0].input, 10251 + 2452);

        // Context size tracks each step's last request (input + cache_read + output) with unknown window.
        let ctx: Vec<(i64, Option<i64>)> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::ContextUsage { used_tokens, window_tokens } => Some((*used_tokens, *window_tokens)),
                _ => None,
            })
            .collect();
        assert_eq!(ctx, [(10_251 + 312, None), (2_452 + 8_194 + 13, None), (2_137 + 8_597 + 12, None)]);
    }

    const SUBAGENTS: &str = include_str!("fixtures/subagents.jsonl");

    #[test]
    fn subagents_run_until_killed() {
        let mut parser = AntigravityParser::new("n");
        let events: Vec<AdapterEvent> = SUBAGENTS.lines().flat_map(|l| parser.feed(l)).collect();
        let launchers: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::ToolCallStart { id, name, .. } if name == "invoke_subagent" => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(launchers, ["agy:n:2", "agy:n:3"]);
        let subs: Vec<(&str, SubagentStatus, Option<&str>)> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::Subagent { tool_call_id, status, description, agent, .. } => {
                    assert_eq!(agent.as_deref(), Some("antigravity"));
                    Some((tool_call_id.as_str(), *status, description.as_deref()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            subs,
            [
                ("agy:n:2:0", SubagentStatus::Running, Some("Test Subagent 1")),
                ("agy:n:3:0", SubagentStatus::Running, Some("Test Subagent 2")),
                // `manage_subagents` kill_all.
                ("agy:n:2:0", SubagentStatus::Completed, None),
                ("agy:n:3:0", SubagentStatus::Completed, None),
            ]
        );
        assert!(events.iter().any(|e| matches!(e, AdapterEvent::Subagent {
            tool_call_id, subagent_type: Some(t), parent_id: Some(p), prompt: Some(pr), message_count: Some(1), ..
        } if tool_call_id == "agy:n:2:0" && t == "research" && p == "agy:n:2" && pr.contains("OK"))));
        assert!(events.iter().any(|e| matches!(e, AdapterEvent::ToolCallResult { id, output, .. }
            if id == "agy:n:8" && output.contains("Successfully killed 2 subagent(s)"))));
        assert!(parser.subagents.is_empty());
    }

    const DEFINE_AND_INVOKE: &str = include_str!("fixtures/define_and_invoke.jsonl");

    #[test]
    fn define_invoke_send_message_and_browser_subagent() {
        let mut parser = AntigravityParser::new("n");
        let events: Vec<AdapterEvent> = DEFINE_AND_INVOKE.lines().flat_map(|l| parser.feed(l)).collect();
        assert_eq!(
            parser.defined_roles.get("checker").map(String::as_str),
            Some("Verifies files and their contents in the workspace.")
        );
        assert_eq!(
            parser.conv_to_node.get("209140fb-48a7-4031-b541-4eb3e2065658").map(String::as_str),
            Some("agy:n:15:0")
        );
        assert!(events.iter().any(|e| matches!(e, AdapterEvent::Subagent {
            tool_call_id,
            description: Some(d),
            subagent_type: Some(t),
            status: SubagentStatus::Running,
            prompt: Some(pr),
            message_count: Some(1),
            ..
        } if tool_call_id == "agy:n:15:0" && d == "File Checker" && t == "checker" && pr.contains("a.txt"))));
        // Ends with turn result.
        assert!(events.iter().any(|e| matches!(e, AdapterEvent::Subagent {
            tool_call_id,
            status: SubagentStatus::Completed,
            ..
        } if tool_call_id == "agy:n:15:0")));

        // Follow-up send_message increments message_count on the same node id.
        let msg_ev = parser.feed(
            r#"{"event":"step_update","step_update":{"step_index":20,"state":"ACTIVE","step_type":"tool","tool_name":"send_message","tool_info":{"name":"send_message","parameters":{"Recipient":"209140fb-48a7-4031-b541-4eb3e2065658","Message":"Re-check b.txt"}}}}"#,
        );
        assert!(msg_ev.iter().any(|e| matches!(e, AdapterEvent::Subagent {
            tool_call_id,
            status: SubagentStatus::Running,
            prompt: Some(pr),
            message_count: Some(2),
            ..
        } if tool_call_id == "agy:n:15:0" && pr == "Re-check b.txt")));

        // Generic browser_subagent handled by name without assuming parameter fields.
        let b1 = parser.feed(
            r#"{"event":"step_update","step_update":{"step_index":21,"state":"ACTIVE","step_type":"tool","tool_name":"browser_subagent","tool_info":{"name":"browser_subagent","parameters":{}}}}"#,
        );
        assert!(b1.iter().any(|e| matches!(e, AdapterEvent::Subagent {
            tool_call_id,
            description: Some(d),
            status: SubagentStatus::Running,
            message_count: Some(1),
            ..
        } if tool_call_id == "agy:n:21" && d == "browser_subagent")));
        let b2 = parser.feed(
            r#"{"event":"step_update","step_update":{"step_index":21,"state":"DONE","step_type":"tool","tool_name":"browser_subagent","tool_info":{"name":"browser_subagent","parameters":{},"output":"Page verified"}}}"#,
        );
        assert!(b2.iter().any(|e| matches!(e, AdapterEvent::Subagent {
            tool_call_id,
            status: SubagentStatus::Completed,
            output: Some(o),
            ..
        } if tool_call_id == "agy:n:21" && o == "Page verified")));
    }

    #[test]
    fn subagents_end_with_the_turn_or_their_roles() {
        assert_eq!(
            killed_roles("Done\nKilled roles: Test Subagent 2, Test Subagent 1"),
            ["Test Subagent 2", "Test Subagent 1"]
        );
        let mut parser = AntigravityParser::new("n");
        let invoke = r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"subagent","tool_name":"invoke_subagent","subagent_info":{"subagents":[{"role":"A"},{"role":"B"}]}}}"#;
        let kill = r#"{"event":"step_update","step_update":{"step_index":3,"state":"DONE","step_type":"tool","tool_name":"manage_subagents","tool_info":{"name":"manage_subagents","parameters":{"Action":"kill"},"output":"Killed roles: B"}}}"#;
        let ended = |events: Vec<AdapterEvent>| -> Vec<String> {
            events
                .into_iter()
                .filter_map(|e| match e {
                    AdapterEvent::Subagent { tool_call_id, status: SubagentStatus::Completed, .. } => {
                        Some(tool_call_id)
                    }
                    _ => None,
                })
                .collect()
        };
        assert_eq!(parser.feed(invoke).len(), 3);
        assert_eq!(ended(parser.feed(kill)), ["agy:n:2:1"]);
        assert_eq!(ended(parser.feed(r#"{"event":"result","result":{"status":"SUCCESS"}}"#)), ["agy:n:2:0"]);
    }

    #[test]
    fn failed_result_is_an_error() {
        let mut p = AntigravityParser::new("n");
        let ev = p.feed(r#"{"event":"result","result":{"status":"ERROR","error":"boom","usage":{}}}"#);
        assert!(matches!(ev.as_slice(), [AdapterEvent::TurnComplete { error: Some(e), .. }] if e == "boom"));
    }

    #[test]
    fn empty_result_with_denied_actions_explains_headless_denial() {
        let mut p = AntigravityParser::new("n");
        let ev = p.feed(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"read_file","display_name":"ReadFile"},{"action":"read_file","display_name":"ReadFile"},{"action":"command","display_name":"RunCommand"}]}}"#,
        );
        assert!(matches!(
            ev.as_slice(),
            [AdapterEvent::TurnComplete { error: Some(e), .. }] if e.contains("read_file, command")
        ));

        // When the agent still produced an answer despite a denied action, don't fail the turn.
        let ok_ev = p.feed(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"Done anyway","denied_actions":[{"action":"command"}]}}"#,
        );
        assert!(matches!(ok_ev.as_slice(), [AdapterEvent::TurnComplete { error: None, .. }]));
    }

    #[test]
    fn unwraps_call_mcp_tool_and_extracts_tool_error() {
        let mut p = AntigravityParser::new("n");
        let start = r#"{"event":"step_update","step_update":{"step_index":4,"state":"ACTIVE","step_type":"tool","tool_name":"call_mcp_tool","tool_info":{"name":"call_mcp_tool","parameters":{"Arguments":{"path":"test.txt"},"ServerName":"neuron_remote","ToolName":"remote_read"}}}}"#;
        let done = r#"{"event":"step_update","step_update":{"step_index":4,"state":"ERROR","step_type":"tool","tool_name":"call_mcp_tool","tool_info":{"name":"call_mcp_tool","parameters":{"Arguments":{"path":"test.txt"},"ServerName":"neuron_remote","ToolName":"remote_read"},"error":{"type":"TOOL_ERROR","message":"permission denied"}}}}"#;
        let ev1 = p.feed(start);
        assert!(matches!(
            ev1.as_slice(),
            [AdapterEvent::ToolCallStart { name, input, .. }]
                if name == "neuron_remote.remote_read" && input["path"] == "test.txt"
        ));
        let ev2 = p.feed(done);
        assert!(ev2.iter().any(|e| matches!(
            e,
            AdapterEvent::ToolCallResult { output, is_error: true, .. } if output == "permission denied"
        )));
    }

    const TASK_PLAN: &str = include_str!("fixtures/task_plan.jsonl");

    #[test]
    fn task_plan_from_update_steps_fixture() {
        use crate::agents::task_plan::TaskPlanTracker;

        let mut p = AntigravityParser::new("n");
        let events: Vec<AdapterEvent> = TASK_PLAN.lines().flat_map(|l| p.feed(l)).collect();
        let ops: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AdapterEvent::TaskPlan(op) => Some(op.clone()),
                _ => None,
            })
            .collect();
        // Emitted once per DONE `update_steps`, not duplicated on ACTIVE.
        assert_eq!(ops.len(), 4);

        let mut tracker = TaskPlanTracker::default();
        let mut t = 1_000_i64;
        for op in ops {
            t += 2_000;
            tracker.apply(op, t);
        }
        let tasks = tracker.tasks();
        assert_eq!(tasks.len(), 3);
        assert_eq!(tasks[0].id, "0:Write a.txt with A");
        assert_eq!(tasks[0].status, PlanTaskStatus::Completed);
        assert_eq!((tasks[0].started_at, tasks[0].ended_at), (Some(3_000), Some(5_000)));
        assert_eq!(tasks[1].id, "1:Write b.txt with B");
        assert_eq!(tasks[1].status, PlanTaskStatus::Completed);
        assert_eq!((tasks[1].started_at, tasks[1].ended_at), (Some(5_000), Some(7_000)));
        assert_eq!(tasks[2].id, "2:List files");
        assert_eq!(tasks[2].status, PlanTaskStatus::Completed);
        assert_eq!((tasks[2].started_at, tasks[2].ended_at), (Some(7_000), Some(9_000)));

        // A failed update_steps does not emit a plan update.
        let mut p2 = AntigravityParser::new("e");
        let failed = p2.feed(r#"{"event":"step_update","step_update":{"step_index":2,"state":"ERROR","step_type":"tool","tool_name":"update_steps","tool_info":{"name":"update_steps","parameters":{"steps":[{"status":"done","title":"Bad"}]}}}}"#);
        assert!(!failed.iter().any(|e| matches!(e, AdapterEvent::TaskPlan(_))));
    }
}
