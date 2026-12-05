//! MCP server discovery across Claude Code, Antigravity, and Codex.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

use crate::agents::events::AgentKind;
use crate::agents::process::command;

use super::{
    ExtensionLocation, ExtensionLocationKind, ExtensionScope, McpServerEntry, McpTransport, normalize_path_key,
};

const CODEX_LIST_TIMEOUT: Duration = Duration::from_secs(6);

/// Virtual entry describing Neuron's per-session injected `neuron` MCP server (Claude Code & Codex).
pub(crate) fn neuron_injected_entry(agent: AgentKind) -> McpServerEntry {
    let exe = crate::util::neuron_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "neuron".into());
    McpServerEntry {
        agent,
        name: crate::memory::mcp::SERVER_NAME.into(),
        scope: ExtensionScope::NeuronManaged,
        transport: McpTransport::Stdio { command: exe, args: vec!["--mcp-memory".into()] },
        enabled: Some(true),
        disabled_reason: None,
        env_keys: Vec::new(),
        header_keys: Vec::new(),
        source_path: None,
        plugin_name: None,
        managed_by_neuron: true,
        overridden_by: None,
        can_toggle: false,
        can_remove: false,
        can_check_health: false,
    }
}

/// Populate `can_toggle`, `can_remove`, and `can_check_health` based on agent, scope, and project context.
pub(crate) fn apply_capabilities(entry: &mut McpServerEntry, has_cwd: bool) {
    if entry.managed_by_neuron || entry.scope == ExtensionScope::Plugin {
        entry.can_toggle = false;
        entry.can_remove = false;
        entry.can_check_health = false;
        return;
    }
    entry.can_check_health = entry.overridden_by.is_none();
    match entry.agent {
        AgentKind::Antigravity => {
            entry.can_toggle = entry.scope == ExtensionScope::User;
            entry.can_remove = entry.scope == ExtensionScope::User;
        }
        AgentKind::ClaudeCode => {
            entry.can_toggle =
                has_cwd && matches!(entry.scope, ExtensionScope::Project | ExtensionScope::Local | ExtensionScope::User);
            entry.can_remove = matches!(entry.scope, ExtensionScope::User)
                || (has_cwd && matches!(entry.scope, ExtensionScope::Project | ExtensionScope::Local));
        }
        AgentKind::Codex => {
            entry.can_toggle = false;
            entry.can_remove = entry.scope == ExtensionScope::User;
        }
        AgentKind::Generic => {
            entry.can_toggle = false;
            entry.can_remove = false;
            entry.can_check_health = false;
        }
    }
}

/// Collect filesystem-based MCP configs (Claude Code & Antigravity). Codex MCPs are collected via `codex_cli_list`.
pub(crate) fn collect_fs(
    agent: AgentKind,
    home: &Path,
    cwd: Option<&Path>,
    neuron_mcp_enabled: bool,
    out: &mut Vec<McpServerEntry>,
    warnings: &mut Vec<String>,
) {
    match agent {
        AgentKind::ClaudeCode => {
            let mut list = collect_claude(home, cwd, warnings);
            if neuron_mcp_enabled && !list.iter().any(|m| m.managed_by_neuron) {
                list.push(neuron_injected_entry(AgentKind::ClaudeCode));
            }
            mark_overrides(&mut list);
            out.extend(list);
        }
        AgentKind::Antigravity => {
            let mut list = collect_antigravity(home, cwd, warnings);
            mark_overrides(&mut list);
            out.extend(list);
        }
        AgentKind::Codex | AgentKind::Generic => {}
    }
}

