//! Safe mutations & opt-in health checks for MCP servers and skills (Lot 2).
//!
//! - MCP additions and removals delegate to the official CLI subcommands (`claude mcp`, `codex mcp`, `agy mcp`).
//! - Antigravity toggles use `agy mcp enable/disable`; Claude Code per-project toggles perform a targeted JSON
//!   update on `~/.claude.json` (`projects[cwd]`) preserving every unrelated key.
//! - Skill creation writes a validated `<root>/<slug>/SKILL.md` without overwriting existing folders.
//! - Skill deletion refuses built-in/plugin skills and unlinks symlinks/junctions without touching their targets.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use ts_rs::TS;

use crate::agents::events::AgentKind;
use crate::agents::process::command;
use crate::error::{AppError, AppResult};

use super::{ExtensionScope, McpServerEntry, McpTransport, is_link, normalize_path_key};

const CLI_MUTATION_TIMEOUT: Duration = Duration::from_secs(20);
const HEALTH_CLI_TIMEOUT: Duration = Duration::from_secs(15);
const HEALTH_HTTP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct KeyValuePair {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AddMcpServerInput {
    pub agent: AgentKind,
    pub name: String,
    pub scope: ExtensionScope,
    /// `"stdio"` | `"http"` | `"sse"`.
    pub transport_kind: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub env: Vec<KeyValuePair>,
    pub headers: Vec<KeyValuePair>,
    /// Optional env var name for Codex Streamable HTTP bearer token (`--bearer-token-env-var`).
    pub bearer_token_env_var: Option<String>,
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum McpHealthStatus {
    Ok,
    Pending,
    Disabled,
    Error,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpHealthResult {
    pub agent: AgentKind,
    pub name: String,
    pub status: McpHealthStatus,
    pub summary: String,
    pub latency_ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SkillTarget {
    /// `~/.agents/skills` or `<cwd>/.agents/skills`.
    Shared,
    /// `~/.claude/skills` or `<cwd>/.claude/skills`.
    ClaudeCode,
    /// `~/.gemini/antigravity-cli/skills` or `<cwd>/.agents/skills`.
    Antigravity,
    /// `~/.codex/skills` or `<cwd>/.codex/skills`.
    Codex,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CreateSkillInput {
    pub target: SkillTarget,
    pub scope: ExtensionScope,
    pub name: String,
    pub description: String,
    pub body: String,
    pub project_id: Option<String>,
}

// ---- Validation helpers -----------------------------------------------------------------------------

fn validate_mcp_name(raw: &str) -> AppResult<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(AppError::Invalid(crate::tr!("le nom du serveur MCP est requis", "MCP server name is required")));
    }
    if name.len() > 80 {
        return Err(AppError::Invalid(crate::tr!(
            "le nom du serveur MCP est trop long (80 caractères max)",
            "MCP server name is too long (80 chars max)"
        )));
    }
    if name.starts_with('-') || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return Err(AppError::Invalid(crate::tr!(
            "nom invalide : utilise uniquement lettres, chiffres, « - », « _ » ou « . » (sans commencer par « - »)",
            "invalid name: use only letters, digits, “-”, “_”, or “.” (not starting with “-”)"
        )));
    }
    if name.eq_ignore_ascii_case(crate::memory::mcp::SERVER_NAME)
        || name.eq_ignore_ascii_case(crate::remote::mcp::SERVER_NAME)
    {
        return Err(AppError::Invalid(crate::tr!("ce nom est réservé par Neuron", "this name is reserved by Neuron")));
    }
    Ok(name.to_string())
}

fn validate_skill_name(raw: &str) -> AppResult<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(AppError::Invalid(crate::tr!("le nom du skill est requis", "skill name is required")));
    }
    if name.len() > 80 {
        return Err(AppError::Invalid(crate::tr!(
            "le nom du skill est trop long (80 caractères max)",
            "skill name is too long (80 chars max)"
        )));
    }
    if name.starts_with('.')
        || name.starts_with('-')
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(AppError::Invalid(crate::tr!(
            "nom de skill invalide : utilise uniquement lettres, chiffres, « - » ou « _ »",
            "invalid skill name: use only letters, digits, “-”, or “_”"
        )));
    }
    Ok(name.to_string())
}

fn validate_env_key(raw: &str) -> AppResult<String> {
    let key = raw.trim();
    if key.is_empty()
        || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || key.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        return Err(AppError::Invalid(crate::tr!(
            "nom de variable d'environnement invalide : « {key} »",
            "invalid environment variable name: “{key}”"
        )));
    }
    Ok(key.to_string())
}

fn validate_header_key(raw: &str) -> AppResult<String> {
    let key = raw.trim();
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
        return Err(AppError::Invalid(crate::tr!(
            "nom d'en-tête HTTP invalide : « {key} »",
            "invalid HTTP header name: “{key}”"
        )));
    }
    Ok(key.to_string())
}

fn validate_url(raw: &str) -> AppResult<String> {
    let url = raw.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) || url.len() < 10 {
        return Err(AppError::Invalid(crate::tr!(
            "URL invalide : elle doit commencer par http:// ou https://",
            "invalid URL: it must start with http:// or https://"
        )));
    }
    if url.chars().any(char::is_whitespace) {
        return Err(AppError::Invalid(crate::tr!(
            "l'URL ne doit pas contenir d'espaces",
            "URL must not contain whitespace"
        )));
    }
    Ok(url.to_string())
}

