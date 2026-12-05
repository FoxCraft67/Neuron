//! Antigravity (`agy`) adapter: one long-lived `agy -p "" --input-format stream-json` process per chat.
//! Turns are `{"event":"user","message":{...}}` lines. Antigravity has no host permission protocol in print
//! mode: its own `--mode` decides (approvals are not interactive in Neuron). Stop = kill, the next message
//! resumes the conversation with `--conversation <id>`.

pub mod parser;
pub mod quota;

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::agents::events::AgentKind;
use crate::agents::process::{Delivery, spawn_stream_session};
use crate::agents::{AgentAdapter, SessionCommand, SessionHandle, SessionSpec};
use crate::error::AppResult;
use crate::remote::mcp::RemoteMcpLaunch;

use parser::AntigravityParser;

/// Reasoning levels accepted by `agy --effort`.
pub const EFFORT_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// Workspace plugin directory (`<cwd>/.agents/plugins/neuron`) combined with server key `"remote"`
/// yields Antigravity's namespaced MCP server identifier `neuron_remote`.
const REMOTE_PLUGIN_DIR: &str = "neuron";
const REMOTE_SERVER_KEY: &str = "remote";

const REMOTE_RULES_MD: &str = "# Remote Workspace Mode\n\n\
This chat operates on a **remote device** through the `neuron_remote` MCP server.\n\
Your local working directory is an isolated empty scratch folder on the AI host.\n\n\
- ALWAYS use the `neuron_remote` MCP tools (`remote_read`, `remote_write`, `remote_edit`, `remote_search`, `remote_git`, `remote_run`) \
to inspect files, search code, inspect git, edit files, and run commands on the target device.\n\
- NEVER use local shell or file-editing tools (`run_command`, `write_file`, `edit_file`, `replace_file_content`, \
`multi_replace_file_content`, `list_dir`, `find_by_name`, `grep_search`) for project work.\n\
- Only use `read_file` when Antigravity needs to read a lazy MCP tool schema file under `.gemini/antigravity-cli/mcp/neuron_remote/`.\n";

pub struct AntigravityAdapter {
    pub binary: String,
}

impl Default for AntigravityAdapter {
    fn default() -> Self {
        Self { binary: quota::binary() }
    }
}

/// Stages a per-thread Antigravity workspace plugin exposing `neuron_remote` inside the scratch folder.
pub fn stage_remote_plugin(scratch_cwd: &Path, remote_mcp: &RemoteMcpLaunch, mcp_token: Option<&str>) -> AppResult<()> {
    let plugin_dir = scratch_cwd.join(".agents").join("plugins").join(REMOTE_PLUGIN_DIR);
    let rules_dir = plugin_dir.join("rules");
    std::fs::create_dir_all(&rules_dir)?;
    std::fs::write(plugin_dir.join("plugin.json"), serde_json::to_vec_pretty(&json!({ "name": REMOTE_PLUGIN_DIR }))?)?;
    let mut server_cfg = json!({
        "command": remote_mcp.command.display().to_string(),
        "args": remote_mcp.args,
    });
    if let (Some(obj), Some(tok)) = (server_cfg.as_object_mut(), mcp_token) {
        obj.insert("env".into(), json!({ crate::control::MCP_TOKEN_ENV: tok }));
    }
    let mcp_config = json!({
        "mcpServers": {
            REMOTE_SERVER_KEY: server_cfg,
        }
    });
    std::fs::write(plugin_dir.join("mcp_config.json"), serde_json::to_vec_pretty(&mcp_config)?)?;
    std::fs::write(rules_dir.join("AGENTS.md"), REMOTE_RULES_MD)?;
    Ok(())
}

/// Formats a directory path for Antigravity's `read_file(<dir>/)` permission allow-rule.
/// Keeps any Windows drive letter and normalizes separators to `/`, matching `agy`'s rule matcher.
fn read_file_dir_rule(dir: &Path) -> String {
    let raw = dir.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let mut normalized = stripped.replace('\\', "/");
    if !normalized.ends_with('/') {
        normalized.push('/');
    }
    format!("read_file({normalized})")
}

