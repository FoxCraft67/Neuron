//! Antigravity (`agy`) adapter powered by ACP (`agy acp --stdio`).
//!
//! Runs one long-lived `agy acp --stdio` process per chat with:
//! - Minimum CLI version check (`1.5.30+`) on `initialize`.
//! - Native system prompt injection (`_meta.antigravity.systemPrompt.append`).
//! - Per-session MCP servers (`neuron` memory/chats, and `neuron_remote` in cross-device mode).
//! - Interactive permission prompts (`session/request_permission`), live mode/model/effort switching
//!   (`session/set_mode`, `session/set_config_option`), clean turn cancellation (`session/cancel`),
//!   native inline images, thinking stream, and context window capacity.

pub mod acp;
pub mod parser;
pub mod quota;

use std::path::Path;

use serde_json::{Value, json};

use crate::agents::events::AgentKind;
use crate::agents::{AgentAdapter, SessionHandle, SessionSpec, SideExchange, UserTurn};
use crate::error::AppResult;

/// Reasoning levels accepted by Antigravity (`thought_level` / model suffixes).
pub const EFFORT_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// Minimum `agy` CLI version required for ACP integration (1.5.30 fixes `settings.json` permissions
/// handling in ACP; earlier 1.5.26–1.5.28 releases added `eagerMcpServers`, `messageId`, and env-var
/// persistence fixes).
pub const MIN_ACP_VERSION: &str = "1.5.30";

/// Isolated `--cli_dir_name` used for cross-device sessions so host `settings.json` rules
/// (such as `toolPermission: "always-proceed"` or `command(*)`) are never inherited on the AI host.
pub const REMOTE_CLI_DIR_NAME: &str = "neuron-remote";

const REMOTE_RULES_MD: &str = "# Remote Workspace Mode\n\n\
This chat operates on a **remote device** through the `neuron_remote` MCP server.\n\
Your local working directory is an isolated empty scratch folder on the AI host.\n\n\
- ALWAYS use the `neuron_remote` MCP tools (`remote_read`, `remote_write`, `remote_edit`, `remote_search`, `remote_git`, `remote_run`) \
to inspect files, search code, inspect git, edit files, and run commands on the target device.\n\
- NEVER use local shell or file tools (`run_command`, `read_file`, `write_file`, `edit_file`, `replace_file_content`, \
`multi_replace_file_content`, `list_dir`, `find_by_name`, `grep_search`) for project work.\n";

pub struct AntigravityAdapter {
    pub binary: String,
}

impl Default for AntigravityAdapter {
    fn default() -> Self {
        Self { binary: quota::binary() }
    }
}

/// CLI arguments for launching `agy acp --stdio`.
pub fn acp_args(spec: &SessionSpec) -> Vec<String> {
    let mut args = vec!["acp".to_string(), "--stdio".to_string()];
    if spec.remote_mcp.is_some() {
        args.extend(["--cli_dir_name".into(), REMOTE_CLI_DIR_NAME.into()]);
    }
    args
}

/// Verifies that the connected `agy acp` server meets [`MIN_ACP_VERSION`].
pub fn check_acp_version(version: Option<&str>) -> Result<(), String> {
    let min = crate::release::parse_version(MIN_ACP_VERSION);
    match version.and_then(crate::release::parse_version) {
        Some(v) if min.is_none_or(|min| v >= min) => Ok(()),
        Some(_) => {
            let found = version.unwrap_or("?");
            Err(crate::tr!(
                "Ta version d'Antigravity CLI ({found}) est trop ancienne pour Neuron (version {MIN_ACP_VERSION}+ requise). Mets-le à jour avec `agy update`.",
                "Your Antigravity CLI version ({found}) is too old for Neuron (version {MIN_ACP_VERSION}+ required). Update it with `agy update`."
            ))
        }
        None => Err(crate::tr!(
            "Impossible de vérifier la version d'Antigravity CLI (version {MIN_ACP_VERSION}+ requise). Mets-le à jour avec `agy update`.",
            "Could not verify Antigravity CLI version (version {MIN_ACP_VERSION}+ required). Update it with `agy update`."
        )),
    }
}