fn cli_binary(agent: AgentKind) -> AppResult<String> {
    match agent {
        AgentKind::ClaudeCode => Ok(std::env::var("NEURON_CLAUDE_BIN").unwrap_or_else(|_| "claude".into())),
        AgentKind::Codex => Ok(std::env::var("NEURON_CODEX_BIN").unwrap_or_else(|_| "codex".into())),
        AgentKind::Antigravity => Ok(crate::agents::antigravity::quota::binary()),
        AgentKind::Generic => Err(AppError::Invalid(crate::tr!(
            "non pris en charge pour les CLI génériques",
            "not supported for generic CLIs"
        ))),
    }
}

pub(crate) async fn run_cli_checked(binary: &str, args: &[String], cwd: &Path, timeout: Duration) -> AppResult<String> {
    let child = command(binary, args, cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).output();

    let output = match tokio::time::timeout(timeout, child).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(AppError::Invalid(crate::tr!(
                "CLI « {binary} » introuvable dans le PATH",
                "CLI “{binary}” not found in PATH"
            )));
        }
        Ok(Err(err)) => return Err(AppError::Other(format!("{binary}: {err}"))),
        Err(_) => {
            return Err(AppError::Other(crate::tr!(
                "la commande « {binary} » n'a pas répondu à temps",
                "“{binary}” timed out"
            )));
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !output.status.success() {
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exit code {:?}", output.status.code())
        };
        return Err(AppError::Other(detail));
    }
    Ok(stdout)
}

// ---- Add MCP server ---------------------------------------------------------------------------------

/// Build CLI arguments for adding an MCP server (pure, unit-tested).
pub(crate) fn build_add_mcp_args(input: &AddMcpServerInput) -> AppResult<Vec<String>> {
    let name = validate_mcp_name(&input.name)?;
    let kind = input.transport_kind.trim().to_lowercase();
    if !matches!(kind.as_str(), "stdio" | "http" | "sse") {
        return Err(AppError::Invalid(crate::tr!(
            "transport MCP inconnu : « {kind} »",
            "unknown MCP transport: “{kind}”"
        )));
    }

    let mut clean_env: Vec<(String, String)> = Vec::new();
    for pair in &input.env {
        if pair.key.trim().is_empty() && pair.value.is_empty() {
            continue;
        }
        let k = validate_env_key(&pair.key)?;
        clean_env.push((k, pair.value.clone()));
    }
    let mut clean_headers: Vec<(String, String)> = Vec::new();
    for pair in &input.headers {
        if pair.key.trim().is_empty() && pair.value.is_empty() {
            continue;
        }
        let k = validate_header_key(&pair.key)?;
        clean_headers.push((k, pair.value.trim().to_string()));
    }

    match input.agent {
        AgentKind::ClaudeCode => {
            let scope_flag = match input.scope {
                ExtensionScope::User => "user",
                ExtensionScope::Project => "project",
                ExtensionScope::Local => "local",
                _ => {
                    return Err(AppError::Invalid(crate::tr!(
                        "portée non prise en charge pour Claude Code",
                        "unsupported scope for Claude Code"
                    )));
                }
            };
            let mut args = vec!["mcp".into(), "add".into(), "-s".into(), scope_flag.into(), "-t".into(), kind.clone()];
            if kind == "stdio" {
                let cmd = input.command.as_deref().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
                    AppError::Invalid(crate::tr!("la commande est requise pour stdio", "command is required for stdio"))
                })?;
                for (k, v) in clean_env {
                    args.push("-e".into());
                    args.push(format!("{k}={v}"));
                }
                args.push(name);
                args.push("--".into());
                args.push(cmd.to_string());
                args.extend(input.args.iter().filter(|a| !a.is_empty()).cloned());
            } else {
                let url = validate_url(input.url.as_deref().unwrap_or(""))?;
                for (k, v) in clean_headers {
                    args.push("-H".into());
                    args.push(format!("{k}: {v}"));
                }
                args.push(name);
                args.push(url);
            }
            Ok(args)
        }
        AgentKind::Antigravity => {
            if input.scope != ExtensionScope::User {
                return Err(AppError::Invalid(crate::tr!(
                    "Antigravity enregistre les serveurs MCP au niveau utilisateur global",
                    "Antigravity registers MCP servers at global user scope"
                )));
            }
            if kind == "sse" {
                return Err(AppError::Invalid(crate::tr!(
                    "Antigravity ne prend pas en charge le transport SSE hérité : utilise Streamable HTTP ou stdio",
                    "Antigravity does not support legacy SSE transport: use Streamable HTTP or stdio"
                )));
            }
            // Note: `agy mcp add` requires all flags before `<name>`.
            let mut args = vec!["mcp".into(), "add".into(), "-t".into(), kind.clone()];
            if kind == "stdio" {
                let cmd = input.command.as_deref().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
                    AppError::Invalid(crate::tr!("la commande est requise pour stdio", "command is required for stdio"))
                })?;
                for (k, v) in clean_env {
                    args.push("-e".into());
                    args.push(format!("{k}={v}"));
                }
                args.push(name);
                args.push("--".into());
                args.push(cmd.to_string());
                args.extend(input.args.iter().filter(|a| !a.is_empty()).cloned());
            } else {
                let url = validate_url(input.url.as_deref().unwrap_or(""))?;
                for (k, v) in clean_headers {
                    args.push("-H".into());
                    args.push(format!("{k}: {v}"));
                }
                args.push(name);
                args.push(url);
            }
            Ok(args)
        }
        AgentKind::Codex => {
            if input.scope != ExtensionScope::User {
                return Err(AppError::Invalid(crate::tr!(
                    "Codex enregistre les serveurs MCP via CLI dans ~/.codex/config.toml (global)",
                    "Codex registers MCP servers via CLI in ~/.codex/config.toml (global)"
                )));
            }
            if kind == "sse" {
                return Err(AppError::Invalid(crate::tr!(
                    "Codex ne prend pas en charge le transport SSE : utilise Streamable HTTP ou stdio",
                    "Codex does not support SSE transport: use Streamable HTTP or stdio"
                )));
            }
            let mut args = vec!["mcp".into(), "add".into()];
            if kind == "stdio" {
                let cmd = input.command.as_deref().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
                    AppError::Invalid(crate::tr!("la commande est requise pour stdio", "command is required for stdio"))
                })?;
                for (k, v) in clean_env {
                    args.push("--env".into());
                    args.push(format!("{k}={v}"));
                }
                args.push(name);
                args.push("--".into());
                args.push(cmd.to_string());
                args.extend(input.args.iter().filter(|a| !a.is_empty()).cloned());
            } else {
                let url = validate_url(input.url.as_deref().unwrap_or(""))?;
                args.push("--url".into());
                args.push(url);
                if let Some(tok_var) = input.bearer_token_env_var.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    let clean_var = validate_env_key(tok_var)?;
                    args.push("--bearer-token-env-var".into());
                    args.push(clean_var);
                }
                args.push(name);
            }
            Ok(args)
        }
        AgentKind::Generic => Err(AppError::Invalid(crate::tr!(
            "non pris en charge pour les CLI génériques",
            "not supported for generic CLIs"
        ))),
    }
}

