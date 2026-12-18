//! Installed plugins of Claude Code, Codex and Antigravity.
//!
//! The list (id, version, scope, enabled) comes from each CLI's own `plugin list --json` — the only reliable source
//! for synced / built-in / project-scoped plugins. Each entry is then enriched from disk without running anything:
//! plugin manifest, marketplace manifest, Claude's local catalog cache (component inventory + context cost) and a
//! scan of the plugin folder. Results are cached briefly because the chat header asks for them on every chat switch.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::agents::events::AgentKind;
use crate::agents::process::command;
use crate::error::{AppError, AppResult};

use super::ExtensionScope;

const LIST_TIMEOUT: Duration = Duration::from_secs(20);
const MUTATION_TIMEOUT: Duration = Duration::from_secs(180);
const CACHE_TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PluginComponents {
    pub skills: u32,
    pub commands: u32,
    pub agents: u32,
    pub mcp_servers: u32,
    /// Connectors / apps (Codex `.app.json`).
    pub apps: u32,
    pub lsp_servers: u32,
    pub hooks: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PluginEntry {
    pub agent: AgentKind,
    /// CLI identifier (`name@marketplace` for Claude / Codex, bare name for Antigravity).
    pub id: String,
    pub name: String,
    pub display_name: Option<String>,
    pub description: String,
    pub marketplace: Option<String>,
    pub version: Option<String>,
    /// `User`, `Project`, `Local` or `Builtin` (shipped with the CLI).
    pub scope: ExtensionScope,
    /// Installed from the user's Claude account / organization (`synced` scope).
    pub synced: bool,
    pub enabled: Option<bool>,
    pub category: Option<String>,
    pub author: Option<String>,
    pub homepage: Option<String>,
    pub components: PluginComponents,
    /// Tokens added to every session while enabled (Claude catalog estimate).
    pub context_tokens: Option<u32>,
    pub install_path: Option<String>,
    pub can_toggle: bool,
    pub can_uninstall: bool,
}

/// Raw row from a CLI listing, before enrichment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ListedPlugin {
    pub id: String,
    pub name: String,
    pub marketplace: Option<String>,
    pub version: Option<String>,
    pub scope: String,
    pub enabled: Option<bool>,
    pub install_path: Option<PathBuf>,
    pub display_name: Option<String>,
    pub summary: Option<String>,
    pub category: Option<String>,
}

type CacheKey = (AgentKind, String);
type CacheMap = HashMap<CacheKey, (Instant, Vec<ListedPlugin>)>;
static CACHE: Mutex<Option<CacheMap>> = Mutex::new(None);

/// Drop cached plugin listings (after an install, uninstall or toggle).
pub fn invalidate(agent: Option<AgentKind>) {
    let Ok(mut guard) = CACHE.lock() else { return };
    if let Some(map) = guard.as_mut() {
        map.retain(|(a, _), _| agent.is_some_and(|want| want != *a));
    }
}

fn cli_binary(agent: AgentKind) -> Option<String> {
    match agent {
        AgentKind::ClaudeCode => Some(std::env::var("NEURON_CLAUDE_BIN").unwrap_or_else(|_| "claude".into())),
        AgentKind::Codex => Some(std::env::var("NEURON_CODEX_BIN").unwrap_or_else(|_| "codex".into())),
        AgentKind::Antigravity => Some(crate::agents::antigravity::quota::binary()),
        AgentKind::Generic => None,
    }
}

fn run_dir(cwd: Option<&Path>) -> PathBuf {
    cwd.filter(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir)
}

/// Installed plugins of `agent`, enriched from disk. Never fails: a missing CLI yields an empty list, other problems
/// a warning.
///
/// Codex's `codex plugin list --json` refreshes remote marketplaces over the network even without `--available`
/// (often 60–120 s), so installed Codex plugins are read directly from `~/.codex/plugins/cache/` + `config.toml`.
pub async fn list(agent: AgentKind, home: &Path, cwd: Option<&Path>) -> (Vec<PluginEntry>, Option<String>) {
    if agent == AgentKind::Codex {
        let home = home.to_path_buf();
        let entries = tokio::task::spawn_blocking(move || {
            let listed = codex_plugins_from_disk(&codex_home(&home));
            enrich_all(AgentKind::Codex, &home, listed)
        })
        .await
        .unwrap_or_else(|_| Vec::new());
        return (entries, None);
    }
    let (listed, warning) = listed(agent, cwd).await;
    let home = home.to_path_buf();
    let entries =
        tokio::task::spawn_blocking(move || enrich_all(agent, &home, listed)).await.unwrap_or_else(|_| Vec::new());
    (entries, warning)
}