/// Default location of Antigravity CLI's user settings (`~/.gemini/antigravity-cli/settings.json`).
fn user_settings_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".gemini").join("antigravity-cli").join("settings.json"))
}

/// Builds the JSON payload for `agy --settings`.
///
/// `agy --settings '{"permissions": ...}'` replaces the entire `permissions` object from
/// `settings.json` rather than merging it. For local sessions we therefore read the user's
/// existing `permissions` (`allow`, `ask`, `deny`, …) and append Neuron's extra `allow` rules
/// so rules like `command(*)` configured in `/permissions` stay active.
fn merged_permissions_settings(user_settings: Option<&Path>, extra_allow: &[String]) -> Value {
    let mut perms: Map<String, Value> = user_settings
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str::<Value>(raw.strip_prefix('\u{feff}').unwrap_or(&raw)).ok())
        .and_then(|v| v.get("permissions").and_then(Value::as_object).cloned())
        .unwrap_or_default();

    let mut allow: Vec<Value> = perms.remove("allow").and_then(|v| v.as_array().cloned()).unwrap_or_default();
    for rule in extra_allow {
        if !allow.iter().any(|v| v.as_str() == Some(rule.as_str())) {
            allow.push(Value::String(rule.clone()));
        }
    }
    perms.insert("allow".into(), Value::Array(allow));
    json!({ "permissions": Value::Object(perms) })
}

pub fn build_args(spec: &SessionSpec) -> Vec<String> {
    build_args_with_settings(spec, user_settings_path().as_deref())
}

fn build_args_with_settings(spec: &SessionSpec, user_settings: Option<&Path>) -> Vec<String> {
    let mut args: Vec<String> =
        ["--input-format", "stream-json", "--output-format", "stream-json"].iter().map(|s| s.to_string()).collect();
    if spec.remote_mcp.is_some() {
        // Cross-device: keep headless `request-review` (or `plan`) so local shell/write tools on the AI host
        // stay auto-denied while `neuron_remote` tools are explicitly pre-approved via `--settings`.
        if spec.permission_mode == "plan" {
            args.extend(["--mode".into(), "plan".into()]);
        }
    } else {
        match spec.permission_mode.as_str() {
            "acceptEdits" => args.extend(["--mode".into(), "accept-edits".into()]),
            "auto" => args.extend(["--mode".into(), "auto".into()]),
            "plan" => args.extend(["--mode".into(), "plan".into()]),
            "bypassPermissions" => args.push("--dangerously-skip-permissions".into()),
            _ => {} // manual → agy default ("request-review")
        }
    }
    let model = spec.model.as_deref().map(str::trim).filter(|m| !m.is_empty());
    if let Some(model) = model {
        args.extend(["--model".into(), model.into()]);
    }
    // Concrete Antigravity model ids either already encode their effort (`gemini-4-neon-high`,
    // where a different `--effort` conflicts) or do not support `--effort` (`gemini-pro-orchestrator-*`).
    // Only pass `--effort` when letting `agy` pick its default model (no `--model` flag).
    if model.is_none()
        && let Some(effort) = spec.effort.as_deref().filter(|e| EFFORT_LEVELS.contains(e))
    {
        args.extend(["--effort".into(), effort.into()]);
    }
    if let Some(conv) = spec.resume.as_deref().filter(|s| !s.is_empty()) {
        args.extend(["--conversation".into(), conv.into()]);
    }
    let mut allow: Vec<String> = Vec::new();
    if let Some(mcp) = &spec.mcp {
        use crate::memory::mcp::{CHATS_SEND_TOOL, SERVER_NAME, TOOL_NAMES};
        // agy has no per-session CLI flag for global MCP servers: the memory server is registered once
        // (`agy mcp add`), and here we pre-approve its tools for this session.
        let _ = &mcp.command;
        allow.extend(TOOL_NAMES.iter().map(|t| format!("mcp({SERVER_NAME}/{t})")));
        if spec.inter_chat_auto_send {
            allow.push(format!("mcp({SERVER_NAME}/{CHATS_SEND_TOOL})"));
        }
    }
    if spec.remote_mcp.is_some() {
        use crate::remote::mcp::{ALL_TOOLS, READ_ONLY_TOOLS, SERVER_NAME};
        // Headless `agy` auto-denies MCP tools that lack an explicit allow rule.
        let tools: &[&str] = if spec.permission_mode == "plan" { &READ_ONLY_TOOLS } else { &ALL_TOOLS };
        allow.extend(tools.iter().map(|t| format!("mcp({SERVER_NAME}/{t})")));
    }
    if let Some(dir) = &spec.attachments_dir {
        // Attachments live in Neuron's data dir (outside the project workspace): pre-approve read-only access
        // so `agy` can inspect pasted/attached files even when interactive approvals aren't available.
        allow.push(read_file_dir_rule(dir));
    }
    if !allow.is_empty() {
        // Never inherit host allow rules (e.g. `command(*)`) in cross-device mode so local tools stay denied.
        let base = if spec.remote_mcp.is_some() { None } else { user_settings };
        let settings = merged_permissions_settings(base, &allow);
        args.extend(["--settings".into(), settings.to_string()]);
    }
    // `-p` takes a value: give it an empty one so stdin drives the turns. Must stay last.
    args.extend(["-p".into(), String::new()]);
    args
}