pub async fn add_mcp_server(input: AddMcpServerInput, cwd: Option<&Path>) -> AppResult<()> {
    if matches!(input.scope, ExtensionScope::Project | ExtensionScope::Local) && cwd.is_none() {
        return Err(AppError::Invalid(crate::tr!(
            "un projet est requis pour cette portée",
            "a project is required for this scope"
        )));
    }
    let args = build_add_mcp_args(&input)?;
    let binary = cli_binary(input.agent)?;
    let run_dir = cwd.filter(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    run_cli_checked(&binary, &args, &run_dir, CLI_MUTATION_TIMEOUT).await?;
    Ok(())
}

// ---- Remove MCP server ------------------------------------------------------------------------------

pub async fn remove_mcp_server(
    agent: AgentKind,
    name: String,
    scope: ExtensionScope,
    cwd: Option<&Path>,
) -> AppResult<()> {
    let clean = validate_mcp_name(&name)?;
    let binary = cli_binary(agent)?;
    let args = match agent {
        AgentKind::ClaudeCode => {
            let scope_flag = match scope {
                ExtensionScope::User => "user",
                ExtensionScope::Project => "project",
                ExtensionScope::Local => "local",
                _ => {
                    return Err(AppError::Invalid(crate::tr!(
                        "ce serveur ne peut pas être supprimé depuis Neuron",
                        "this server cannot be removed from Neuron"
                    )));
                }
            };
            if matches!(scope, ExtensionScope::Project | ExtensionScope::Local) && cwd.is_none() {
                return Err(AppError::Invalid(crate::tr!(
                    "un projet est requis pour supprimer ce serveur",
                    "a project is required to remove this server"
                )));
            }
            vec!["mcp".into(), "remove".into(), "-s".into(), scope_flag.into(), clean]
        }
        AgentKind::Antigravity | AgentKind::Codex => {
            if scope != ExtensionScope::User {
                return Err(AppError::Invalid(crate::tr!(
                    "seuls les serveurs utilisateur globaux peuvent être supprimés via le CLI",
                    "only global user servers can be removed via the CLI"
                )));
            }
            vec!["mcp".into(), "remove".into(), clean]
        }
        AgentKind::Generic => {
            return Err(AppError::Invalid(crate::tr!(
                "non pris en charge pour les CLI génériques",
                "not supported for generic CLIs"
            )));
        }
    };
    let run_dir = cwd.filter(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    run_cli_checked(&binary, &args, &run_dir, CLI_MUTATION_TIMEOUT).await?;
    Ok(())
}

// ---- Enable / disable MCP server --------------------------------------------------------------------

pub async fn set_mcp_enabled(
    agent: AgentKind,
    name: String,
    scope: ExtensionScope,
    enabled: bool,
    cwd: Option<&Path>,
    home: &Path,
) -> AppResult<()> {
    let clean = validate_mcp_name(&name)?;
    match agent {
        AgentKind::Antigravity => {
            if scope != ExtensionScope::User {
                return Err(AppError::Invalid(crate::tr!(
                    "seuls les serveurs globaux Antigravity peuvent être activés/désactivés ici",
                    "only global Antigravity servers can be toggled here"
                )));
            }
            let binary = cli_binary(agent)?;
            let sub = if enabled { "enable" } else { "disable" };
            let args = vec!["mcp".into(), sub.into(), clean];
            run_cli_checked(&binary, &args, &std::env::temp_dir(), CLI_MUTATION_TIMEOUT).await?;
            Ok(())
        }
        AgentKind::ClaudeCode => {
            let Some(dir) = cwd else {
                return Err(AppError::Invalid(crate::tr!(
                    "l'activation/désactivation Claude Code s'applique par projet",
                    "toggling Claude Code servers applies per project"
                )));
            };
            let home_buf = home.to_path_buf();
            let dir_buf = dir.to_path_buf();
            tokio::task::spawn_blocking(move || toggle_claude_project_mcp(&home_buf, &dir_buf, &clean, scope, enabled))
                .await?
        }
        AgentKind::Codex | AgentKind::Generic => Err(AppError::Invalid(crate::tr!(
            "cet agent ne propose pas d'activation/désactivation par commande — ouvre son fichier de config",
            "this agent has no CLI toggle — open its config file instead"
        ))),
    }
}

/// Update `projects[cwd]` in `~/.claude.json` to enable or disable a server for a project.
pub(crate) fn toggle_claude_project_mcp(
    home: &Path,
    cwd: &Path,
    name: &str,
    scope: ExtensionScope,
    enabled: bool,
) -> AppResult<()> {
    static CLAUDE_JSON_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = CLAUDE_JSON_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = home.join(".claude.json");
    let existing_perms = std::fs::metadata(&path).ok().map(|m| m.permissions());
    let mut root: Value = if path.is_file() {
        let raw = std::fs::read_to_string(&path)?;
        let clean = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        serde_json::from_str(clean).map_err(|e| AppError::Other(format!("~/.claude.json: {e}")))?
    } else {
        json!({})
    };

    let root_obj =
        root.as_object_mut().ok_or_else(|| AppError::Other("~/.claude.json: root is not a JSON object".into()))?;
    let projects = root_obj
        .entry("projects")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| AppError::Other("~/.claude.json: projects is not an object".into()))?;

    let target_norm = normalize_path_key(&cwd.display().to_string());
    let target_canon = std::fs::canonicalize(cwd).ok().map(|p| normalize_path_key(&p.display().to_string()));

    let existing_key = projects.keys().find(|k| {
        let kn = normalize_path_key(k);
        kn == target_norm || target_canon.as_deref() == Some(kn.as_str())
    });
    let proj_key = existing_key.cloned().unwrap_or_else(|| cwd.display().to_string().replace('\\', "/"));

    let proj_obj = projects
        .entry(proj_key)
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| AppError::Other("~/.claude.json: project entry is not an object".into()))?;

    let add_to = |obj: &mut Map<String, Value>, field: &str, item: &str| {
        let arr = obj.entry(field).or_insert_with(|| Value::Array(Vec::new())).as_array_mut();
        if let Some(arr) = arr
            && !arr.iter().any(|v| v.as_str() == Some(item))
        {
            arr.push(Value::String(item.to_string()));
        }
    };
    let remove_from = |obj: &mut Map<String, Value>, field: &str, item: &str| {
        if let Some(arr) = obj.get_mut(field).and_then(Value::as_array_mut) {
            arr.retain(|v| v.as_str() != Some(item));
        }
    };

    if scope == ExtensionScope::Project {
        // `.mcp.json` server: controlled by `enabledMcpjsonServers` / `disabledMcpjsonServers`.
        if enabled {
            remove_from(proj_obj, "disabledMcpjsonServers", name);
            remove_from(proj_obj, "disabledMcpServers", name);
            add_to(proj_obj, "enabledMcpjsonServers", name);
        } else {
            remove_from(proj_obj, "enabledMcpjsonServers", name);
            add_to(proj_obj, "disabledMcpjsonServers", name);
        }
    } else {
        // User/Local server: controlled per project by `disabledMcpServers`.
        if enabled {
            remove_from(proj_obj, "disabledMcpServers", name);
        } else {
            add_to(proj_obj, "disabledMcpServers", name);
        }
    }

    let serialized = serde_json::to_vec_pretty(&root)?;
    let tmp_name = format!(".claude.{}.{}.tmp", std::process::id(), uuid::Uuid::new_v4().simple());
    let tmp = path.parent().map_or_else(|| PathBuf::from(&tmp_name), |d| d.join(&tmp_name));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(&serialized)?;
        f.sync_all()?;
        if let Some(perms) = existing_perms {
            let _ = std::fs::set_permissions(&tmp, perms);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = existing_perms;
        std::fs::write(&tmp, &serialized)?;
    }
    if let Err(err) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(AppError::Io(err));
    }
    Ok(())
}