/// Known MCP config files for `agent` (for location listing and local open-file validation).
pub(crate) fn locations_for(agent: AgentKind, home: &Path, cwd: Option<&Path>) -> Vec<ExtensionLocation> {
    let mut list = Vec::new();
    let push = |list: &mut Vec<ExtensionLocation>, scope: ExtensionScope, label: &str, path: PathBuf| {
        let exists = path.exists();
        list.push(ExtensionLocation {
            agent,
            kind: ExtensionLocationKind::Mcp,
            scope,
            label: label.into(),
            path: path.display().to_string(),
            exists,
        });
    };
    match agent {
        AgentKind::ClaudeCode => {
            if let Some(dir) = cwd {
                push(&mut list, ExtensionScope::Project, ".mcp.json", dir.join(".mcp.json"));
            }
            push(&mut list, ExtensionScope::User, "~/.claude.json", home.join(".claude.json"));
        }
        AgentKind::Antigravity => {
            if let Some(dir) = cwd {
                let plugins = dir.join(".agents").join("plugins");
                if plugins.is_dir() {
                    push(&mut list, ExtensionScope::Plugin, ".agents/plugins", plugins);
                }
            }
            push(
                &mut list,
                ExtensionScope::User,
                "~/.gemini/config/mcp_config.json",
                home.join(".gemini").join("config").join("mcp_config.json"),
            );
        }
        AgentKind::Codex => {
            if let Some(dir) = cwd {
                push(&mut list, ExtensionScope::Project, ".codex/config.toml", dir.join(".codex").join("config.toml"));
            }
            push(&mut list, ExtensionScope::User, "~/.codex/config.toml", home.join(".codex").join("config.toml"));
        }
        AgentKind::Generic => {}
    }
    list
}

/// All known MCP config file paths (used for open-path validation).
pub(crate) fn known_config_files(home: &Path, cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut files = vec![
        home.join(".claude.json"),
        home.join(".claude").join("settings.json"),
        home.join(".gemini").join("config").join("mcp_config.json"),
        home.join(".gemini").join("antigravity-cli").join("mcp_config.json"),
        home.join(".codex").join("config.toml"),
    ];
    if let Some(dir) = cwd {
        files.push(dir.join(".mcp.json"));
        files.push(dir.join(".claude").join("settings.json"));
        files.push(dir.join(".claude").join("settings.local.json"));
        files.push(dir.join(".codex").join("config.toml"));
    }
    files
}

/// Mark lower-precedence entries shadowed by a higher-precedence server of the same name (for one agent).
pub(crate) fn mark_overrides(entries: &mut [McpServerEntry]) {
    let mut best_scope: HashMap<String, ExtensionScope> = HashMap::new();
    for entry in entries.iter() {
        if entry.managed_by_neuron && entry.scope == ExtensionScope::NeuronManaged {
            continue;
        }
        let key = entry.name.to_lowercase();
        best_scope
            .entry(key)
            .and_modify(|s| {
                if entry.scope < *s {
                    *s = entry.scope;
                }
            })
            .or_insert(entry.scope);
    }
    for entry in entries.iter_mut() {
        if entry.managed_by_neuron && entry.scope == ExtensionScope::NeuronManaged {
            continue;
        }
        if let Some(&winner) = best_scope.get(&entry.name.to_lowercase())
            && winner < entry.scope
        {
            entry.overridden_by = Some(winner);
        }
    }
}

// ---- Shared JSON helpers ----------------------------------------------------------------------------

fn read_json_file(path: &Path, warnings: &mut Vec<String>) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) => {
            warnings.push(format!("{}: {err}", path.display()));
            return None;
        }
    };
    let clean = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    match serde_json::from_str::<Value>(clean) {
        Ok(v) => Some(v),
        Err(err) => {
            warnings.push(format!("{}: {err}", path.display()));
            None
        }
    }
}

fn sorted_object_keys(v: Option<&Value>) -> Vec<String> {
    let mut keys: Vec<String> = v
        .and_then(Value::as_object)
        .map(|obj| obj.keys().cloned().collect())
        .unwrap_or_default();
    keys.sort();
    keys
}