/// Splits Neuron's `(model, effort)` into ACP `(configId="model", configId="thought_level")` values.
///
/// - Concrete family variant (`gemini-4-neon-high`) → `(Some("gemini-4-neon"), Some("high"))`.
/// - Fixed model without a level suffix (`gemini-pro-orchestrator-neon`) → `(Some(model), None)`.
/// - CLI default (`model = None`) → `(None, effort)` when `effort` is valid.
pub fn split_model_effort(model: Option<&str>, effort: Option<&str>) -> (Option<String>, Option<String>) {
    let valid_effort = effort.map(str::trim).filter(|e| EFFORT_LEVELS.contains(e)).map(str::to_string);
    let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) else {
        return (None, valid_effort);
    };
    if let Some((base, level)) = m.rsplit_once('-')
        && !base.is_empty()
        && EFFORT_LEVELS.contains(&level)
    {
        return (Some(base.to_string()), Some(level.to_string()));
    }
    (Some(m.to_string()), None)
}

/// Maps Neuron's permission mode to `(acp_mode_id, auto_approve_all)`.
///
/// `bypassPermissions` runs on top of ACP's `default` mode with client-side auto-approval so switching
/// to/from « Tout autoriser » works live without restarting the process. Cross-device sessions never
/// use host bypass (their permissions are enforced per tool in [`auto_permission_decision`]).
pub fn acp_mode(neuron_mode: &str, is_remote: bool) -> (&'static str, bool) {
    if is_remote {
        return match neuron_mode {
            "plan" => ("plan", false),
            _ => ("default", false),
        };
    }
    match neuron_mode {
        "acceptEdits" => ("accept-edits", false),
        "auto" => ("auto", false),
        "plan" => ("plan", false),
        "bypassPermissions" => ("default", true),
        _ => ("default", false),
    }
}

/// Builds the ACP `mcpServers` list and `_meta.antigravity.eagerMcpServers` names for `session/new|resume`.
pub fn build_mcp_servers(spec: &SessionSpec) -> (Vec<Value>, Vec<String>) {
    let mut servers = Vec::new();
    let mut eager = Vec::new();

    if let Some(mcp) = &spec.mcp {
        use crate::memory::mcp::SERVER_NAME;
        let mut env = vec![json!({ "name": crate::agents::process::THREAD_ID_ENV, "value": spec.thread_id })];
        if let Some(tok) = spec.mcp_token.as_deref() {
            env.push(json!({ "name": crate::control::MCP_TOKEN_ENV, "value": tok }));
        }
        if let Some(dir) = spec.project_dir.as_deref() {
            env.push(json!({ "name": crate::agents::process::PROJECT_DIR_ENV, "value": dir.display().to_string() }));
        }
        servers.push(json!({
            "name": SERVER_NAME,
            "command": mcp.command.display().to_string(),
            "args": mcp.args,
            "env": env,
        }));
        eager.push(SERVER_NAME.to_string());
    }

    if let Some(remote) = &spec.remote_mcp {
        use crate::remote::mcp::SERVER_NAME;
        let mut env = vec![json!({ "name": crate::agents::process::THREAD_ID_ENV, "value": spec.thread_id })];
        if let Some(tok) = spec.mcp_token.as_deref() {
            env.push(json!({ "name": crate::control::MCP_TOKEN_ENV, "value": tok }));
        }
        servers.push(json!({
            "name": SERVER_NAME,
            "command": remote.command.display().to_string(),
            "args": remote.args,
            "env": env,
        }));
        eager.push(SERVER_NAME.to_string());
    }

    (servers, eager)
}

/// Combines Neuron's system prompt with cross-device workspace instructions when active.
pub fn build_system_prompt(spec: &SessionSpec) -> Option<String> {
    let base = spec.append_system_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty());
    match (base, spec.remote_mcp.is_some()) {
        (Some(b), true) => Some(format!("{b}\n\n{REMOTE_RULES_MD}")),
        (None, true) => Some(REMOTE_RULES_MD.to_string()),
        (Some(b), false) => Some(b.to_string()),
        (None, false) => None,
    }
}

/// Encodes a [`UserTurn`] into ACP `session/prompt` content blocks (text first, inline base64 images after).
pub fn build_prompt_blocks(turn: &UserTurn) -> Vec<Value> {
    let inline: Vec<(&crate::attachments::Attachment, String)> =
        turn.attachments.iter().filter_map(|a| crate::attachments::inline_base64(a).map(|data| (a, data))).collect();
    let text = turn.text_with_note(|a| inline.iter().any(|(i, _)| i.id == a.id));
    let mut blocks = vec![json!({ "type": "text", "text": text })];
    for (att, data) in inline {
        blocks.push(json!({
            "type": "image",
            "mimeType": att.mime,
            "data": data,
        }));
    }
    blocks
}