// ---- Opt-in MCP health check ------------------------------------------------------------------------

pub async fn check_mcp_health(
    agent: AgentKind,
    name: String,
    cwd: Option<&Path>,
    home: &Path,
) -> AppResult<McpHealthResult> {
    let started = Instant::now();
    let elapsed_ms = || u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);

    match agent {
        AgentKind::ClaudeCode => {
            if name.is_empty() || name.starts_with('-') || name.contains('\0') {
                return Err(AppError::Invalid(crate::tr!("nom de serveur MCP invalide", "invalid MCP server name")));
            }
            let binary = cli_binary(agent)?;
            let run_dir = cwd.filter(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
            let args = vec!["mcp".into(), "get".into(), name.clone()];
            let child = command(&binary, &args, &run_dir)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output();
            let output = match tokio::time::timeout(HEALTH_CLI_TIMEOUT, child).await {
                Ok(Ok(o)) => o,
                Ok(Err(e)) => {
                    return Ok(McpHealthResult {
                        agent,
                        name,
                        status: McpHealthStatus::Error,
                        summary: e.to_string(),
                        latency_ms: elapsed_ms(),
                    });
                }
                Err(_) => {
                    return Ok(McpHealthResult {
                        agent,
                        name,
                        status: McpHealthStatus::Error,
                        summary: crate::tr!("délai dépassé (15 s)", "timed out (15s)"),
                        latency_ms: elapsed_ms(),
                    });
                }
            };
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let combined = if stdout.trim().is_empty() { stderr.as_ref() } else { stdout.as_ref() };
            let (status, summary) = parse_claude_health_output(combined, output.status.success());
            Ok(McpHealthResult { agent, name, status, summary, latency_ms: elapsed_ms() })
        }
        AgentKind::Codex | AgentKind::Antigravity => {
            // Inspect the server config and verify command availability or HTTP endpoint reachability.
            let snap = super::snapshot(cwd.map(Path::to_path_buf), Some(agent), false).await;
            let _ = home;
            let Some(entry) =
                snap.mcps.into_iter().find(|m| m.agent == agent && m.name == name && m.overridden_by.is_none())
            else {
                return Ok(McpHealthResult {
                    agent,
                    name,
                    status: McpHealthStatus::Unknown,
                    summary: crate::tr!(
                        "serveur introuvable dans la configuration",
                        "server not found in configuration"
                    ),
                    latency_ms: elapsed_ms(),
                });
            };
            if entry.enabled == Some(false) {
                return Ok(McpHealthResult {
                    agent,
                    name,
                    status: McpHealthStatus::Disabled,
                    summary: entry
                        .disabled_reason
                        .unwrap_or_else(|| crate::tr!("serveur désactivé", "server is disabled")),
                    latency_ms: elapsed_ms(),
                });
            }
            let (status, summary) = probe_transport(&entry).await;
            Ok(McpHealthResult { agent, name, status, summary, latency_ms: elapsed_ms() })
        }
        AgentKind::Generic => Err(AppError::Invalid(crate::tr!(
            "non pris en charge pour les CLI génériques",
            "not supported for generic CLIs"
        ))),
    }
}