async fn listed(agent: AgentKind, cwd: Option<&Path>) -> (Vec<ListedPlugin>, Option<String>) {
    let dir = run_dir(cwd);
    let key = (agent, dir.display().to_string());
    if let Ok(guard) = CACHE.lock()
        && let Some((at, list)) = guard.as_ref().and_then(|m| m.get(&key))
        && at.elapsed() < CACHE_TTL
    {
        return (list.clone(), None);
    }
    let Some(binary) = cli_binary(agent) else { return (Vec::new(), None) };
    let args = vec!["plugin".to_string(), "list".to_string(), "--json".to_string()];
    let child =
        command(&binary, &args, &dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).output();
    let output = match tokio::time::timeout(LIST_TIMEOUT, child).await {
        Ok(Ok(out)) => out,
        // CLI not installed, or failed to spawn: nothing to show.
        Ok(Err(_)) => return (Vec::new(), None),
        Err(_) => {
            return (
                Vec::new(),
                Some(crate::tr!(
                    "{binary} n'a pas répondu à temps lors de la lecture des plugins",
                    "{binary} timed out while listing plugins"
                )),
            );
        }
    };
    if !output.status.success() {
        // Older CLIs without a `plugin` subcommand.
        return (Vec::new(), None);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed = match agent {
        AgentKind::ClaudeCode => parse_claude_list(&stdout),
        AgentKind::Codex => parse_codex_list(&stdout),
        AgentKind::Antigravity => parse_agy_list(&stdout),
        AgentKind::Generic => Ok(Vec::new()),
    };
    match parsed {
        Ok(list) => {
            if let Ok(mut guard) = CACHE.lock() {
                guard.get_or_insert_with(HashMap::new).insert(key, (Instant::now(), list.clone()));
            }
            (list, None)
        }
        Err(err) => (Vec::new(), Some(format!("{binary} plugin list: {err}"))),
    }
}

// ---- CLI output parsing (pure, unit-tested) -----------------------------------------------------------

fn str_field(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "unknown")
        .map(str::to_string)
}