fn parse_json_server(
    agent: AgentKind,
    name: &str,
    cfg: &Value,
    scope: ExtensionScope,
    source_path: &Path,
    plugin_name: Option<String>,
) -> Option<McpServerEntry> {
    let obj = cfg.as_object()?;
    let kind = obj.get("type").and_then(Value::as_str).unwrap_or("").to_lowercase();
    let url = obj
        .get("url")
        .or_else(|| obj.get("serverUrl"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let transport = if let Some(u) = url {
        if kind == "sse" {
            McpTransport::Sse { url: u.to_string() }
        } else {
            McpTransport::Http { url: u.to_string() }
        }
    } else if let Some(cmd) = obj.get("command").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        let args: Vec<String> = obj
            .get("args")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        McpTransport::Stdio { command: cmd.to_string(), args }
    } else {
        return None;
    };

    let disabled = obj.get("disabled").and_then(Value::as_bool);
    let enabled = disabled.map(|d| !d);

    let is_neuron = is_neuron_managed(name, &transport);

    Some(McpServerEntry {
        agent,
        name: name.to_string(),
        scope,
        transport,
        enabled,
        disabled_reason: None,
        env_keys: sorted_object_keys(obj.get("env")),
        header_keys: sorted_object_keys(obj.get("headers")),
        source_path: Some(source_path.display().to_string()),
        plugin_name,
        managed_by_neuron: is_neuron,
        overridden_by: None,
        can_toggle: false,
        can_remove: false,
        can_check_health: false,
    })
}

fn is_neuron_managed(name: &str, transport: &McpTransport) -> bool {
    let matches_name = name == crate::memory::mcp::SERVER_NAME || name == crate::remote::mcp::SERVER_NAME;
    if !matches_name {
        return false;
    }
    match transport {
        McpTransport::Stdio { args, .. } => args.iter().any(|a| a == "--mcp-memory" || a == "--mcp-remote"),
        _ => false,
    }
}

fn string_set(v: Option<&Value>) -> HashSet<String> {
    v.and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

// ---- Claude Code ------------------------------------------------------------------------------------

fn collect_claude(home: &Path, cwd: Option<&Path>, warnings: &mut Vec<String>) -> Vec<McpServerEntry> {
    let mut out = Vec::new();
    let claude_json_path = home.join(".claude.json");
    let mut disabled_servers: HashSet<String> = HashSet::new();
    let mut disabled_mcpjson: HashSet<String> = HashSet::new();
    let mut enabled_mcpjson: HashSet<String> = HashSet::new();
    let mut enable_all_project = false;

    if let Some(root) = read_json_file(&claude_json_path, warnings) {
        // User-global servers.
        if let Some(servers) = root.get("mcpServers").and_then(Value::as_object) {
            for (name, cfg) in servers {
                if let Some(mut entry) =
                    parse_json_server(AgentKind::ClaudeCode, name, cfg, ExtensionScope::User, &claude_json_path, None)
                {
                    if entry.enabled.is_none() {
                        entry.enabled = Some(true);
                    }
                    out.push(entry);
                }
            }
        }

        // Per-project local config in `~/.claude.json` → `projects[cwd]`.
        if let Some(dir) = cwd {
            let target = normalize_path_key(&dir.display().to_string());
            let target_canon = std::fs::canonicalize(dir)
                .ok()
                .map(|p| normalize_path_key(&p.display().to_string()));
            if let Some(projects) = root.get("projects").and_then(Value::as_object) {
                for (raw_key, proj_val) in projects {
                    let key_norm = normalize_path_key(raw_key);
                    let matches = key_norm == target || target_canon.as_deref() == Some(key_norm.as_str());
                    if !matches {
                        continue;
                    }
                    disabled_servers.extend(string_set(proj_val.get("disabledMcpServers")));
                    disabled_mcpjson.extend(string_set(proj_val.get("disabledMcpjsonServers")));
                    enabled_mcpjson.extend(string_set(proj_val.get("enabledMcpjsonServers")));
                    if let Some(servers) = proj_val.get("mcpServers").and_then(Value::as_object) {
                        for (name, cfg) in servers {
                            if let Some(mut entry) = parse_json_server(
                                AgentKind::ClaudeCode,
                                name,
                                cfg,
                                ExtensionScope::Local,
                                &claude_json_path,
                                None,
                            ) {
                                if entry.enabled.is_none() {
                                    entry.enabled = Some(true);
                                }
                                out.push(entry);
                            }
                        }
                    }
                }
            }
        }
    }

    // Settings files may also approve or disable `.mcp.json` servers.
    let mut settings_paths = vec![home.join(".claude").join("settings.json")];
    if let Some(dir) = cwd {
        settings_paths.push(dir.join(".claude").join("settings.json"));
        settings_paths.push(dir.join(".claude").join("settings.local.json"));
    }
    for sp in settings_paths {
        if let Some(s) = read_json_file(&sp, warnings) {
            if s.get("enableAllProjectMcpServers").and_then(Value::as_bool) == Some(true) {
                enable_all_project = true;
            }
            enabled_mcpjson.extend(string_set(s.get("enabledMcpjsonServers")));
            disabled_mcpjson.extend(string_set(s.get("disabledMcpjsonServers")));
        }
    }

    // Apply `disabledMcpServers` to user/local servers.
    for entry in &mut out {
        if disabled_servers.contains(&entry.name) {
            entry.enabled = Some(false);
        }
    }

    // Project `.mcp.json`.
    if let Some(dir) = cwd {
        let mcp_json = dir.join(".mcp.json");
        if let Some(doc) = read_json_file(&mcp_json, warnings)
            && let Some(servers) = doc.get("mcpServers").and_then(Value::as_object)
        {
            for (name, cfg) in servers {
                if let Some(mut entry) =
                    parse_json_server(AgentKind::ClaudeCode, name, cfg, ExtensionScope::Project, &mcp_json, None)
                {
                    if disabled_mcpjson.contains(name) || disabled_servers.contains(name) {
                        entry.enabled = Some(false);
                    } else if enabled_mcpjson.contains(name) || enable_all_project {
                        entry.enabled = Some(true);
                    } else if entry.enabled.is_none() {
                        // Project `.mcp.json` server not explicitly approved yet.
                        entry.enabled = None;
                    }
                    out.push(entry);
                }
            }
        }
    }

    out
}

// ---- Antigravity ------------------------------------------------------------------------------------

fn collect_antigravity(home: &Path, cwd: Option<&Path>, warnings: &mut Vec<String>) -> Vec<McpServerEntry> {
    let mut out = Vec::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();

    // Global configs (`~/.gemini/config/mcp_config.json` is primary; check antigravity-cli variant if separate).
    let global_files = [
        home.join(".gemini").join("config").join("mcp_config.json"),
        home.join(".gemini").join("antigravity-cli").join("mcp_config.json"),
    ];
    for file in global_files {
        let canon = std::fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
        if !seen_files.insert(canon) {
            continue;
        }
        if let Some(doc) = read_json_file(&file, warnings)
            && let Some(servers) = doc.get("mcpServers").and_then(Value::as_object)
        {
            for (name, cfg) in servers {
                if let Some(mut entry) =
                    parse_json_server(AgentKind::Antigravity, name, cfg, ExtensionScope::User, &file, None)
                {
                    if entry.enabled.is_none() {
                        entry.enabled = Some(true);
                    }
                    out.push(entry);
                }
            }
        }
    }

    // Workspace plugins (`<cwd>/.agents/plugins/<plugin>/mcp_config.json` and `.agent/plugins/...`).
    if let Some(dir) = cwd {
        for rel in [".agents", ".agent"] {
            let plugins_dir = dir.join(rel).join("plugins");
            let Ok(entries) = std::fs::read_dir(&plugins_dir) else { continue };
            for entry in entries.flatten() {
                let pdir = entry.path();
                if !pdir.is_dir() {
                    continue;
                }
                let mcp_file = pdir.join("mcp_config.json");
                if !mcp_file.is_file() {
                    continue;
                }
                let canon = std::fs::canonicalize(&mcp_file).unwrap_or_else(|_| mcp_file.clone());
                if !seen_files.insert(canon) {
                    continue;
                }
                let plugin_name = read_json_file(&pdir.join("plugin.json"), warnings)
                    .and_then(|v| v.get("name").and_then(Value::as_str).map(str::to_string))
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());
                if let Some(doc) = read_json_file(&mcp_file, warnings)
                    && let Some(servers) = doc.get("mcpServers").and_then(Value::as_object)
                {
                    for (name, cfg) in servers {
                        if let Some(mut parsed) = parse_json_server(
                            AgentKind::Antigravity,
                            name,
                            cfg,
                            ExtensionScope::Plugin,
                            &mcp_file,
                            Some(plugin_name.clone()),
                        ) {
                            if parsed.enabled.is_none() {
                                parsed.enabled = Some(true);
                            }
                            out.push(parsed);
                        }
                    }
                }
            }
        }
    }

    out
}

// ---- Codex (`codex mcp list --json`) ----------------------------------------------------------------

pub(crate) async fn codex_cli_list(cwd: Option<&Path>) -> Result<Vec<McpServerEntry>, String> {
    let binary = std::env::var("NEURON_CODEX_BIN").unwrap_or_else(|_| "codex".into());
    let run_dir = cwd.filter(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    let args = vec!["mcp".to_string(), "list".to_string(), "--json".to_string()];

    let child = command(&binary, &args, &run_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();

    let output = match tokio::time::timeout(CODEX_LIST_TIMEOUT, child).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(Err(_)) => return Ok(Vec::new()),
        Err(_) => {
            return Err(crate::tr!(
                "Codex n'a pas répondu à temps lors de la lecture des serveurs MCP",
                "Codex timed out while listing MCP servers"
            ));
        }
    };

    if !output.status.success() {
        return Ok(Vec::new());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_codex_list_json(&stdout).map_err(|e| format!("codex mcp list: {e}"))
}

pub(crate) fn parse_codex_list_json(raw: &str) -> Result<Vec<McpServerEntry>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let val: Value = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
    let Some(items) = val.as_array() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(name) = item.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let enabled = item.get("enabled").and_then(Value::as_bool).or(Some(true));
        let disabled_reason = item
            .get("disabled_reason")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);

        let Some(tr) = item.get("transport").and_then(Value::as_object) else {
            continue;
        };
        let tr_type = tr.get("type").and_then(Value::as_str).unwrap_or("").to_lowercase();
        let transport = if let Some(url) = tr.get("url").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            if tr_type == "sse" {
                McpTransport::Sse { url: url.to_string() }
            } else {
                McpTransport::Http { url: url.to_string() }
            }
        } else if let Some(cmd) = tr.get("command").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let args: Vec<String> = tr
                .get("args")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            McpTransport::Stdio { command: cmd.to_string(), args }
        } else {
            continue;
        };

        // Collect ONLY env/header NAMES, never values.
        let mut env_keys = BTreeSet::new();
        if let Some(env_obj) = tr.get("env").and_then(Value::as_object) {
            for k in env_obj.keys() {
                env_keys.insert(k.clone());
            }
        }
        if let Some(vars) = tr.get("env_vars").and_then(Value::as_array) {
            for k in vars.iter().filter_map(Value::as_str) {
                env_keys.insert(k.to_string());
            }
        }
        if let Some(tok) = tr.get("bearer_token_env_var").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            env_keys.insert(tok.to_string());
        }

        let mut header_keys = BTreeSet::new();
        for field in ["http_headers", "env_http_headers", "headers"] {
            if let Some(h_obj) = tr.get(field).and_then(Value::as_object) {
                for k in h_obj.keys() {
                    header_keys.insert(k.clone());
                }
            }
        }

        let is_neuron = is_neuron_managed(name, &transport);

        out.push(McpServerEntry {
            agent: AgentKind::Codex,
            name: name.to_string(),
            scope: ExtensionScope::User,
            transport,
            enabled,
            disabled_reason,
            env_keys: env_keys.into_iter().collect(),
            header_keys: header_keys.into_iter().collect(),
            source_path: None,
            plugin_name: None,
            managed_by_neuron: is_neuron,
            overridden_by: None,
            can_toggle: false,
            can_remove: false,
            can_check_health: false,
        });
    }
    Ok(out)
}