pub(crate) fn parse_claude_health_output(text: &str, ok_exit: bool) -> (McpHealthStatus, String) {
    let status_line = text
        .lines()
        .map(str::trim)
        .find(|l| l.to_lowercase().starts_with("status:"))
        .unwrap_or_else(|| text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(""));
    let lower = status_line.to_lowercase();
    let clean_summary = status_line
        .strip_prefix("Status:")
        .or_else(|| status_line.strip_prefix("status:"))
        .unwrap_or(status_line)
        .trim()
        .to_string();

    if lower.contains("pending approval") || lower.contains("⏸") {
        (McpHealthStatus::Pending, fallback_summary(clean_summary, "En attente d'approbation", "Pending approval"))
    } else if lower.contains("disabled") {
        (McpHealthStatus::Disabled, fallback_summary(clean_summary, "Désactivé", "Disabled"))
    } else if lower.contains("connected") || lower.contains("✓") {
        (McpHealthStatus::Ok, fallback_summary(clean_summary, "Connecté", "Connected"))
    } else if lower.contains("failed") || lower.contains("error") || lower.contains("✗") || !ok_exit {
        (McpHealthStatus::Error, fallback_summary(clean_summary, "Échec de connexion", "Connection failed"))
    } else {
        (McpHealthStatus::Unknown, fallback_summary(clean_summary, "État inconnu", "Unknown status"))
    }
}

fn fallback_summary(raw: String, fr: &'static str, en: &'static str) -> String {
    if raw.is_empty() { crate::i18n::pick(fr, en).into() } else { raw }
}