/// Checks whether the `initialize` result advertises ACP `session/fork`.
pub fn supports_fork(init_result: &Value) -> bool {
    init_result
        .pointer("/agentCapabilities/sessionCapabilities/fork")
        .or_else(|| init_result.pointer("/agentCapabilities/session_capabilities/fork"))
        .is_some_and(|v| !v.is_null())
}

/// Builds `session/fork` params for a `/btw` side question (no MCP servers, optional per-turn `messageId` anchor).
pub fn fork_params(session_id: &str, cwd: &Path, message_id: Option<&str>) -> Value {
    let mut params = serde_json::Map::new();
    params.insert("sessionId".into(), json!(session_id));
    params.insert("cwd".into(), json!(cwd.display().to_string()));
    params.insert("mcpServers".into(), json!([]));
    if let Some(mid) = message_id.map(str::trim).filter(|s| !s.is_empty()) {
        params.insert("_meta".into(), json!({ "jetbrains": { "air": { "fork": { "messageId": mid } } } }));
    }
    Value::Object(params)
}

/// Formats a `/btw` side question (and earlier `/btw` exchanges of the chat) for a forked ACP session.
pub fn build_side_question_prompt(question: &str, history: &[SideExchange]) -> String {
    let mut out = String::from(
        "This is a `/btw` side question, separate from the main conversation.\n\
         Answer concisely using the conversation context. Do not call any tools, do not edit files, \
         and do not answer or continue any unfinished request from the main turn. \
         Reply in the same language as the question.\n",
    );
    if !history.is_empty() {
        out.push_str("\nPrevious `/btw` exchanges in this chat:\n");
        for ex in history {
            out.push_str(&format!("- Question: {}\n  Answer: {}\n", ex.question.trim(), ex.response.trim()));
        }
    }
    out.push_str("\nSide question:\n");
    out.push_str(question.trim());
    out
}

fn is_path_inside_attachments(input: &Value, attachments_root: &Path) -> bool {
    let Some(raw) = input.get("Path").or_else(|| input.get("path")).and_then(Value::as_str) else {
        return false;
    };
    let Ok(canon) = Path::new(raw.trim()).canonicalize() else {
        return false;
    };
    canon.starts_with(attachments_root)
}

/// Decides whether Neuron should auto-answer an ACP `session/request_permission` request.
///
/// Returns `Some(true)` to auto-approve, `Some(false)` to auto-deny, or `None` to show an
/// interactive approval card in Neuron.
pub fn auto_permission_decision(
    is_remote: bool,
    permission_mode: &str,
    attachments_root: Option<&Path>,
    tool_name: &str,
    input: &Value,
) -> Option<bool> {
    // Neuron's own memory/chats MCP server (`neuron.*`).
    if let Some(tool) = tool_name.strip_prefix("neuron.") {
        use crate::memory::mcp::{CHATS_SEND_TOOL, TOOL_NAMES};
        if tool == CHATS_SEND_TOOL {
            return (permission_mode == "bypassPermissions").then_some(true);
        }
        if TOOL_NAMES.contains(&tool) {
            return Some(true);
        }
    }

    if is_remote {
        if let Some(tool) = tool_name.strip_prefix("neuron_remote.") {
            use crate::remote::mcp::{ALL_TOOLS, EDIT_TOOLS, READ_ONLY_TOOLS};
            return match permission_mode {
                "plan" => Some(READ_ONLY_TOOLS.contains(&tool)),
                "manual" => READ_ONLY_TOOLS.contains(&tool).then_some(true),
                "acceptEdits" | "auto" => {
                    (READ_ONLY_TOOLS.contains(&tool) || EDIT_TOOLS.contains(&tool)).then_some(true)
                }
                "bypassPermissions" => Some(ALL_TOOLS.contains(&tool)),
                _ => READ_ONLY_TOOLS.contains(&tool).then_some(true),
            };
        }
        // Only harmless non-local reasoning helpers may pass on the AI host; every local filesystem/shell
        // tool is strictly denied so the agent cannot touch the AI host in cross-device mode.
        if tool_name == "update_steps" {
            return Some(true);
        }
        if tool_name == "ask_question" {
            return None;
        }
        return Some(false);
    }

    if permission_mode == "bypassPermissions" {
        if matches!(tool_name, "ExitPlanMode" | "AskUserQuestion" | "ask_question") {
            return None;
        }
        return Some(true);
    }

    if tool_name == "read_file"
        && let Some(root) = attachments_root
        && is_path_inside_attachments(input, root)
    {
        return Some(true);
    }

    None
}