/// Tag Codex MCP entries with `Project` vs `User` scope and source file path.
pub(crate) fn tag_codex_scopes(entries: &mut [McpServerEntry], cwd: Option<&Path>, home: &Path) {
    let project_toml = cwd.map(|d| d.join(".codex").join("config.toml")).filter(|p| p.is_file());
    let project_text = project_toml.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
    let user_toml = home.join(".codex").join("config.toml");
    let user_path = user_toml.is_file().then(|| user_toml.display().to_string());

    for entry in entries.iter_mut() {
        let in_project = project_text
            .as_deref()
            .is_some_and(|txt| toml_declares_mcp(txt, &entry.name));
        if in_project {
            entry.scope = ExtensionScope::Project;
            entry.source_path = project_toml.as_ref().map(|p| p.display().to_string());
        } else {
            entry.scope = ExtensionScope::User;
            entry.source_path = user_path.clone();
        }
    }
}

/// Lightweight check whether a Codex `config.toml` mentions `[mcp_servers.<name>]` or `mcp_servers.<name>.`.
fn toml_declares_mcp(text: &str, name: &str) -> bool {
    let bare = format!("mcp_servers.{name}");
    let quoted = format!("mcp_servers.\"{name}\"");
    let single = format!("mcp_servers.'{name}'");
    text.lines().any(|line| {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        let inner = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(trimmed).trim();
        [bare.as_str(), quoted.as_str(), single.as_str()].iter().any(|needle| {
            inner == *needle
                || inner
                    .strip_prefix(needle)
                    .is_some_and(|rest| rest.starts_with('.') || rest.starts_with(' ') || rest.starts_with('='))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_user_local_and_project_mcps_without_leaking_secrets() {
        let tmp = std::env::temp_dir().join(format!("neuron-mcp-claude-{}", uuid::Uuid::new_v4()));
        let home = tmp.join("home");
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&repo).unwrap();

        let repo_key = repo.display().to_string().replace('\\', "/");
        std::fs::write(
            home.join(".claude.json"),
            serde_json::json!({
                "mcpServers": {
                    "github": {
                        "command": "npx",
                        "args": ["-y", "@modelcontextprotocol/server-github"],
                        "env": { "GITHUB_TOKEN": "ghp_super_secret_value" }
                    },
                    "shared": { "command": "user-cmd" }
                },
                "projects": {
                    repo_key: {
                        "mcpServers": {
                            "shared": { "command": "local-cmd" }
                        },
                        "disabledMcpjsonServers": ["blocked-srv"],
                        "enabledMcpjsonServers": ["approved-srv"]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        std::fs::write(
            repo.join(".mcp.json"),
            serde_json::json!({
                "mcpServers": {
                    "approved-srv": { "type": "http", "url": "https://mcp.example.com/mcp", "headers": { "Authorization": "Bearer secret" } },
                    "blocked-srv": { "command": "blocked" },
                    "pending-srv": { "command": "pending" }
                }
            })
            .to_string(),
        )
        .unwrap();

        let mut warnings = Vec::new();
        let mut list = collect_claude(&home, Some(&repo), &mut warnings);
        mark_overrides(&mut list);
        assert!(warnings.is_empty());

        let github = list.iter().find(|m| m.name == "github").unwrap();
        assert_eq!(github.env_keys, vec!["GITHUB_TOKEN".to_string()]);
        assert_eq!(github.scope, ExtensionScope::User);

        let approved = list.iter().find(|m| m.name == "approved-srv").unwrap();
        assert_eq!(approved.enabled, Some(true));
        assert_eq!(approved.header_keys, vec!["Authorization".to_string()]);

        let blocked = list.iter().find(|m| m.name == "blocked-srv").unwrap();
        assert_eq!(blocked.enabled, Some(false));

        let pending = list.iter().find(|m| m.name == "pending-srv").unwrap();
        assert_eq!(pending.enabled, None);

        let user_shared = list.iter().find(|m| m.name == "shared" && m.scope == ExtensionScope::User).unwrap();
        assert_eq!(user_shared.overridden_by, Some(ExtensionScope::Local));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_codex_json_without_secret_values() {
        let json = r#"[
            {
                "name": "github",
                "enabled": true,
                "disabled_reason": null,
                "transport": {
                    "type": "stdio",
                    "command": "npx",
                    "args": ["-y", "mcp-github"],
                    "env": { "GH_TOKEN": "secret-123" },
                    "env_vars": ["EXTRA_VAR"]
                }
            },
            {
                "name": "remote-api",
                "enabled": false,
                "disabled_reason": "disabled by user",
                "transport": {
                    "type": "streamable_http",
                    "url": "https://api.example.com/mcp",
                    "bearer_token_env_var": "API_TOKEN",
                    "http_headers": { "X-Custom": "secret-header" }
                }
            }
        ]"#;
        let list = parse_codex_list_json(json).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].env_keys, vec!["EXTRA_VAR", "GH_TOKEN"]);
        assert_eq!(list[1].enabled, Some(false));
        assert_eq!(list[1].disabled_reason.as_deref(), Some("disabled by user"));
        assert_eq!(list[1].env_keys, vec!["API_TOKEN"]);
        assert_eq!(list[1].header_keys, vec!["X-Custom"]);
        assert!(matches!(&list[1].transport, McpTransport::Http { url } if url == "https://api.example.com/mcp"));
    }

    #[test]
    fn parses_antigravity_global_and_plugin_mcps() {
        let tmp = std::env::temp_dir().join(format!("neuron-mcp-agy-{}", uuid::Uuid::new_v4()));
        let home = tmp.join("home");
        let repo = tmp.join("repo");
        let cfg_dir = home.join(".gemini").join("config");
        let plugin_dir = repo.join(".agents").join("plugins").join("my-plugin");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        std::fs::create_dir_all(&plugin_dir).unwrap();

        std::fs::write(
            cfg_dir.join("mcp_config.json"),
            serde_json::json!({
                "mcpServers": {
                    "neuron": { "command": "neuron.exe", "args": ["--mcp-memory"], "disabled": false },
                    "paused": { "command": "tool", "disabled": true }
                }
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(plugin_dir.join("plugin.json"), r#"{"name":"custom-plug"}"#).unwrap();
        std::fs::write(
            plugin_dir.join("mcp_config.json"),
            serde_json::json!({ "mcpServers": { "db": { "url": "https://db.local/mcp" } } }).to_string(),
        )
        .unwrap();

        let mut warnings = Vec::new();
        let list = collect_antigravity(&home, Some(&repo), &mut warnings);
        assert!(warnings.is_empty());

        let neuron = list.iter().find(|m| m.name == "neuron").unwrap();
        assert!(neuron.managed_by_neuron);
        assert_eq!(neuron.enabled, Some(true));

        let paused = list.iter().find(|m| m.name == "paused").unwrap();
        assert_eq!(paused.enabled, Some(false));

        let plug = list.iter().find(|m| m.name == "db").unwrap();
        assert_eq!(plug.scope, ExtensionScope::Plugin);
        assert_eq!(plug.plugin_name.as_deref(), Some("custom-plug"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn toml_mcp_detection_matches_section_headers() {
        let toml = "\n[mcp_servers.alpha]\ncommand = \"a\"\n\n[mcp_servers.\"beta-two\"]\nurl = \"https://b\"\n";
        assert!(toml_declares_mcp(toml, "alpha"));
        assert!(toml_declares_mcp(toml, "beta-two"));
        assert!(!toml_declares_mcp(toml, "gamma"));
    }
}