fn encode(command: &SessionCommand) -> Delivery {
    match command {
        // agy only accepts text blocks: attachments (images included) are given as paths it opens itself.
        SessionCommand::Prompt(turn) => Delivery::Line(json!({
            "event": "user",
            "message": { "role": "user", "content": turn.text_with_note(|_| false) },
        })),
        SessionCommand::Interrupt => Delivery::Kill,
        SessionCommand::Permission(_) | SessionCommand::SetMode(_) | SessionCommand::Shutdown => Delivery::Ignore,
    }
}

impl AgentAdapter for AntigravityAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Antigravity
    }

    fn start(&self, spec: &SessionSpec) -> AppResult<SessionHandle> {
        if let Some(remote_mcp) = &spec.remote_mcp {
            stage_remote_plugin(&spec.cwd, remote_mcp, spec.mcp_token.as_deref())?;
        }
        let mut extra_env: Vec<(&str, &str)> = Vec::new();
        // `agy` spawns the globally registered `neuron` memory/chats MCP server as a child process: pass the
        // scoped per-session token and project root so `neuron_project_context` / `neuron_chats_send` work reliably.
        if spec.mcp.is_some()
            && let Some(tok) = spec.mcp_token.as_deref()
        {
            extra_env.push((crate::control::MCP_TOKEN_ENV, tok));
        }
        let project_dir_str = spec.project_dir.as_ref().map(|p| p.display().to_string());
        if let Some(dir) = project_dir_str.as_deref() {
            extra_env.push((crate::agents::process::PROJECT_DIR_ENV, dir));
        }
        let mut parser = AntigravityParser::new(uuid::Uuid::new_v4().simple().to_string());
        spawn_stream_session(
            &self.binary,
            &build_args(spec),
            &spec.cwd,
            &extra_env,
            spec.thread_id.clone(),
            encode,
            move |line| parser.feed(line),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn args_map_settings() {
        let spec = SessionSpec {
            thread_id: "t".into(),
            cwd: PathBuf::from("."),
            model: Some("gemini-4-neon-high".into()),
            effort: Some("max".into()),
            permission_mode: "acceptEdits".into(),
            resume: Some("conv-1".into()),
            append_system_prompt: None,
            mcp: None,
            inter_chat_auto_send: false,
            remote_mcp: None,
            mcp_token: None,
            project_dir: None,
            attachments_dir: Some(PathBuf::from(r"C:\Users\alice\AppData\Roaming\dev.neuron.app\attachments")),
            generic: None,
            claude_default_tools: Vec::new(),
        };
        let args = build_args(&spec);
        let joined = args.join(" ");
        assert!(joined.starts_with("--input-format stream-json --output-format stream-json"));
        assert!(joined.contains("--mode accept-edits"));
        assert!(joined.contains("--model gemini-4-neon-high"));
        assert!(!joined.contains("--effort"), "concrete model ids must not pass --effort");
        assert!(joined.contains("--conversation conv-1"));
        assert!(joined.contains("read_file(C:/Users/alice/AppData/Roaming/dev.neuron.app/attachments/)"));
        assert_eq!(&args[args.len() - 2..], ["-p".to_string(), String::new()]);
        assert!(matches!(encode(&SessionCommand::Interrupt), Delivery::Kill));
        assert_eq!(read_file_dir_rule(Path::new(r"\\?\C:\data\attachments")), "read_file(C:/data/attachments/)");
        assert_eq!(
            read_file_dir_rule(Path::new("/home/alice/.local/share/neuron/attachments/")),
            "read_file(/home/alice/.local/share/neuron/attachments/)"
        );

        // Non-effort concrete model (e.g. existing thread with stale effort): never passes `--effort`.
        let mut orchestrator_spec = spec.clone();
        orchestrator_spec.model = Some("gemini-pro-orchestrator-neon".into());
        orchestrator_spec.effort = Some("high".into());
        let orch_joined = build_args(&orchestrator_spec).join(" ");
        assert!(orch_joined.contains("--model gemini-pro-orchestrator-neon"));
        assert!(!orch_joined.contains("--effort"));

        // Default model (no `--model`): `--effort` is forwarded.
        let mut default_spec = spec;
        default_spec.model = None;
        default_spec.effort = Some("high".into());
        let default_joined = build_args(&default_spec).join(" ");
        assert!(!default_joined.contains("--model"));
        assert!(default_joined.contains("--effort high"));
    }

    #[test]
    fn remote_mcp_preapproves_tools_and_stages_plugin() {
        let remote = RemoteMcpLaunch::new(PathBuf::from("/bin/neuron"), Path::new("/data"), "t-42");
        let spec = SessionSpec {
            thread_id: "t-42".into(),
            cwd: PathBuf::from("."),
            model: None,
            effort: None,
            permission_mode: "bypassPermissions".into(),
            resume: None,
            append_system_prompt: None,
            mcp: None,
            inter_chat_auto_send: false,
            remote_mcp: Some(remote.clone()),
            mcp_token: Some("tok-42".into()),
            project_dir: None,
            attachments_dir: None,
            generic: None,
            claude_default_tools: Vec::new(),
        };
        let args = build_args(&spec);
        let joined = args.join(" ");
        // Never bypass permissions on the AI host in cross-device mode.
        assert!(!joined.contains("--dangerously-skip-permissions"));
        assert!(joined.contains("mcp(neuron_remote/remote_read)"));
        assert!(joined.contains("mcp(neuron_remote/remote_run)"));

        let mut plan_spec = spec;
        plan_spec.permission_mode = "plan".into();
        let plan_joined = build_args(&plan_spec).join(" ");
        assert!(plan_joined.contains("--mode plan"));
        assert!(plan_joined.contains("mcp(neuron_remote/remote_read)"));
        assert!(!plan_joined.contains("mcp(neuron_remote/remote_run)"));

        let tmp = std::env::temp_dir().join(format!("neuron-agy-plugin-{}", uuid::Uuid::new_v4()));
        stage_remote_plugin(&tmp, &remote, Some("tok-42")).unwrap();
        let cfg: serde_json::Value =
            serde_json::from_slice(&std::fs::read(tmp.join(".agents/plugins/neuron/mcp_config.json")).unwrap())
                .unwrap();
        assert_eq!(cfg["mcpServers"]["remote"]["command"], "/bin/neuron");
        assert_eq!(cfg["mcpServers"]["remote"]["env"][crate::control::MCP_TOKEN_ENV], "tok-42");
        assert!(tmp.join(".agents/plugins/neuron/plugin.json").is_file());
        assert!(tmp.join(".agents/plugins/neuron/rules/AGENTS.md").is_file());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn chats_send_preapproved_only_when_auto_send_enabled() {
        let paths = crate::memory::MemoryPaths { db_path: PathBuf::from("a.db"), file_path: PathBuf::from("m.md") };
        let mcp = crate::memory::mcp::McpLaunch::new(PathBuf::from("neuron"), &paths, "antigravity", None, None);
        let mut spec = SessionSpec {
            thread_id: "t".into(),
            cwd: PathBuf::from("."),
            model: None,
            effort: None,
            permission_mode: "manual".into(),
            resume: None,
            append_system_prompt: None,
            mcp: Some(mcp),
            inter_chat_auto_send: false,
            remote_mcp: None,
            mcp_token: None,
            project_dir: None,
            attachments_dir: None,
            generic: None,
            claude_default_tools: Vec::new(),
        };
        let without = build_args(&spec).join(" ");
        assert!(without.contains("mcp(neuron/neuron_chats)"));
        assert!(!without.contains("mcp(neuron/neuron_chats_send)"));

        spec.inter_chat_auto_send = true;
        let with = build_args(&spec).join(" ");
        assert!(with.contains("mcp(neuron/neuron_chats_send)"));
    }

    #[test]
    fn merges_user_permissions_for_local_sessions_only() {
        let tmp = std::env::temp_dir().join(format!("neuron-agy-settings-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let settings_file = tmp.join("settings.json");
        // Include a UTF-8 BOM (as written by Windows editors) plus allow/ask/deny rules.
        std::fs::write(
            &settings_file,
            "\u{feff}{\"permissions\":{\"allow\":[\"command(*)\",\"read_file(/att/)\"],\"ask\":[\"command(git push)\"],\"deny\":[\"write_file(.env)\"]}}",
        )
        .unwrap();

        let local_spec = SessionSpec {
            thread_id: "t".into(),
            cwd: PathBuf::from("."),
            model: None,
            effort: None,
            permission_mode: "plan".into(),
            resume: None,
            append_system_prompt: None,
            mcp: None,
            inter_chat_auto_send: false,
            remote_mcp: None,
            mcp_token: None,
            project_dir: None,
            attachments_dir: Some(PathBuf::from("/att")),
            generic: None,
            claude_default_tools: Vec::new(),
        };
        let args = build_args_with_settings(&local_spec, Some(&settings_file));
        let idx = args.iter().position(|a| a == "--settings").expect("--settings present");
        let parsed: Value = serde_json::from_str(&args[idx + 1]).unwrap();
        let allow = parsed["permissions"]["allow"].as_array().unwrap();
        assert_eq!(allow, &vec![json!("command(*)"), json!("read_file(/att/)")], "keeps user rules and deduplicates");
        assert_eq!(parsed["permissions"]["ask"], json!(["command(git push)"]));
        assert_eq!(parsed["permissions"]["deny"], json!(["write_file(.env)"]));

        // Cross-device sessions must NOT inherit host allow rules like `command(*)`.
        let mut remote_spec = local_spec;
        remote_spec.remote_mcp = Some(RemoteMcpLaunch::new(PathBuf::from("/bin/neuron"), Path::new("/data"), "t"));
        let r_args = build_args_with_settings(&remote_spec, Some(&settings_file));
        let r_idx = r_args.iter().position(|a| a == "--settings").expect("--settings present");
        let r_parsed: Value = serde_json::from_str(&r_args[r_idx + 1]).unwrap();
        assert!(!r_parsed["permissions"]["allow"].as_array().unwrap().contains(&json!("command(*)")));
        assert!(r_parsed["permissions"].get("ask").is_none());

        // Missing or invalid settings.json falls back cleanly to Neuron's allow list.
        let missing = tmp.join("missing.json");
        let fallback = merged_permissions_settings(Some(&missing), &["read_file(/att/)".into()]);
        assert_eq!(fallback, json!({ "permissions": { "allow": ["read_file(/att/)"] } }));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