impl AgentAdapter for AntigravityAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Antigravity
    }

    fn supports_system_prompt(&self) -> bool {
        true
    }

    fn start(&self, spec: &SessionSpec) -> AppResult<SessionHandle> {
        acp::start_session(&self.binary, spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_spec() -> SessionSpec {
        SessionSpec {
            thread_id: "t-1".into(),
            cwd: PathBuf::from("."),
            model: Some("gemini-4-neon-high".into()),
            effort: Some("max".into()),
            permission_mode: "acceptEdits".into(),
            resume: Some("conv-1".into()),
            append_system_prompt: Some("Neuron context".into()),
            mcp: None,
            remote_mcp: None,
            mcp_token: None,
            project_dir: None,
            attachments_dir: None,
            generic: None,
            claude_default_tools: Vec::new(),
        }
    }

    #[test]
    fn checks_minimum_acp_version() {
        assert!(check_acp_version(Some("1.5.30")).is_ok());
        assert!(check_acp_version(Some("1.5.31")).is_ok());
        assert!(check_acp_version(Some("1.6.0")).is_ok());
        assert!(check_acp_version(Some("2.0.0")).is_ok());
        assert!(check_acp_version(Some("1.5.29")).is_err());
        assert!(check_acp_version(Some("1.4.99")).is_err());
        assert!(check_acp_version(None).is_err());
    }

    #[test]
    fn splits_model_and_effort_cleanly() {
        assert_eq!(
            split_model_effort(Some("gemini-4-neon-high"), Some("low")),
            (Some("gemini-4-neon".into()), Some("high".into()))
        );
        assert_eq!(
            split_model_effort(Some("gemini-4-carbon-xhigh"), None),
            (Some("gemini-4-carbon".into()), Some("xhigh".into()))
        );
        assert_eq!(
            split_model_effort(Some("gemini-pro-orchestrator-neon"), Some("high")),
            (Some("gemini-pro-orchestrator-neon".into()), None)
        );
        assert_eq!(split_model_effort(None, Some("medium")), (None, Some("medium".into())));
        assert_eq!(split_model_effort(None, Some("invalid")), (None, None));
    }

    #[test]
    fn maps_acp_args_and_modes() {
        let mut spec = sample_spec();
        assert_eq!(acp_args(&spec), ["acp", "--stdio"]);

        spec.remote_mcp =
            Some(crate::remote::mcp::RemoteMcpLaunch::new(PathBuf::from("/bin/neuron"), Path::new("/data"), "t-1"));
        assert_eq!(acp_args(&spec), ["acp", "--stdio", "--cli_dir_name", REMOTE_CLI_DIR_NAME]);

        assert_eq!(acp_mode("manual", false), ("default", false));
        assert_eq!(acp_mode("acceptEdits", false), ("accept-edits", false));
        assert_eq!(acp_mode("auto", false), ("auto", false));
        assert_eq!(acp_mode("plan", false), ("plan", false));
        assert_eq!(acp_mode("bypassPermissions", false), ("default", true));
        assert_eq!(acp_mode("bypassPermissions", true), ("default", false));
        assert_eq!(acp_mode("plan", true), ("plan", false));
    }

    #[test]
    fn builds_per_session_mcp_servers_and_system_prompt() {
        let paths = crate::memory::MemoryPaths { db_path: PathBuf::from("a.db"), file_path: PathBuf::from("m.md") };
        let mcp = crate::memory::mcp::McpLaunch::new(PathBuf::from("neuron"), &paths, "antigravity", None, Some("t-1"));
        let remote = crate::remote::mcp::RemoteMcpLaunch::new(PathBuf::from("neuron"), Path::new("/data"), "t-1");
        let mut spec = sample_spec();
        spec.mcp = Some(mcp);
        spec.remote_mcp = Some(remote);
        spec.mcp_token = Some("tok-1".into());
        spec.project_dir = Some(PathBuf::from("/repo"));

        let (servers, eager) = build_mcp_servers(&spec);
        assert_eq!(servers.len(), 2);
        assert_eq!(eager, ["neuron", "neuron_remote"]);
        assert_eq!(servers[0]["name"], "neuron");
        assert_eq!(servers[1]["name"], "neuron_remote");

        let sys = build_system_prompt(&spec).expect("system prompt");
        assert!(sys.contains("Neuron context"));
        assert!(sys.contains("Remote Workspace Mode"));
    }

    #[test]
    fn enforces_local_and_cross_device_permission_rules() {
        // Local mode: memory tools auto-allowed, chats_send prompts, shell prompts unless bypassPermissions.
        assert_eq!(auto_permission_decision(false, "manual", None, "neuron.neuron_memory", &json!({})), Some(true));
        assert_eq!(auto_permission_decision(false, "manual", None, "neuron.neuron_chats_send", &json!({})), None);
        assert_eq!(
            auto_permission_decision(false, "bypassPermissions", None, "neuron.neuron_chats_send", &json!({})),
            Some(true)
        );
        assert_eq!(auto_permission_decision(false, "manual", None, "run_command", &json!({})), None);
        assert_eq!(auto_permission_decision(false, "bypassPermissions", None, "run_command", &json!({})), Some(true));

        // Local attachments read_file auto-approved only inside canonicalized attachments_dir.
        let tmp = std::env::temp_dir().join(format!("neuron-acp-att-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&tmp).unwrap();
        let att_file = tmp.join("doc.txt");
        std::fs::write(&att_file, "hi").unwrap();
        let root = tmp.canonicalize().unwrap();
        assert_eq!(
            auto_permission_decision(
                false,
                "manual",
                Some(&root),
                "read_file",
                &json!({"Path": att_file.to_string_lossy()})
            ),
            Some(true)
        );
        assert_eq!(
            auto_permission_decision(false, "manual", Some(&root), "read_file", &json!({"Path": "/other/file.txt"})),
            None
        );
        let _ = std::fs::remove_dir_all(&tmp);

        // Cross-device mode: local tools ALWAYS denied, even in bypassPermissions!
        assert_eq!(auto_permission_decision(true, "bypassPermissions", None, "run_command", &json!({})), Some(false));
        assert_eq!(auto_permission_decision(true, "bypassPermissions", None, "edit_file", &json!({})), Some(false));
        assert_eq!(auto_permission_decision(true, "bypassPermissions", None, "read_file", &json!({})), Some(false));
        // Cross-device remote tools follow mode policy.
        assert_eq!(auto_permission_decision(true, "plan", None, "neuron_remote.remote_read", &json!({})), Some(true));
        assert_eq!(auto_permission_decision(true, "plan", None, "neuron_remote.remote_write", &json!({})), Some(false));
        assert_eq!(auto_permission_decision(true, "manual", None, "neuron_remote.remote_read", &json!({})), Some(true));
        assert_eq!(auto_permission_decision(true, "manual", None, "neuron_remote.remote_write", &json!({})), None);
        assert_eq!(
            auto_permission_decision(true, "acceptEdits", None, "neuron_remote.remote_write", &json!({})),
            Some(true)
        );
        assert_eq!(auto_permission_decision(true, "acceptEdits", None, "neuron_remote.remote_run", &json!({})), None);
        assert_eq!(
            auto_permission_decision(true, "bypassPermissions", None, "neuron_remote.remote_run", &json!({})),
            Some(true)
        );
    }

    #[test]
    fn builds_fork_params_and_side_question_prompt() {
        assert!(supports_fork(&json!({ "agentCapabilities": { "sessionCapabilities": { "fork": {} } } })));
        assert!(supports_fork(&json!({ "agentCapabilities": { "session_capabilities": { "fork": {} } } })));
        assert!(!supports_fork(&json!({ "agentCapabilities": { "sessionCapabilities": { "fork": null } } })));
        assert!(!supports_fork(&json!({})));

        let unpinned = fork_params("s-1", Path::new("/repo"), None);
        assert_eq!(unpinned["sessionId"], "s-1");
        assert_eq!(unpinned["cwd"], "/repo");
        assert_eq!(unpinned["mcpServers"], json!([]));
        assert!(unpinned.get("_meta").is_none());

        let pinned = fork_params("s-1", Path::new("/repo"), Some("step-3"));
        assert_eq!(pinned.pointer("/_meta/jetbrains/air/fork/messageId"), Some(&json!("step-3")));

        let blank = fork_params("s-1", Path::new("/repo"), Some("  "));
        assert!(blank.get("_meta").is_none());

        let simple = build_side_question_prompt("What is x?", &[]);
        assert!(simple.contains("`/btw` side question"));
        assert!(simple.contains("What is x?"));
        assert!(!simple.contains("Previous `/btw` exchanges"));

        let with_hist = build_side_question_prompt(
            "And then?",
            &[SideExchange { question: "Why x?".into(), response: "Because.".into() }],
        );
        assert!(with_hist.contains("Previous `/btw` exchanges"));
        assert!(with_hist.contains("- Question: Why x?\n  Answer: Because."));
        assert!(with_hist.ends_with("Side question:\nAnd then?"));
    }
}