fn installed_array(raw: &str) -> Result<Vec<Value>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let val: Value = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
    let items = match val {
        Value::Array(items) => items,
        Value::Object(mut map) => match map.remove("installed").or_else(|| map.remove("plugins")) {
            Some(Value::Array(items)) => items,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    Ok(items)
}

fn split_id(id: &str) -> (String, Option<String>) {
    match id.rsplit_once('@') {
        Some((name, mp)) if !name.is_empty() && !mp.is_empty() => (name.to_string(), Some(mp.to_string())),
        _ => (id.to_string(), None),
    }
}

pub(crate) fn parse_claude_list(raw: &str) -> Result<Vec<ListedPlugin>, String> {
    let mut out = Vec::new();
    for item in installed_array(raw)? {
        let Some(id) = str_field(&item, &["id", "pluginId"]) else { continue };
        let (name, marketplace) = split_id(&id);
        out.push(ListedPlugin {
            name,
            marketplace,
            version: str_field(&item, &["version"]),
            scope: str_field(&item, &["scope"]).unwrap_or_else(|| "user".into()),
            enabled: item.get("enabled").and_then(Value::as_bool),
            install_path: str_field(&item, &["installPath"]).map(PathBuf::from),
            display_name: str_field(&item, &["displayName"]),
            summary: str_field(&item, &["summary", "description"]),
            category: str_field(&item, &["category"]),
            id,
        });
    }
    Ok(out)
}

pub(crate) fn parse_codex_list(raw: &str) -> Result<Vec<ListedPlugin>, String> {
    let mut out = Vec::new();
    for item in installed_array(raw)? {
        if item.get("installed").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let Some(id) = str_field(&item, &["pluginId", "id"]) else { continue };
        let (fallback_name, fallback_mp) = split_id(&id);
        out.push(ListedPlugin {
            name: str_field(&item, &["name"]).unwrap_or(fallback_name),
            marketplace: str_field(&item, &["marketplaceName"]).or(fallback_mp),
            version: str_field(&item, &["version"]),
            scope: "user".into(),
            enabled: item.get("enabled").and_then(Value::as_bool),
            install_path: None,
            display_name: None,
            summary: None,
            category: None,
            id,
        });
    }
    Ok(out)
}

pub(crate) fn parse_agy_list(raw: &str) -> Result<Vec<ListedPlugin>, String> {
    let mut out = Vec::new();
    for item in installed_array(raw)? {
        let Some(name) = str_field(&item, &["name", "id"]) else { continue };
        out.push(ListedPlugin {
            id: name.clone(),
            marketplace: str_field(&item, &["marketplace", "marketplaceName"]),
            version: str_field(&item, &["version"]),
            scope: str_field(&item, &["scope"]).unwrap_or_else(|| "user".into()),
            enabled: item.get("enabled").and_then(Value::as_bool),
            install_path: str_field(&item, &["path", "installPath", "dir", "directory"]).map(PathBuf::from),
            display_name: str_field(&item, &["displayName"]),
            summary: str_field(&item, &["description", "summary"]),
            category: None,
            name,
        });
    }
    Ok(out)
}

// ---- Enrichment from disk -----------------------------------------------------------------------------

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn codex_home(home: &Path) -> PathBuf {
    std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex"))
}

/// Parses `[plugins."<id>"]` / `[plugins.<id>]` `enabled = true|false` overrides from Codex `config.toml`.
fn codex_config_plugin_enabled(codex_dir: &Path) -> HashMap<String, bool> {
    let mut map = HashMap::new();
    let Ok(raw) = std::fs::read_to_string(codex_dir.join("config.toml")) else {
        return map;
    };
    let mut current_id: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(header) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let header = header.trim();
            current_id = header
                .strip_prefix("plugins.")
                .map(|rest| rest.trim().trim_matches('"').trim_matches('\'').to_string())
                .filter(|id| !id.is_empty() && !id.contains('.'));
            continue;
        }
        if let Some(id) = current_id.as_ref()
            && let Some((k, v)) = trimmed.split_once('=')
            && k.trim() == "enabled"
        {
            match v.trim() {
                "true" => {
                    map.insert(id.clone(), true);
                }
                "false" => {
                    map.insert(id.clone(), false);
                }
                _ => {}
            }
        }
    }
    map
}

/// Lists installed Codex plugins directly from `<codex_home>/plugins/cache/<marketplace>/<name>/<version>/`.
/// Avoids spawning `codex plugin list --json`, which syncs remote marketplaces over the network and times out.
pub(crate) fn codex_plugins_from_disk(codex_dir: &Path) -> Vec<ListedPlugin> {
    let cache_root = codex_dir.join("plugins").join("cache");
    if !cache_root.is_dir() {
        return Vec::new();
    }
    let enabled_overrides = codex_config_plugin_enabled(codex_dir);
    let visible_dirs = |dir: &Path| -> Vec<(String, PathBuf)> {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut out: Vec<(String, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if !p.is_dir() {
                    return None;
                }
                let name = e.file_name().to_str()?.to_string();
                (!name.starts_with('.')).then_some((name, p))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };

    let mut out = Vec::new();
    for (mp, mp_dir) in visible_dirs(&cache_root) {
        for (name, plugin_dir) in visible_dirs(&mp_dir) {
            let Some((version, version_dir)) = visible_dirs(&plugin_dir).pop() else {
                continue;
            };
            let id = format!("{name}@{mp}");
            let enabled = enabled_overrides.get(&id).copied().unwrap_or(true);
            out.push(ListedPlugin {
                id,
                name,
                marketplace: Some(mp.clone()),
                version: Some(version),
                scope: "user".into(),
                enabled: Some(enabled),
                install_path: Some(version_dir),
                display_name: None,
                summary: None,
                category: None,
            });
        }
    }
    out
}

/// `~/.codex/plugins/cache/<marketplace>/<name>/<version>`, or the newest version folder present.
fn codex_install_path(home: &Path, p: &ListedPlugin) -> Option<PathBuf> {
    let base = codex_home(home).join("plugins").join("cache").join(p.marketplace.as_deref()?).join(&p.name);
    if let Some(v) = &p.version
        && base.join(v).is_dir()
    {
        return Some(base.join(v));
    }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&base)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.starts_with('.')))
        .collect();
    dirs.sort();
    dirs.pop()
}