async fn probe_transport(entry: &McpServerEntry) -> (McpHealthStatus, String) {
    match &entry.transport {
        McpTransport::Stdio { command: cmd, .. } => {
            let cmd_owned = cmd.clone();
            let resolved = tokio::task::spawn_blocking(move || resolve_executable(&cmd_owned)).await.ok().flatten();
            match resolved {
                Some(path) => {
                    (McpHealthStatus::Ok, crate::tr!("exécutable trouvé ({})", "executable found ({})", path.display()))
                }
                None => (
                    McpHealthStatus::Error,
                    crate::tr!("exécutable introuvable dans le PATH : {cmd}", "executable not found in PATH: {cmd}"),
                ),
            }
        }
        McpTransport::Http { url } | McpTransport::Sse { url } => {
            let client = match reqwest::Client::builder().timeout(HEALTH_HTTP_TIMEOUT).build() {
                Ok(c) => c,
                Err(e) => return (McpHealthStatus::Error, e.to_string()),
            };
            match client.head(url).send().await {
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    if code == 401 || code == 403 {
                        (
                            McpHealthStatus::Pending,
                            crate::tr!(
                                "serveur joignable (HTTP {code} — authentification requise)",
                                "server reachable (HTTP {code} — authentication required)"
                            ),
                        )
                    } else if code < 500 {
                        (
                            McpHealthStatus::Ok,
                            crate::tr!("serveur joignable (HTTP {code})", "server reachable (HTTP {code})"),
                        )
                    } else {
                        (
                            McpHealthStatus::Error,
                            crate::tr!("erreur serveur (HTTP {code})", "server error (HTTP {code})"),
                        )
                    }
                }
                Err(err) => (McpHealthStatus::Error, err.to_string()),
            }
        }
    }
}