/// Claude marketplace manifests (`known_marketplaces.json` → `<installLocation>/.claude-plugin/marketplace.json`),
/// indexed by marketplace name then plugin name.
fn claude_marketplace_entries(home: &Path) -> HashMap<String, HashMap<String, Value>> {
    let mut out = HashMap::new();
    let Some(Value::Object(known)) = read_json(&home.join(".claude").join("plugins").join("known_marketplaces.json"))
    else {
        return out;
    };
    for (mp, info) in known {
        let Some(loc) = info.get("installLocation").and_then(Value::as_str) else { continue };
        let Some(manifest) = read_json(&Path::new(loc).join(".claude-plugin").join("marketplace.json")) else {
            continue;
        };
        let mut by_name = HashMap::new();
        if let Some(plugins) = manifest.get("plugins").and_then(Value::as_array) {
            for p in plugins {
                if let Some(name) = p.get("name").and_then(Value::as_str) {
                    by_name.insert(name.to_string(), p.clone());
                }
            }
        }
        out.insert(mp, by_name);
    }
    out
}

/// Claude's local catalog cache: `plugins["name@marketplace"]` → components + per-model token cost.
fn claude_catalog_cache(home: &Path) -> HashMap<String, Value> {
    let Some(mut root) = read_json(&home.join(".claude").join("plugins").join("plugin-catalog-cache.json")) else {
        return HashMap::new();
    };
    match root.get_mut("catalog").and_then(|c| c.get_mut("plugins")).map(Value::take) {
        Some(Value::Object(map)) => map.into_iter().collect(),
        _ => HashMap::new(),
    }
}

fn count_dirs_with(dir: &Path, file: &str) -> u32 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries.flatten().filter(|e| e.path().join(file).is_file()).count() as u32
}

fn count_md_files(dir: &Path, depth: usize) -> u32 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut n = 0;
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.starts_with('.')) {
                n += count_md_files(&p, depth - 1);
            }
        } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("md")) {
            n += 1;
        }
    }
    n
}

fn object_len(v: Option<&Value>) -> u32 {
    v.and_then(Value::as_object).map(|m| m.len() as u32).unwrap_or(0)
}

/// Folder holding the plugin's skills (`skills/`, or the path declared by a Codex manifest).
/// Manifest paths escaping `install` (or absolute paths) are ignored.
pub(crate) fn skills_dir(install: &Path, manifest: Option<&Value>) -> PathBuf {
    let default = install.join("skills");
    let Some(install_canon) = std::fs::canonicalize(install).ok() else {
        return default;
    };
    manifest
        .and_then(|m| m.get("skills"))
        .and_then(Value::as_str)
        .map(|rel| rel.trim_start_matches("./"))
        .filter(|rel| !Path::new(rel).is_absolute())
        .map(|rel| install.join(rel))
        .filter(|p| p.is_dir())
        .filter(|p| std::fs::canonicalize(p).is_ok_and(|c| c.starts_with(&install_canon)))
        .unwrap_or(default)
}

pub(crate) fn plugin_manifest(install: &Path) -> Option<Value> {
    [".claude-plugin", ".codex-plugin", ".antigravity-plugin", ".gemini-plugin", ""].iter().find_map(|sub| {
        let p = if sub.is_empty() { install.join("plugin.json") } else { install.join(sub).join("plugin.json") };
        read_json(&p)
    })
}

fn scan_components(install: &Path, manifest: Option<&Value>) -> PluginComponents {
    let mcp = read_json(&install.join(".mcp.json")).or_else(|| read_json(&install.join("mcp_config.json")));
    PluginComponents {
        skills: count_dirs_with(&skills_dir(install, manifest), "SKILL.md"),
        commands: count_md_files(&install.join("commands"), 3),
        agents: count_md_files(&install.join("agents"), 1),
        mcp_servers: object_len(mcp.as_ref().and_then(|m| m.get("mcpServers")).or(mcp.as_ref())),
        apps: object_len(read_json(&install.join(".app.json")).as_ref().and_then(|a| a.get("apps"))),
        lsp_servers: object_len(read_json(&install.join(".lsp.json")).as_ref()),
        hooks: install.join("hooks").join("hooks.json").is_file() || install.join("hooks.json").is_file(),
    }
}

/// Inventory declared by a catalog / marketplace entry (`components` arrays or inline server maps).
fn declared_components(catalog: Option<&Value>, mp_entry: Option<&Value>) -> PluginComponents {
    let arr = |key: &str| {
        catalog
            .and_then(|c| c.get("components"))
            .and_then(|c| c.get(key))
            .and_then(Value::as_array)
            .map(|a| a.len() as u32)
            .unwrap_or(0)
    };
    PluginComponents {
        skills: arr("skills"),
        commands: arr("commands"),
        agents: arr("agents"),
        mcp_servers: arr("mcpServers").max(object_len(mp_entry.and_then(|e| e.get("mcpServers")))),
        apps: 0,
        lsp_servers: arr("lspServers").max(object_len(mp_entry.and_then(|e| e.get("lspServers")))),
        hooks: arr("hooks") > 0 || mp_entry.is_some_and(|e| e.get("hooks").is_some()),
    }
}

fn merge(a: PluginComponents, b: PluginComponents) -> PluginComponents {
    PluginComponents {
        skills: a.skills.max(b.skills),
        commands: a.commands.max(b.commands),
        agents: a.agents.max(b.agents),
        mcp_servers: a.mcp_servers.max(b.mcp_servers),
        apps: a.apps.max(b.apps),
        lsp_servers: a.lsp_servers.max(b.lsp_servers),
        hooks: a.hooks || b.hooks,
    }
}

fn author_name(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Object(o) => o.get("name").and_then(Value::as_str).map(str::to_string),
        _ => None,
    }
    .filter(|s| !s.trim().is_empty())
}

fn scope_of(raw: &str, id: &str) -> (ExtensionScope, bool) {
    if id.ends_with("@builtin") || raw == "builtin" {
        return (ExtensionScope::Builtin, false);
    }
    match raw {
        "project" => (ExtensionScope::Project, false),
        "local" => (ExtensionScope::Local, false),
        "synced" => (ExtensionScope::User, true),
        _ => (ExtensionScope::User, false),
    }
}

fn enrich_all(agent: AgentKind, home: &Path, listed: Vec<ListedPlugin>) -> Vec<PluginEntry> {
    let (marketplaces, catalog) = if agent == AgentKind::ClaudeCode && !listed.is_empty() {
        (claude_marketplace_entries(home), claude_catalog_cache(home))
    } else {
        (HashMap::new(), HashMap::new())
    };
    let mut out: Vec<PluginEntry> = listed
        .into_iter()
        .map(|p| {
            let install = match agent {
                AgentKind::Codex => {
                    p.install_path.clone().filter(|d| d.is_dir()).or_else(|| codex_install_path(home, &p))
                }
                _ => p.install_path.clone().filter(|d| d.is_dir()),
            };
            let manifest = install.as_deref().and_then(plugin_manifest);
            let mp_entry = p.marketplace.as_deref().and_then(|mp| marketplaces.get(mp)).and_then(|m| m.get(&p.name));
            let cat = catalog.get(&p.id);
            let cat_entry = cat.and_then(|c| c.get("marketplace_entry"));
            let interface = manifest.as_ref().and_then(|m| m.get("interface"));

            let disk = install.as_deref().map(|d| scan_components(d, manifest.as_ref())).unwrap_or_default();
            let components = merge(disk, declared_components(cat, mp_entry.or(cat_entry)));

            let description = [
                interface.and_then(|i| i.get("shortDescription")),
                manifest.as_ref().and_then(|m| m.get("description")),
                mp_entry.and_then(|e| e.get("description")),
                cat_entry.and_then(|e| e.get("description")),
            ]
            .into_iter()
            .flatten()
            .find_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
            .or(p.summary.clone())
            .unwrap_or_default();

            let display_name = p
                .display_name
                .clone()
                .or_else(|| interface.and_then(|i| i.get("displayName")).and_then(Value::as_str).map(str::to_string));
            let category = p.category.clone().or_else(|| {
                [interface, mp_entry, cat_entry]
                    .into_iter()
                    .flatten()
                    .find_map(|v| v.get("category").and_then(Value::as_str).map(str::to_string))
            });
            let author = [manifest.as_ref(), mp_entry, cat_entry]
                .into_iter()
                .flatten()
                .find_map(|v| author_name(v.get("author")));
            let homepage = [manifest.as_ref(), mp_entry]
                .into_iter()
                .flatten()
                .find_map(|v| v.get("homepage").or_else(|| v.get("repository")).and_then(Value::as_str))
                .map(str::to_string);
            // First model listed by the catalog = the default one; `always_on` = cost paid by every session.
            let context_tokens = cat
                .and_then(|c| c.get("tokens"))
                .and_then(Value::as_object)
                .and_then(|t| t.values().next())
                .and_then(|t| t.get("always_on"))
                .and_then(Value::as_u64)
                .map(|n| n.min(u64::from(u32::MAX)) as u32);

            let (scope, synced) = scope_of(&p.scope, &p.id);
            let can_toggle = match agent {
                AgentKind::ClaudeCode => !synced,
                AgentKind::Antigravity => true,
                _ => false,
            };
            let can_uninstall = scope != ExtensionScope::Builtin && !synced;

            PluginEntry {
                agent,
                version: p.version.clone().or_else(|| {
                    manifest.as_ref().and_then(|m| m.get("version")).and_then(Value::as_str).map(str::to_string)
                }),
                id: p.id,
                name: p.name,
                display_name,
                description,
                marketplace: p.marketplace,
                scope,
                synced,
                enabled: p.enabled,
                category,
                author,
                homepage,
                components,
                context_tokens,
                install_path: install.map(|d| d.display().to_string()),
                can_toggle,
                can_uninstall,
            }
        })
        .collect();
    out.sort_by(|a, b| a.scope.cmp(&b.scope).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// Plugin folders whose skills / commands Neuron may read (preview, open folder).
pub(crate) fn plugin_roots(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".claude").join("plugins").join("cache"),
        home.join(".claude").join("plugins").join("synced"),
        home.join(".claude").join("plugins").join("marketplaces"),
        codex_home(home).join("plugins").join("cache"),
        home.join(".gemini").join("antigravity-cli").join("plugins"),
        home.join(".gemini").join("config").join("plugins"),
    ]
}