/// Check whether `cmd` exists as a direct path or on `PATH` (including Windows `PATHEXT`).
pub(crate) fn resolve_executable(cmd: &str) -> Option<PathBuf> {
    let trimmed = cmd.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let p = Path::new(trimmed);
    if p.components().count() > 1 || p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let exts: Vec<String> = {
        let mut list = vec![String::new()];
        let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        for ext in raw.split(';').filter(|s| !s.trim().is_empty()) {
            list.push(ext.trim().to_string());
        }
        list
    };
    #[cfg(not(windows))]
    let exts: Vec<String> = vec![String::new()];

    for dir in std::env::split_paths(&path_var) {
        for ext in &exts {
            let candidate = if ext.is_empty() { dir.join(trimmed) } else { dir.join(format!("{trimmed}{ext}")) };
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

// ---- Create & delete skills -------------------------------------------------------------------------

fn skill_target_root(
    target: SkillTarget,
    scope: ExtensionScope,
    home: &Path,
    cwd: Option<&Path>,
) -> AppResult<PathBuf> {
    match scope {
        ExtensionScope::User => Ok(match target {
            SkillTarget::Shared => home.join(".agents").join("skills"),
            SkillTarget::ClaudeCode => home.join(".claude").join("skills"),
            SkillTarget::Antigravity => home.join(".gemini").join("antigravity-cli").join("skills"),
            SkillTarget::Codex => home.join(".codex").join("skills"),
        }),
        ExtensionScope::Project => {
            let Some(dir) = cwd else {
                return Err(AppError::Invalid(crate::tr!(
                    "un projet est requis pour créer un skill projet",
                    "a project is required to create a project skill"
                )));
            };
            Ok(match target {
                SkillTarget::Shared | SkillTarget::Antigravity => dir.join(".agents").join("skills"),
                SkillTarget::ClaudeCode => dir.join(".claude").join("skills"),
                SkillTarget::Codex => dir.join(".codex").join("skills"),
            })
        }
        _ => Err(AppError::Invalid(crate::tr!(
            "portée invalide pour un skill (utilisateur ou projet uniquement)",
            "invalid scope for a skill (user or project only)"
        ))),
    }
}

fn yaml_scalar(s: &str) -> String {
    let flat = s.replace(['\r', '\n'], " ").trim().to_string();
    let escaped = flat.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Create `<root>/<name>/SKILL.md` with YAML front-matter. Fails if the folder already exists.
pub fn create_skill(input: &CreateSkillInput, home: &Path, cwd: Option<&Path>) -> AppResult<String> {
    let name = validate_skill_name(&input.name)?;
    let desc = input.description.trim();
    if desc.is_empty() {
        return Err(AppError::Invalid(crate::tr!(
            "une description est requise (elle indique à l'agent quand utiliser ce skill)",
            "a description is required (it tells the agent when to use this skill)"
        )));
    }
    let root = skill_target_root(input.target, input.scope, home, cwd)?;
    let skill_dir = root.join(&name);
    if skill_dir.exists() {
        return Err(AppError::Invalid(crate::tr!(
            "un skill « {name} » existe déjà dans cet emplacement",
            "a skill named “{name}” already exists at this location"
        )));
    }

    let body = input.body.trim();
    let body_section = if body.is_empty() { format!("# {name}\n\n{desc}\n") } else { format!("{body}\n") };
    let content = format!("---\nname: {name}\ndescription: {}\n---\n\n{body_section}", yaml_scalar(desc));

    std::fs::create_dir_all(&skill_dir)?;
    let skill_file = skill_dir.join("SKILL.md");
    std::fs::write(&skill_file, content)?;
    Ok(skill_file.display().to_string())
}

/// Mutable user/project skill roots (excludes `builtin/skills`, `.system`, and `plugins`).
fn mutable_skill_roots(home: &Path, extra_cwds: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = vec![
        home.join(".claude").join("skills"),
        home.join(".claude").join("commands"),
        home.join(".codex").join("skills"),
        home.join(".agents").join("skills"),
        home.join(".gemini").join("antigravity-cli").join("skills"),
        home.join(".gemini").join("config").join("skills"),
    ];
    for cwd in extra_cwds {
        roots.push(cwd.join(".claude").join("skills"));
        roots.push(cwd.join(".claude").join("commands"));
        roots.push(cwd.join(".codex").join("skills"));
        roots.push(cwd.join(".agents").join("skills"));
        roots.push(cwd.join(".agent").join("skills"));
    }
    roots
}

/// Delete a user or project skill (or unlink a symlink/junction without touching its external target).
pub fn delete_skill(file_path: &Path, home: &Path, extra_cwds: &[PathBuf]) -> AppResult<()> {
    let is_skill_md =
        file_path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("SKILL.md"));

    // For folder skills (`<root>/<name>/SKILL.md`), the removable unit is `<root>/<name>`.
    // For single-file Claude commands (`<root>/.../cmd.md`), the removable unit is the `.md` file itself.
    let target = if is_skill_md {
        file_path
            .parent()
            .ok_or_else(|| AppError::Invalid(crate::tr!("chemin de skill invalide", "invalid skill path")))?
            .to_path_buf()
    } else {
        file_path.to_path_buf()
    };

    let parent = target
        .parent()
        .ok_or_else(|| AppError::Invalid(crate::tr!("chemin de skill invalide", "invalid skill path")))?;
    let canon_parent = std::fs::canonicalize(parent).map_err(|_| {
        AppError::NotFound(crate::tr!("dossier parent du skill introuvable", "skill parent folder not found"))
    })?;
    let target_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| AppError::Invalid(crate::tr!("nom de skill invalide", "invalid skill name")))?;
    if target_name.starts_with('.') {
        return Err(AppError::Invalid(crate::tr!(
            "les dossiers système ne peuvent pas être supprimés",
            "system folders cannot be deleted"
        )));
    }

    let roots: Vec<PathBuf> =
        mutable_skill_roots(home, extra_cwds).into_iter().filter_map(|r| std::fs::canonicalize(r).ok()).collect();

    let allowed = if is_skill_md {
        // Must be a direct child of an allowed mutable skill root (never nested inside `.system` or `builtin`).
        roots.contains(&canon_parent)
    } else {
        // Must be a `.md` file inside a `.claude/commands` root.
        let is_md = target.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md"));
        is_md
            && roots
                .iter()
                .any(|r| r.file_name().and_then(|n| n.to_str()) == Some("commands") && canon_parent.starts_with(r))
    };

    if !allowed {
        return Err(AppError::Invalid(crate::tr!(
            "ce skill ne peut pas être supprimé (hors des dossiers utilisateur/projet autorisés)",
            "this skill cannot be deleted (outside allowed user/project skill folders)"
        )));
    }

    let safe_target = canon_parent.join(target_name);
    if std::fs::symlink_metadata(&safe_target).is_err() {
        return Err(AppError::NotFound(crate::tr!("skill introuvable", "skill not found")));
    }

    if is_link(&safe_target) {
        // Unlink ONLY the symlink or Windows junction — NEVER recurse into external target files.
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
            let is_dir_link = std::fs::symlink_metadata(&safe_target)
                .map(|m| (m.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0)
                .unwrap_or(false);
            if is_dir_link {
                std::fs::remove_dir(&safe_target)?;
            } else {
                std::fs::remove_file(&safe_target)?;
            }
        }
        #[cfg(not(windows))]
        {
            std::fs::remove_file(&safe_target)?;
        }
    } else if is_skill_md {
        std::fs::remove_dir_all(&safe_target)?;
    } else {
        std::fs::remove_file(&safe_target)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_cli_args_for_all_three_agents() {
        // Claude stdio with env + project scope
        let claude_in = AddMcpServerInput {
            agent: AgentKind::ClaudeCode,
            name: "my-tool".into(),
            scope: ExtensionScope::Project,
            transport_kind: "stdio".into(),
            command: Some("npx".into()),
            args: vec!["-y".into(), "@org/mcp".into()],
            url: None,
            env: vec![KeyValuePair { key: "API_KEY".into(), value: "secret".into() }],
            headers: vec![],
            bearer_token_env_var: None,
            project_id: Some("p1".into()),
        };
        let args = build_add_mcp_args(&claude_in).unwrap();
        assert_eq!(
            args,
            vec![
                "mcp",
                "add",
                "-s",
                "project",
                "-t",
                "stdio",
                "-e",
                "API_KEY=secret",
                "my-tool",
                "--",
                "npx",
                "-y",
                "@org/mcp"
            ]
        );

        // Antigravity HTTP with header (flags MUST precede name)
        let agy_in = AddMcpServerInput {
            agent: AgentKind::Antigravity,
            name: "api".into(),
            scope: ExtensionScope::User,
            transport_kind: "http".into(),
            command: None,
            args: vec![],
            url: Some("https://example.com/mcp".into()),
            env: vec![],
            headers: vec![KeyValuePair { key: "Authorization".into(), value: "Bearer tok".into() }],
            bearer_token_env_var: None,
            project_id: None,
        };
        let agy_args = build_add_mcp_args(&agy_in).unwrap();
        assert_eq!(
            agy_args,
            vec!["mcp", "add", "-t", "http", "-H", "Authorization: Bearer tok", "api", "https://example.com/mcp"]
        );

        // Codex HTTP with bearer token env var
        let codex_in = AddMcpServerInput {
            agent: AgentKind::Codex,
            name: "remote".into(),
            scope: ExtensionScope::User,
            transport_kind: "http".into(),
            command: None,
            args: vec![],
            url: Some("https://api.example.com/mcp".into()),
            env: vec![],
            headers: vec![],
            bearer_token_env_var: Some("MY_TOKEN".into()),
            project_id: None,
        };
        let codex_args = build_add_mcp_args(&codex_in).unwrap();
        assert_eq!(
            codex_args,
            vec!["mcp", "add", "--url", "https://api.example.com/mcp", "--bearer-token-env-var", "MY_TOKEN", "remote"]
        );

        // Reserved name rejected
        let mut bad = claude_in.clone();
        bad.name = "neuron".into();
        assert!(build_add_mcp_args(&bad).is_err());
    }

    #[test]
    fn toggles_claude_project_mcp_preserving_unrelated_keys() {
        let tmp = std::env::temp_dir().join(format!("neuron-claude-toggle-{}", uuid::Uuid::new_v4()));
        let home = tmp.join("home");
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&repo).unwrap();

        let repo_key = repo.display().to_string().replace('\\', "/");
        std::fs::write(
            home.join(".claude.json"),
            json!({
                "userID": "keep-me",
                "projects": {
                    repo_key.clone(): {
                        "customField": 42,
                        "enabledMcpjsonServers": ["srv-a"]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        // Disable `.mcp.json` server `srv-a`
        toggle_claude_project_mcp(&home, &repo, "srv-a", ExtensionScope::Project, false).unwrap();
        let after_disable: Value =
            serde_json::from_str(&std::fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(after_disable["userID"], "keep-me");
        assert_eq!(after_disable["projects"][&repo_key]["customField"], 42);
        assert_eq!(after_disable["projects"][&repo_key]["disabledMcpjsonServers"], json!(["srv-a"]));
        assert_eq!(after_disable["projects"][&repo_key]["enabledMcpjsonServers"], json!([]));

        // Re-enable `srv-a`
        toggle_claude_project_mcp(&home, &repo, "srv-a", ExtensionScope::Project, true).unwrap();
        let after_enable: Value =
            serde_json::from_str(&std::fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(after_enable["projects"][&repo_key]["enabledMcpjsonServers"], json!(["srv-a"]));
        assert_eq!(after_enable["projects"][&repo_key]["disabledMcpjsonServers"], json!([]));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_claude_health_output_statuses() {
        assert_eq!(parse_claude_health_output("Status: ✓ Connected", true).0, McpHealthStatus::Ok);
        assert_eq!(parse_claude_health_output("Status: ⏸ Pending approval", true).0, McpHealthStatus::Pending);
        assert_eq!(parse_claude_health_output("Status: Disabled for this project", true).0, McpHealthStatus::Disabled);
        assert_eq!(parse_claude_health_output("Status: ✗ Failed to connect", false).0, McpHealthStatus::Error);
    }

    #[test]
    fn creates_and_deletes_skill_and_unlinks_junction_safely() {
        let tmp = std::env::temp_dir().join(format!("neuron-skill-crud-{}", uuid::Uuid::new_v4()));
        let home = tmp.join("home");
        std::fs::create_dir_all(&home).unwrap();

        // Create user skill
        let created = create_skill(
            &CreateSkillInput {
                target: SkillTarget::Shared,
                scope: ExtensionScope::User,
                name: "my-helper".into(),
                description: "Use when testing skill creation.".into(),
                body: "# My Helper\n\nStep 1".into(),
                project_id: None,
            },
            &home,
            None,
        )
        .unwrap();
        let created_path = PathBuf::from(&created);
        assert!(created_path.is_file());

        // Duplicate name rejected
        assert!(
            create_skill(
                &CreateSkillInput {
                    target: SkillTarget::Shared,
                    scope: ExtensionScope::User,
                    name: "my-helper".into(),
                    description: "Dup".into(),
                    body: "".into(),
                    project_id: None,
                },
                &home,
                None,
            )
            .is_err()
        );

        // Delete normal skill
        delete_skill(&created_path, &home, &[]).unwrap();
        assert!(!created_path.parent().unwrap().exists());

        // Refuses deleting builtin skill
        let builtin = home.join(".gemini").join("antigravity-cli").join("builtin").join("skills").join("core");
        std::fs::create_dir_all(&builtin).unwrap();
        std::fs::write(builtin.join("SKILL.md"), "---\nname: core\n---\n").unwrap();
        assert!(delete_skill(&builtin.join("SKILL.md"), &home, &[]).is_err());

        // Unlinking a junction/symlink must preserve external target files!
        let external = tmp.join("external-target");
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(external.join("SKILL.md"), "---\nname: ext\n---\nKeep me").unwrap();
        let link_dir = home.join(".agents").join("skills").join("ext-link");
        #[cfg(windows)]
        let linked = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link_dir)
            .arg(&external)
            .status()
            .is_ok_and(|s| s.success());
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&external, &link_dir).is_ok();
        if linked {
            delete_skill(&link_dir.join("SKILL.md"), &home, &[]).unwrap();
            assert!(!link_dir.exists());
            assert!(external.join("SKILL.md").is_file()); // Target untouched!
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