// ---- Mutations (official CLI subcommands only) --------------------------------------------------------

fn validate_plugin_id(raw: &str) -> AppResult<String> {
    let id = raw.trim();
    if id.is_empty()
        || id.len() > 200
        || id.starts_with('-')
        || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | ':' | '/'))
    {
        return Err(AppError::Invalid(crate::tr!("identifiant de plugin invalide", "invalid plugin id")));
    }
    Ok(id.to_string())
}

fn scope_arg(scope: ExtensionScope) -> Option<&'static str> {
    match scope {
        ExtensionScope::User => Some("user"),
        ExtensionScope::Project => Some("project"),
        ExtensionScope::Local => Some("local"),
        _ => None,
    }
}

/// Arguments for enabling / disabling a plugin (pure, unit-tested).
pub(crate) fn build_toggle_args(
    agent: AgentKind,
    id: &str,
    scope: ExtensionScope,
    enabled: bool,
) -> AppResult<Vec<String>> {
    let id = validate_plugin_id(id)?;
    let verb = if enabled { "enable" } else { "disable" };
    match agent {
        AgentKind::ClaudeCode => {
            let mut args = vec!["plugin".into(), verb.into(), id];
            if let Some(s) = scope_arg(scope) {
                args.extend(["--scope".into(), s.into()]);
            }
            Ok(args)
        }
        AgentKind::Antigravity => Ok(vec!["plugin".into(), verb.into(), id]),
        _ => Err(AppError::Invalid(crate::tr!(
            "ce CLI ne permet pas d'activer ou de désactiver un plugin",
            "this CLI cannot enable or disable plugins"
        ))),
    }
}

/// Arguments for uninstalling a plugin (pure, unit-tested).
pub(crate) fn build_uninstall_args(agent: AgentKind, id: &str, scope: ExtensionScope) -> AppResult<Vec<String>> {
    let id = validate_plugin_id(id)?;
    match agent {
        AgentKind::ClaudeCode => {
            let mut args = vec!["plugin".into(), "uninstall".into(), id];
            if let Some(s) = scope_arg(scope) {
                args.extend(["--scope".into(), s.into()]);
            }
            Ok(args)
        }
        AgentKind::Codex => Ok(vec!["plugin".into(), "remove".into(), id]),
        AgentKind::Antigravity => Ok(vec!["plugin".into(), "uninstall".into(), id]),
        AgentKind::Generic => Err(AppError::Invalid(crate::tr!(
            "non pris en charge pour les CLI génériques",
            "not supported for generic CLIs"
        ))),
    }
}

async fn run_mutation(agent: AgentKind, args: Vec<String>, cwd: Option<&Path>) -> AppResult<()> {
    let binary = cli_binary(agent).ok_or_else(|| {
        AppError::Invalid(crate::tr!("non pris en charge pour les CLI génériques", "not supported for generic CLIs"))
    })?;
    let result = super::manage::run_cli_checked(&binary, &args, &run_dir(cwd), MUTATION_TIMEOUT).await;
    invalidate(Some(agent));
    crate::agents::slash::invalidate(Some(agent), None);
    result.map(|_| ())
}

pub async fn set_enabled(
    agent: AgentKind,
    id: &str,
    scope: ExtensionScope,
    enabled: bool,
    cwd: Option<&Path>,
) -> AppResult<()> {
    run_mutation(agent, build_toggle_args(agent, id, scope, enabled)?, cwd).await
}

pub async fn uninstall(agent: AgentKind, id: &str, scope: ExtensionScope, cwd: Option<&Path>) -> AppResult<()> {
    run_mutation(agent, build_uninstall_args(agent, id, scope)?, cwd).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE_LIST: &str = r#"{
      "installed": [
        { "id": "demo-skills@demo-mp", "version": "1.1.0", "scope": "user", "enabled": true,
          "installPath": "/nowhere/demo", "projectEnabled": false },
        { "id": "design@synced", "version": "1.2.0", "scope": "synced", "enabled": true },
        { "id": "cc-plugin-verbs@builtin", "version": "unknown", "scope": "user", "enabled": false,
          "displayName": "Spinner verbs", "summary": "Fun verbs", "category": "background" }
      ]
    }"#;

    #[test]
    fn parses_claude_listing() {
        let list = parse_claude_list(CLAUDE_LIST).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].name, "demo-skills");
        assert_eq!(list[0].marketplace.as_deref(), Some("demo-mp"));
        assert_eq!(list[0].install_path, Some(PathBuf::from("/nowhere/demo")));
        assert_eq!(list[2].version, None, "`unknown` is dropped");
        assert_eq!(list[2].display_name.as_deref(), Some("Spinner verbs"));
        assert_eq!(scope_of(&list[1].scope, &list[1].id), (ExtensionScope::User, true));
        assert_eq!(scope_of(&list[2].scope, &list[2].id), (ExtensionScope::Builtin, false));
    }

    #[test]
    fn parses_codex_and_agy_listings() {
        let codex = r#"{"installed":[{"pluginId":"visualize@openai-curated","name":"visualize",
            "marketplaceName":"openai-curated","version":"1.0.89","installed":true,"enabled":true}],
            "available":[{"pluginId":"x@y","installed":false}]}"#;
        let list = parse_codex_list(codex).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "visualize@openai-curated");
        assert_eq!(list[0].marketplace.as_deref(), Some("openai-curated"));

        assert!(parse_agy_list("[]").unwrap().is_empty());
        let agy = parse_agy_list(r#"[{"name":"helper","version":"0.2","enabled":false}]"#).unwrap();
        assert_eq!(agy[0].id, "helper");
        assert_eq!(agy[0].enabled, Some(false));
        assert!(parse_claude_list("not json").is_err());
    }

    #[test]
    fn enriches_from_plugin_folder() {
        let tmp = std::env::temp_dir().join(format!("neuron-plugins-{}", uuid::Uuid::new_v4()));
        let install = tmp.join("demo");
        std::fs::create_dir_all(install.join(".claude-plugin")).unwrap();
        std::fs::write(
            install.join(".claude-plugin").join("plugin.json"),
            r#"{"name":"demo-skills","description":"Demo plugin","author":{"name":"Me"},"homepage":"https://example.com"}"#,
        )
        .unwrap();
        for s in ["one", "two"] {
            std::fs::create_dir_all(install.join("skills").join(s)).unwrap();
            std::fs::write(install.join("skills").join(s).join("SKILL.md"), "---\nname: x\n---\n").unwrap();
        }
        std::fs::create_dir_all(install.join("commands")).unwrap();
        std::fs::write(install.join("commands").join("go.md"), "go").unwrap();
        std::fs::write(install.join(".mcp.json"), r#"{"mcpServers":{"a":{},"b":{}}}"#).unwrap();
        std::fs::create_dir_all(install.join("hooks")).unwrap();
        std::fs::write(install.join("hooks").join("hooks.json"), "{}").unwrap();

        let listed = vec![ListedPlugin {
            id: "demo-skills@demo-mp".into(),
            name: "demo-skills".into(),
            marketplace: Some("demo-mp".into()),
            version: Some("1.0.0".into()),
            scope: "user".into(),
            enabled: Some(true),
            install_path: Some(install.clone()),
            ..Default::default()
        }];
        let home = tmp.join("home");
        let out = enrich_all(AgentKind::ClaudeCode, &home, listed);
        let p = &out[0];
        assert_eq!(p.description, "Demo plugin");
        assert_eq!(p.author.as_deref(), Some("Me"));
        assert_eq!(p.components.skills, 2);
        assert_eq!(p.components.commands, 1);
        assert_eq!(p.components.mcp_servers, 2);
        assert!(p.components.hooks);
        assert!(p.can_toggle && p.can_uninstall);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn builds_mutation_args() {
        assert_eq!(
            build_toggle_args(AgentKind::ClaudeCode, "demo@mp", ExtensionScope::Project, false).unwrap(),
            vec!["plugin", "disable", "demo@mp", "--scope", "project"]
        );
        assert_eq!(
            build_uninstall_args(AgentKind::Codex, "visualize@openai", ExtensionScope::User).unwrap(),
            vec!["plugin", "remove", "visualize@openai"]
        );
        assert!(build_toggle_args(AgentKind::Codex, "a@b", ExtensionScope::User, true).is_err());
        assert!(build_uninstall_args(AgentKind::ClaudeCode, "--evil", ExtensionScope::User).is_err());
        assert!(build_uninstall_args(AgentKind::ClaudeCode, "a b", ExtensionScope::User).is_err());
    }

    #[test]
    fn scans_codex_plugins_from_disk_and_respects_config_enabled() {
        let tmp = std::env::temp_dir().join(format!("neuron-codex-disk-{}", uuid::Uuid::new_v4().simple()));
        let codex = tmp.join(".codex");
        let v1 = codex.join("plugins").join("cache").join("openai-curated-remote").join("visualize").join("1.0.89");
        let v_old = codex.join("plugins").join("cache").join("openai-curated-remote").join("visualize").join("1.0.10");
        let disabled =
            codex.join("plugins").join("cache").join("openai-curated-remote").join("work-pets").join("0.1.6");
        std::fs::create_dir_all(v1.join(".codex-plugin")).unwrap();
        std::fs::create_dir_all(&v_old).unwrap();
        std::fs::create_dir_all(disabled.join(".codex-plugin")).unwrap();
        std::fs::write(
            v1.join(".codex-plugin").join("plugin.json"),
            r#"{"name":"visualize","version":"1.0.89","description":"Charts","interface":{"displayName":"Visualize","shortDescription":"Create interactive visuals"}}"#,
        )
        .unwrap();
        std::fs::write(codex.join("config.toml"), "[plugins.\"work-pets@openai-curated-remote\"]\nenabled = false\n")
            .unwrap();

        let listed = codex_plugins_from_disk(&codex);
        assert_eq!(listed.len(), 2);
        let vis = listed.iter().find(|p| p.name == "visualize").unwrap();
        assert_eq!(vis.id, "visualize@openai-curated-remote");
        assert_eq!(vis.version.as_deref(), Some("1.0.89"));
        assert_eq!(vis.enabled, Some(true));
        let pets = listed.iter().find(|p| p.name == "work-pets").unwrap();
        assert_eq!(pets.enabled, Some(false));

        let enriched = enrich_all(AgentKind::Codex, &tmp, listed);
        let vis_entry = enriched.iter().find(|p| p.name == "visualize").unwrap();
        assert_eq!(vis_entry.display_name.as_deref(), Some("Visualize"));
        assert_eq!(vis_entry.description, "Create interactive visuals");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
