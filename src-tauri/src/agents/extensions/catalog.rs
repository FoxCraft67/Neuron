//! Plugin store: catalogs of the marketplaces configured in each CLI, and installation through the official CLI.
//!
//! - Catalogs come from `claude plugin list --available --json` (≈ 4 400 entries),
//!   `codex plugin list --available --json` (≈ 20 000 entries, 9 MB, no descriptions), and Antigravity's cached
//!   marketplaces under `~/.gemini/antigravity-cli/cache/marketplaces/*/marketplace.json` (official + partners).
//!   Neuron makes no network call itself — the CLIs refresh their marketplaces.
//! - The full lists stay in Rust (memory cache 10 min + `<data_dir>/plugin-catalog-<agent>.json`, used when the CLI
//!   fails): the front only ever receives one filtered, sorted page (`search`).
//! - Claude entries are enriched from `~/.claude/plugins/plugin-catalog-cache.json` (components, context cost).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::agents::events::AgentKind;
use crate::agents::process::command;
use crate::error::{AppError, AppResult};

use super::ExtensionScope;
use super::plugins::{self, PluginComponents};

/// `codex plugin list --available` refreshes its marketplaces first: well over a minute on a cold cache.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(300);
/// Wait budget on a *newly launched* cold fetch when nothing is cached yet:
/// Claude finishes in ~2 s; Codex takes 1–2 min so searches must never stall on it.
const COLD_CLAUDE_WAIT: Duration = Duration::from_secs(4);
const COLD_CODEX_WAIT: Duration = Duration::from_millis(400);
/// Wait budget when a background fetch is already in progress (keeps search typing instant).
const PENDING_PEEK_WAIT: Duration = Duration::from_millis(10);
const CATALOG_TTL: Duration = Duration::from_secs(10 * 60);
const MUTATION_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_PAGE: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CatalogPlugin {
    pub agent: AgentKind,
    /// `name@marketplace`, passed as is to the CLI's install command.
    pub id: String,
    pub name: String,
    pub description: String,
    pub marketplace: String,
    pub version: Option<String>,
    #[ts(type = "number | null")]
    pub install_count: Option<u64>,
    pub category: Option<String>,
    pub author: Option<String>,
    /// Web page of the plugin's source (GitHub repo…), when known.
    pub source_url: Option<String>,
    /// Inventory known before installing (Claude catalog cache only).
    pub components: Option<PluginComponents>,
    /// Tokens added to every session while enabled (Claude catalog estimate).
    pub context_tokens: Option<u32>,
    /// Installed by running a command declared by the marketplace (the CLI asks for an explicit confirmation).
    pub requires_command: bool,
    pub installed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CatalogSort {
    #[default]
    Popular,
    Name,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CatalogQuery {
    /// `None` = every agent with a catalog (Claude Code, Antigravity, Codex).
    pub agent: Option<AgentKind>,
    #[serde(default)]
    pub query: String,
    pub marketplace: Option<String>,
    #[serde(default)]
    pub sort: CatalogSort,
    #[serde(default)]
    pub offset: u32,
    #[serde(default)]
    pub limit: u32,
    /// Hide plugins already installed.
    #[serde(default)]
    pub hide_installed: bool,
    /// Bypass the memory cache (re-run the CLIs).
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CatalogMarketplace {
    pub agent: AgentKind,
    pub name: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CatalogPage {
    pub items: Vec<CatalogPlugin>,
    /// Matches before pagination.
    pub total: u32,
    /// Marketplaces of the agents queried (for the filter), with their plugin count.
    pub marketplaces: Vec<CatalogMarketplace>,
    /// Problems while reading a catalog (CLI missing, timeout…), shown as a hint.
    pub warnings: Vec<String>,
    /// Agents whose catalog is still being read in the background: search again a bit later.
    pub loading: Vec<AgentKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MarketplaceEntry {
    pub agent: AgentKind,
    pub name: String,
    /// `owner/repo`, URL or path the marketplace comes from.
    pub source: Option<String>,
    pub path: Option<String>,
    pub can_remove: bool,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InstallPluginInput {
    pub agent: AgentKind,
    /// `name@marketplace` (Claude / Codex) or plugin name / URL (Antigravity).
    pub id: String,
    /// `User` or `Project` / `Local` (Claude only; needs `project_id`).
    pub scope: ExtensionScope,
    pub project_id: Option<String>,
}

// ---- Catalog loading ----------------------------------------------------------------------------------

type FetchResult = Result<Arc<Vec<CatalogPlugin>>, Option<String>>;
type PendingFetch = futures_util::future::Shared<futures_util::future::BoxFuture<'static, FetchResult>>;

#[derive(Default)]
struct CatalogState {
    /// Last catalog read per agent (kept after its TTL: served while a fresh one loads).
    lists: HashMap<AgentKind, (Instant, Arc<Vec<CatalogPlugin>>)>,
    /// Reads in progress (one per agent, shared by every search waiting on it).
    pending: HashMap<AgentKind, PendingFetch>,
    /// Bumped by `invalidate`: a read started before is not stored (its `installed` flags may be stale).
    generation: u64,
}

static STATE: Mutex<Option<CatalogState>> = Mutex::new(None);

fn with_state<T>(f: impl FnOnce(&mut CatalogState) -> T) -> Option<T> {
    STATE.lock().ok().map(|mut guard| f(guard.get_or_insert_with(CatalogState::default)))
}

/// Agents whose plugins appear in the store catalog (in fixed UI `AGENT_ORDER`).
pub const CATALOG_AGENTS: [AgentKind; 3] = [AgentKind::ClaudeCode, AgentKind::Antigravity, AgentKind::Codex];

/// Agents whose CLI supports `plugin marketplace list|add|remove|update`.
const MARKETPLACE_CLI_AGENTS: [AgentKind; 2] = [AgentKind::ClaudeCode, AgentKind::Codex];

/// Forget cached catalogs (after an install / uninstall / marketplace change: the `installed` flags move).
pub fn invalidate(agent: Option<AgentKind>) {
    with_state(|st| {
        st.lists.retain(|a, _| agent.is_some_and(|want| want != *a));
        st.pending.retain(|a, _| agent.is_some_and(|want| want != *a));
        st.generation += 1;
    });
}

fn cli_binary(agent: AgentKind) -> Option<String> {
    match agent {
        AgentKind::ClaudeCode => Some(std::env::var("NEURON_CLAUDE_BIN").unwrap_or_else(|_| "claude".into())),
        AgentKind::Codex => Some(std::env::var("NEURON_CODEX_BIN").unwrap_or_else(|_| "codex".into())),
        AgentKind::Antigravity => Some(crate::agents::antigravity::quota::binary()),
        AgentKind::Generic => None,
    }
}

fn disk_cache_path(data_dir: &Path, agent: AgentKind) -> PathBuf {
    let tag = match agent {
        AgentKind::ClaudeCode => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Antigravity => "antigravity",
        AgentKind::Generic => "generic",
    };
    data_dir.join(format!("plugin-catalog-{tag}.json"))
}

/// The read in progress for `agent`, started if needed, along with whether this call launched it.
/// It runs in its own task (the CLI keeps being drained even when no search waits any more) and stores its
/// result in memory and on disk.
fn pending_fetch(agent: AgentKind, home: &Path, data_dir: &Path) -> Option<(PendingFetch, bool)> {
    use futures_util::FutureExt;
    with_state(|st| {
        if let Some(p) = st.pending.get(&agent) {
            return (p.clone(), false);
        }
        let generation = st.generation;
        let (home, disk) = (home.to_path_buf(), disk_cache_path(data_dir, agent));
        let task = tokio::spawn(async move {
            let fetched = fetch(agent, &home).await.map(Arc::new);
            let stored = with_state(|st| {
                let current = st.generation == generation;
                if current {
                    // An older read never removes the one `invalidate` made room for.
                    st.pending.remove(&agent);
                }
                if current && let Ok(list) = &fetched {
                    st.lists.insert(agent, (Instant::now(), list.clone()));
                }
                current
            });
            let list = fetched?;
            if stored == Some(true) {
                let to_save = list.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Ok(json) = serde_json::to_vec(&*to_save)
                        && let Err(err) = std::fs::write(&disk, json)
                    {
                        tracing::debug!("plugin catalog cache not written: {err}");
                    }
                })
                .await;
            }
            Ok(list)
        });
        let shared = async move { task.await.unwrap_or_else(|e| Err(Some(e.to_string()))) }.boxed().shared();
        st.pending.insert(agent, shared.clone());
        (shared, true)
    })
}

/// Reads the persisted disk cache for `agent` along with whether its mtime is still within `CATALOG_TTL`.
async fn read_disk_cache(data_dir: &Path, agent: AgentKind) -> Option<(Arc<Vec<CatalogPlugin>>, bool)> {
    let disk = disk_cache_path(data_dir, agent);
    tokio::task::spawn_blocking(move || {
        let meta = std::fs::metadata(&disk).ok()?;
        let fresh = meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age < CATALOG_TTL);
        let bytes = std::fs::read(&disk).ok()?;
        let list = serde_json::from_slice::<Vec<CatalogPlugin>>(&bytes).ok()?;
        (!list.is_empty()).then_some((Arc::new(list), fresh))
    })
    .await
    .ok()
    .flatten()
}

/// What a search gets for one agent.
struct Loaded {
    list: Arc<Vec<CatalogPlugin>>,
    warning: Option<String>,
    /// The fresh catalog is still being read (`list` = last known one, maybe empty).
    loading: bool,
}

async fn load(agent: AgentKind, home: &Path, data_dir: &Path, refresh: bool) -> Loaded {
    let mut cached = with_state(|st| st.lists.get(&agent).cloned()).flatten();
    if !refresh
        && let Some((at, list)) = &cached
        && at.elapsed() < CATALOG_TTL
    {
        return Loaded { list: list.clone(), warning: None, loading: false };
    }

    // Cold start (nothing in memory yet): serve the disk cache immediately (stale-while-revalidate) so the store
    // opens in milliseconds instead of waiting for the CLIs.
    if !refresh && cached.is_none() {
        if let Some((disk_list, disk_fresh)) = read_disk_cache(data_dir, agent).await {
            let stamp = if disk_fresh {
                Instant::now()
            } else {
                Instant::now().checked_sub(CATALOG_TTL).unwrap_or_else(Instant::now)
            };
            with_state(|st| {
                st.lists.entry(agent).or_insert_with(|| (stamp, disk_list.clone()));
            });
            if disk_fresh {
                return Loaded { list: disk_list, warning: None, loading: false };
            }
            cached = Some((stamp, disk_list));
        }
    }

    if refresh && agent == AgentKind::Antigravity {
        plugins::invalidate(Some(AgentKind::Antigravity));
    }

    let Some((fetch, started_now)) = pending_fetch(agent, home, data_dir) else {
        let list = cached.map(|(_, l)| l).unwrap_or_else(|| Arc::new(Vec::new()));
        return Loaded { list, warning: None, loading: false };
    };
    let wait = if !started_now || (cached.is_some() && !refresh) {
        PENDING_PEEK_WAIT
    } else if agent == AgentKind::Codex {
        COLD_CODEX_WAIT
    } else {
        COLD_CLAUDE_WAIT
    };
    let (loading, warning, fresh) = match tokio::time::timeout(wait, fetch).await {
        Ok(Ok(list)) => (false, None, Some(list)),
        Ok(Err(warning)) => (false, warning, None),
        Err(_) => (true, None, None),
    };
    if let Some(list) = fresh {
        return Loaded { list, warning, loading };
    }
    if let Some((_, list)) = cached {
        return Loaded { list, warning, loading };
    }
    Loaded { list: Arc::new(Vec::new()), warning, loading }
}

/// Read and parse an agent's catalog. `Err(Some(msg))` = worth telling the user, `Err(None)` = CLI absent.
async fn fetch(agent: AgentKind, home: &Path) -> Result<Vec<CatalogPlugin>, Option<String>> {
    if !CATALOG_AGENTS.contains(&agent) {
        return Ok(Vec::new());
    }
    if agent == AgentKind::Antigravity {
        return fetch_agy_catalog(home).await;
    }
    let Some(binary) = cli_binary(agent) else { return Ok(Vec::new()) };
    let args: Vec<String> = ["plugin", "list", "--available", "--json"].iter().map(|s| s.to_string()).collect();
    let child = command(&binary, &args, &std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    let output = match tokio::time::timeout(CATALOG_TIMEOUT, child).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => return Err(None),
        Ok(Err(err)) => return Err(Some(format!("{binary}: {err}"))),
        Err(_) => {
            return Err(Some(crate::tr!(
                "{binary} n'a pas répondu à temps lors de la lecture du catalogue",
                "{binary} timed out while reading its catalog"
            )));
        }
    };
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(Some(if err.is_empty() {
            format!("{binary} plugin list --available: {}", output.status)
        } else {
            err
        }));
    }
    let home = home.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let raw = String::from_utf8_lossy(&output.stdout);
        let mut list = match agent {
            AgentKind::ClaudeCode => parse_claude_catalog(&raw),
            AgentKind::Codex => parse_codex_catalog(&raw),
            _ => Ok(Vec::new()),
        }
        .map_err(|e| Some(format!("{binary} plugin list --available: {e}")))?;
        if agent == AgentKind::ClaudeCode {
            enrich_claude(&mut list, &home);
        }
        Ok(list)
    })
    .await
    .map_err(|e| Some(e.to_string()))?
}

// ---- Parsing (pure, unit-tested) ----------------------------------------------------------------------

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn installed_ids(root: &Value) -> HashSet<String> {
    root.get("installed")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| str_field(p, "id").or_else(|| str_field(p, "pluginId")))
        .collect()
}

/// Web page for a Claude marketplace `source` (git repo URL, `git-subdir`, `github`).
fn claude_source_url(source: Option<&Value>) -> Option<String> {
    let src = source?.as_object()?;
    let url = match src.get("source").and_then(Value::as_str) {
        Some("github") => format!("https://github.com/{}", src.get("repo")?.as_str()?),
        Some("url" | "git-subdir" | "git") => {
            let base = src.get("url")?.as_str()?.trim_end_matches(".git").to_string();
            match (src.get("path").and_then(Value::as_str), base.starts_with("https://github.com/")) {
                (Some(path), true) => {
                    let r = src.get("ref").and_then(Value::as_str).unwrap_or("HEAD");
                    format!("{base}/tree/{r}/{}", path.trim_start_matches("./"))
                }
                _ => base,
            }
        }
        _ => return None,
    };
    url.starts_with("https://").then_some(url)
}

pub(crate) fn parse_claude_catalog(raw: &str) -> Result<Vec<CatalogPlugin>, String> {
    let root: Value = serde_json::from_str(raw.trim()).map_err(|e| e.to_string())?;
    let installed = installed_ids(&root);
    let mut out = Vec::new();
    for item in root.get("available").and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = str_field(item, "pluginId") else { continue };
        let (name_from_id, mp_from_id) = id.rsplit_once('@').map(|(n, m)| (n.to_string(), m.to_string())).unzip();
        let source = item.get("source");
        out.push(CatalogPlugin {
            agent: AgentKind::ClaudeCode,
            name: str_field(item, "name").or(name_from_id).unwrap_or_else(|| id.clone()),
            description: str_field(item, "description").unwrap_or_default(),
            marketplace: str_field(item, "marketplaceName").or(mp_from_id).unwrap_or_default(),
            version: str_field(item, "version"),
            install_count: item.get("installCount").and_then(Value::as_u64),
            category: None,
            author: None,
            source_url: claude_source_url(source),
            components: None,
            context_tokens: None,
            requires_command: source.and_then(|s| s.get("source")).and_then(Value::as_str) == Some("command"),
            installed: installed.contains(&id),
            id,
        });
    }
    Ok(out)
}

/// Codex remote entries named `app-<32 hex>`: connectors without a readable name, hidden from the store.
fn is_opaque_codex_name(name: &str) -> bool {
    name.strip_prefix("app-").is_some_and(|h| h.len() >= 24 && h.chars().all(|c| c.is_ascii_hexdigit()))
}

pub(crate) fn parse_codex_catalog(raw: &str) -> Result<Vec<CatalogPlugin>, String> {
    let root: Value = serde_json::from_str(raw.trim()).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let all = ["installed", "available"].into_iter().filter_map(|k| root.get(k).and_then(Value::as_array)).flatten();
    for item in all {
        let Some(id) = str_field(item, "pluginId") else { continue };
        let name = str_field(item, "name").unwrap_or_else(|| id.clone());
        if is_opaque_codex_name(&name) || !seen.insert(id.clone()) {
            continue;
        }
        out.push(CatalogPlugin {
            agent: AgentKind::Codex,
            description: String::new(),
            marketplace: str_field(item, "marketplaceName").unwrap_or_default(),
            version: str_field(item, "version"),
            install_count: None,
            category: None,
            author: None,
            source_url: None,
            components: None,
            context_tokens: None,
            requires_command: false,
            installed: item.get("installed").and_then(Value::as_bool).unwrap_or(false),
            name,
            id,
        });
    }
    Ok(out)
}

/// Folder where `agy` caches its official & partner marketplace catalogs.
fn agy_marketplaces_dir(home: &Path) -> PathBuf {
    home.join(".gemini").join("antigravity-cli").join("cache").join("marketplaces")
}

fn sorted_subdirs(dir: &Path) -> Vec<(String, PathBuf)> {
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
}

async fn fetch_agy_catalog(home: &Path) -> Result<Vec<CatalogPlugin>, Option<String>> {
    let (listed, _) = plugins::list(AgentKind::Antigravity, home, None).await;
    let mut installed = HashSet::new();
    for p in listed {
        if let Some((slug, _)) = p.id.rsplit_once('@') {
            installed.insert(slug.to_string());
        }
        if let Some(mp) = &p.marketplace {
            installed.insert(format!("{}@{mp}", p.name));
        }
        installed.insert(p.id);
        installed.insert(p.name);
    }
    let home = home.to_path_buf();
    tokio::task::spawn_blocking(move || Ok(agy_catalog_from_disk(&home, &installed)))
        .await
        .map_err(|e| Some(e.to_string()))?
}

fn agy_author(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Object(o) => o.get("name").and_then(Value::as_str).map(|s| s.trim().to_string()),
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

fn agy_source_url(item: &Value) -> Option<String> {
    let repo = item.get("repository").and_then(|v| match v {
        Value::String(s) => Some(s.trim()),
        Value::Object(o) => o.get("url").and_then(Value::as_str).map(str::trim),
        _ => None,
    });
    let url = repo.map(|u| u.trim_end_matches(".git").to_string()).or_else(|| str_field(item, "homepage"))?;
    url.starts_with("https://").then_some(url)
}

pub(crate) fn parse_agy_marketplace(
    raw: &str,
    fallback_mp: &str,
    installed: &HashSet<String>,
) -> Result<Vec<CatalogPlugin>, String> {
    let root: Value = serde_json::from_str(raw.trim()).map_err(|e| e.to_string())?;
    let marketplace = str_field(&root, "name").unwrap_or_else(|| fallback_mp.to_string());
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in root.get("plugins").and_then(Value::as_array).into_iter().flatten() {
        let Some(slug) = str_field(item, "name") else { continue };
        let id = format!("{slug}@{marketplace}");
        if !seen.insert(id.clone()) {
            continue;
        }
        let has_hooks = item.get("hasHooks").and_then(Value::as_bool).unwrap_or(false);
        let is_installed = installed.contains(&id) || installed.contains(&slug);
        out.push(CatalogPlugin {
            agent: AgentKind::Antigravity,
            name: str_field(item, "displayName").unwrap_or(slug),
            description: str_field(item, "description").unwrap_or_default(),
            marketplace: marketplace.clone(),
            version: str_field(item, "version"),
            install_count: None,
            category: str_field(item, "category"),
            author: agy_author(item.get("author")),
            source_url: agy_source_url(item),
            components: has_hooks.then_some(PluginComponents { hooks: true, ..PluginComponents::default() }),
            context_tokens: None,
            requires_command: false,
            installed: is_installed,
            id,
        });
    }
    Ok(out)
}

pub(crate) fn agy_catalog_from_disk(home: &Path, installed: &HashSet<String>) -> Vec<CatalogPlugin> {
    let root = agy_marketplaces_dir(home);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (dir_name, dir_path) in sorted_subdirs(&root) {
        let Ok(raw) = std::fs::read_to_string(dir_path.join("marketplace.json")) else {
            continue;
        };
        match parse_agy_marketplace(&raw, &dir_name, installed) {
            Ok(items) => {
                for item in items {
                    if seen.insert(item.id.clone()) {
                        out.push(item);
                    }
                }
            }
            Err(err) => {
                tracing::debug!("agy marketplace {dir_name} not parsed: {err}");
            }
        }
    }
    out
}

/// Lower-cased GitHub owner from `https://github.com/<owner>/<repo>...`.
fn github_owner(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://github.com/")?;
    let owner = rest.split('/').next()?;
    (!owner.is_empty()).then(|| owner.to_lowercase())
}

/// Normalized source URL for an entry in `~/.claude/plugins/plugin-catalog-cache.json`.
fn cache_entry_source_url(entry: &Value) -> Option<String> {
    let src = entry.get("marketplace_entry")?.get("source")?;
    if let Some(rel) = src.as_str() {
        let rel = rel.trim();
        return (!rel.is_empty() && !rel.contains("://"))
            .then(|| "https://github.com/anthropics/claude-plugins-official".into());
    }
    claude_source_url(Some(src))
}

/// Guards the cross-marketplace fallback (`anthropic-plugin-directory` → `claude-plugins-official`)
/// against unrelated plugins that merely share a slug (e.g. `data`).
fn sources_compatible(plugin_url: Option<&str>, cache_url: Option<&str>) -> bool {
    let (Some(a), Some(b)) = (plugin_url, cache_url) else {
        return false;
    };
    if let (Some(oa), Some(ob)) = (github_owner(a), github_owner(b)) {
        return oa == ob;
    }
    let norm = |u: &str| u.trim_end_matches('/').trim_end_matches(".git").to_lowercase();
    let (na, nb) = (norm(a), norm(b));
    na == nb || na.starts_with(&format!("{nb}/")) || nb.starts_with(&format!("{na}/"))
}

/// Components, category, author, install count and context cost from Claude's local catalog cache.
fn enrich_claude(list: &mut [CatalogPlugin], home: &Path) {
    let path = home.join(".claude").join("plugins").join("plugin-catalog-cache.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return;
    };
    enrich_claude_from_json(list, &raw);
}

pub(crate) fn enrich_claude_from_json(list: &mut [CatalogPlugin], raw: &str) {
    let Ok(root) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let Some(plugins) = root.get("catalog").and_then(|c| c.get("plugins")).and_then(Value::as_object) else { return };
    // Claude Code migrated its default catalog from `claude-plugins-official` to `anthropic-plugin-directory`,
    // while `plugin-catalog-cache.json` still keys entries under `@claude-plugins-official`.
    let official_by_slug: HashMap<String, &Value> = plugins
        .iter()
        .filter_map(|(k, v)| k.strip_suffix("@claude-plugins-official").map(|slug| (slug.to_lowercase(), v)))
        .collect();

    for p in list.iter_mut() {
        let entry = plugins.get(&p.id).or_else(|| {
            if p.marketplace != "anthropic-plugin-directory" {
                return None;
            }
            let slug = p.id.rsplit_once('@').map(|(s, _)| s).unwrap_or(&p.name).to_lowercase();
            let candidate = official_by_slug.get(&slug).copied()?;
            sources_compatible(p.source_url.as_deref(), cache_entry_source_url(candidate).as_deref())
                .then_some(candidate)
        });
        let Some(entry) = entry else { continue };
        let arr = |key: &str| {
            entry
                .get("components")
                .and_then(|c| c.get(key))
                .and_then(Value::as_array)
                .map(|a| a.len() as u32)
                .unwrap_or(0)
        };
        p.components = Some(PluginComponents {
            skills: arr("skills"),
            commands: arr("commands"),
            agents: arr("agents"),
            mcp_servers: arr("mcpServers"),
            apps: 0,
            lsp_servers: arr("lspServers"),
            hooks: arr("hooks") > 0,
        });
        p.context_tokens = entry
            .get("tokens")
            .and_then(Value::as_object)
            .and_then(|t| t.values().next())
            .and_then(|t| t.get("always_on"))
            .and_then(Value::as_u64)
            .map(|n| n.min(u64::from(u32::MAX)) as u32);
        let mp_entry = entry.get("marketplace_entry");
        p.category = mp_entry.and_then(|e| str_field(e, "category"));
        p.author = mp_entry.and_then(|e| e.get("author")).and_then(|a| match a {
            Value::String(s) => Some(s.clone()),
            Value::Object(o) => o.get("name").and_then(Value::as_str).map(str::to_string),
            _ => None,
        });
        if p.install_count.is_none() {
            p.install_count = entry.get("unique_installs").and_then(Value::as_u64);
        }
    }
}

// ---- Search -------------------------------------------------------------------------------------------

/// Score of `item` for a lower-cased, whitespace-split query (0 = no match). Every term must match somewhere.
fn score(item: &CatalogPlugin, terms: &[String]) -> u32 {
    if terms.is_empty() {
        return 1;
    }
    let name = item.name.to_lowercase();
    let slug = item.id.rsplit_once('@').map(|(s, _)| s).unwrap_or(&item.id).to_lowercase();
    let desc = item.description.to_lowercase();
    let extra = format!(
        "{} {} {}",
        item.category.as_deref().unwrap_or_default(),
        item.author.as_deref().unwrap_or_default(),
        item.marketplace
    )
    .to_lowercase();
    let mut total = 0;
    for term in terms {
        let s = if name == *term || slug == *term {
            100
        } else if name.starts_with(term.as_str()) || slug.starts_with(term.as_str()) {
            60
        } else if name.contains(term.as_str()) || slug.contains(term.as_str()) {
            40
        } else if desc.contains(term.as_str()) {
            10
        } else if extra.contains(term.as_str()) {
            5
        } else {
            return 0;
        };
        total += s;
    }
    total
}

struct RankedHit<'a> {
    score: u32,
    /// Position of the plugin in its own agent's recommended order (0 = top).
    agent_rank: usize,
    /// Position of the agent in `lists` (round-robin tie-breaker when showing all agents).
    agent_order: usize,
    plugin: &'a CatalogPlugin,
}

pub(crate) fn filter_page(
    lists: &[(AgentKind, Arc<Vec<CatalogPlugin>>)],
    q: &CatalogQuery,
) -> (Vec<CatalogPlugin>, u32, Vec<CatalogMarketplace>) {
    let terms: Vec<String> = q.query.split_whitespace().map(str::to_lowercase).collect();
    let mut marketplaces: Vec<CatalogMarketplace> = Vec::new();
    let mut hits: Vec<RankedHit<'_>> = Vec::new();
    for (agent_order, (agent, list)) in lists.iter().enumerate() {
        let mut counts: HashMap<&str, u32> = HashMap::new();
        let mut eligible: Vec<(usize, &CatalogPlugin)> = Vec::new();
        let mut with_install_counts: usize = 0;
        for (idx, item) in list.iter().enumerate() {
            *counts.entry(item.marketplace.as_str()).or_default() += 1;
            if q.marketplace.as_deref().is_some_and(|m| m != item.marketplace) || (q.hide_installed && item.installed) {
                continue;
            }
            if item.install_count.is_some() {
                with_install_counts += 1;
            }
            eligible.push((idx, item));
        }
        // Only sort internally by `install_count` when it covers at least half of the agent's catalog
        // (e.g. legacy `claude-plugins-official`); otherwise preserve the CLI's native curated/popular order
        // so sparse legacy metrics don't override newer top-ranked directory entries.
        if !eligible.is_empty() && with_install_counts * 2 >= eligible.len() {
            eligible.sort_by(|(ia, a), (ib, b)| {
                b.install_count.unwrap_or(0).cmp(&a.install_count.unwrap_or(0)).then_with(|| ia.cmp(ib))
            });
        }
        for (agent_rank, (_, item)) in eligible.into_iter().enumerate() {
            let s = score(item, &terms);
            if s > 0 {
                hits.push(RankedHit { score: s, agent_rank, agent_order, plugin: item });
            }
        }
        let mut mps: Vec<CatalogMarketplace> = counts
            .into_iter()
            .map(|(name, count)| CatalogMarketplace { agent: *agent, name: name.to_string(), count })
            .collect();
        mps.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        marketplaces.extend(mps);
    }
    hits.sort_by(|a, b| {
        let by_name = || {
            a.plugin
                .name
                .to_lowercase()
                .cmp(&b.plugin.name.to_lowercase())
                .then_with(|| a.agent_order.cmp(&b.agent_order))
                .then_with(|| a.plugin.id.cmp(&b.plugin.id))
        };
        match q.sort {
            CatalogSort::Name => by_name(),
            // Relevance first when searching; otherwise interleave agents by their native catalog rank.
            CatalogSort::Popular => b
                .score
                .cmp(&a.score)
                .then_with(|| a.agent_rank.cmp(&b.agent_rank))
                .then_with(|| a.agent_order.cmp(&b.agent_order))
                .then_with(by_name),
        }
    });
    let total = hits.len() as u32;
    let limit = if q.limit == 0 { 30 } else { q.limit.min(MAX_PAGE) };
    let items = hits.into_iter().skip(q.offset as usize).take(limit as usize).map(|h| h.plugin.clone()).collect();
    (items, total, marketplaces)
}

/// One page of the store for `q`.
pub async fn search(q: CatalogQuery, home: &Path, data_dir: &Path) -> CatalogPage {
    let agents: Vec<AgentKind> = match q.agent {
        Some(a) if CATALOG_AGENTS.contains(&a) => vec![a],
        Some(_) => Vec::new(),
        None => CATALOG_AGENTS.to_vec(),
    };
    let loaded = futures_util::future::join_all(agents.iter().map(|&a| load(a, home, data_dir, q.refresh))).await;
    let mut lists = Vec::new();
    let mut warnings = Vec::new();
    let mut loading = Vec::new();
    for (agent, got) in agents.into_iter().zip(loaded) {
        lists.push((agent, got.list));
        warnings.extend(got.warning);
        if got.loading {
            loading.push(agent);
        }
    }
    let (items, total, marketplaces) = tokio::task::spawn_blocking(move || filter_page(&lists, &q))
        .await
        .unwrap_or_else(|_| (Vec::new(), 0, Vec::new()));
    CatalogPage { items, total, marketplaces, warnings, loading }
}

// ---- Install / update / details -----------------------------------------------------------------------

fn validate_target(raw: &str) -> AppResult<String> {
    let id = raw.trim();
    if id.is_empty()
        || id.len() > 300
        || id.starts_with('-')
        || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | ':' | '/'))
    {
        return Err(AppError::Invalid(crate::tr!("identifiant de plugin invalide", "invalid plugin id")));
    }
    Ok(id.to_string())
}

/// Arguments for installing a plugin (pure, unit-tested). No `-y`: a marketplace-declared command is never
/// accepted on the user's behalf.
pub(crate) fn build_install_args(agent: AgentKind, id: &str, scope: ExtensionScope) -> AppResult<Vec<String>> {
    let id = validate_target(id)?;
    match agent {
        AgentKind::ClaudeCode => {
            let scope = match scope {
                ExtensionScope::Project => "project",
                ExtensionScope::Local => "local",
                _ => "user",
            };
            Ok(vec!["plugin".into(), "install".into(), id, "--scope".into(), scope.into()])
        }
        AgentKind::Codex => Ok(vec!["plugin".into(), "add".into(), id]),
        AgentKind::Antigravity => Ok(vec!["plugin".into(), "install".into(), id]),
        AgentKind::Generic => Err(AppError::Invalid(crate::tr!(
            "non pris en charge pour les CLI génériques",
            "not supported for generic CLIs"
        ))),
    }
}

async fn run(agent: AgentKind, args: Vec<String>, cwd: Option<&Path>) -> AppResult<String> {
    let binary = cli_binary(agent).ok_or_else(|| {
        AppError::Invalid(crate::tr!("non pris en charge pour les CLI génériques", "not supported for generic CLIs"))
    })?;
    let dir = cwd.filter(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    let result = super::manage::run_cli_checked(&binary, &args, &dir, MUTATION_TIMEOUT).await;
    invalidate(Some(agent));
    plugins::invalidate(Some(agent));
    crate::agents::slash::invalidate(Some(agent), None);
    result
}

pub async fn install(input: &InstallPluginInput, cwd: Option<&Path>) -> AppResult<()> {
    if matches!(input.scope, ExtensionScope::Project | ExtensionScope::Local) && cwd.is_none() {
        return Err(AppError::Invalid(crate::tr!(
            "une installation dans un projet demande un projet",
            "a project install needs a project"
        )));
    }
    run(input.agent, build_install_args(input.agent, &input.id, input.scope)?, cwd).await.map(|_| ())
}

/// Update a Claude plugin to its latest version (`claude plugin update`).
pub async fn update(agent: AgentKind, id: &str, cwd: Option<&Path>) -> AppResult<()> {
    if agent != AgentKind::ClaudeCode {
        return Err(AppError::Invalid(crate::tr!(
            "ce CLI ne met pas à jour un plugin isolément",
            "this CLI cannot update a single plugin"
        )));
    }
    run(agent, vec!["plugin".into(), "update".into(), validate_target(id)?], cwd).await.map(|_| ())
}

/// Component inventory and projected token cost (`claude plugin details`, plain text).
pub async fn details(agent: AgentKind, id: &str) -> AppResult<String> {
    if agent != AgentKind::ClaudeCode {
        return Ok(String::new());
    }
    let binary = cli_binary(agent).unwrap_or_default();
    let args = vec!["plugin".into(), "details".into(), validate_target(id)?];
    super::manage::run_cli_checked(&binary, &args, &std::env::temp_dir(), Duration::from_secs(60)).await
}

/// Antigravity: import the plugins already installed in Claude Code (`agy plugin import claude`).
pub async fn import_into_antigravity() -> AppResult<String> {
    run(AgentKind::Antigravity, vec!["plugin".into(), "import".into(), "claude".into()], None).await
}

// ---- Marketplaces -------------------------------------------------------------------------------------

pub(crate) fn parse_claude_marketplaces(raw: &str) -> Vec<MarketplaceEntry> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw.trim()) else { return Vec::new() };
    items
        .iter()
        .filter_map(|m| {
            let name = str_field(m, "name")?;
            let source = str_field(m, "repo").or_else(|| str_field(m, "url")).or_else(|| str_field(m, "path"));
            Some(MarketplaceEntry {
                agent: AgentKind::ClaudeCode,
                can_remove: name != "claude-plugins-official",
                path: str_field(m, "installLocation"),
                source,
                name,
            })
        })
        .collect()
}

pub(crate) fn parse_codex_marketplaces(raw: &str) -> Vec<MarketplaceEntry> {
    let Ok(root) = serde_json::from_str::<Value>(raw.trim()) else { return Vec::new() };
    root.get("marketplaces")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let name = str_field(m, "name")?;
            Some(MarketplaceEntry {
                agent: AgentKind::Codex,
                can_remove: !name.starts_with("openai-"),
                source: str_field(m, "source").or_else(|| str_field(m, "url")),
                path: str_field(m, "root").or_else(|| str_field(m, "path")),
                name,
            })
        })
        .collect()
}

pub(crate) fn agy_marketplaces_from_disk(home: &Path) -> Vec<MarketplaceEntry> {
    let root = agy_marketplaces_dir(home);
    let mut out = Vec::new();
    for (dir_name, dir_path) in sorted_subdirs(&root) {
        let manifest_path = dir_path.join("marketplace.json");
        let Ok(raw) = std::fs::read_to_string(&manifest_path) else {
            continue;
        };
        let name =
            serde_json::from_str::<Value>(raw.trim()).ok().and_then(|v| str_field(&v, "name")).unwrap_or(dir_name);
        let source = std::fs::read_to_string(dir_path.join("meta.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(s.trim()).ok())
            .and_then(|m| str_field(&m, "url").or_else(|| str_field(&m, "source")).or_else(|| str_field(&m, "repo")));
        out.push(MarketplaceEntry {
            agent: AgentKind::Antigravity,
            name,
            source,
            path: Some(dir_path.display().to_string()),
            can_remove: false,
        });
    }
    out
}

/// Marketplaces configured in Claude Code, Antigravity (cached, read-only) and Codex (fetched in parallel).
pub async fn list_marketplaces(home: &Path) -> (Vec<MarketplaceEntry>, Vec<String>) {
    let home = home.to_path_buf();
    let agy_task = tokio::task::spawn_blocking(move || agy_marketplaces_from_disk(&home));
    let cli_task = futures_util::future::join_all(MARKETPLACE_CLI_AGENTS.iter().map(|&agent| async move {
        let Some(binary) = cli_binary(agent) else { return (agent, Vec::new(), None) };
        let args: Vec<String> = ["plugin", "marketplace", "list", "--json"].iter().map(|s| s.to_string()).collect();
        match super::manage::run_cli_checked(&binary, &args, &std::env::temp_dir(), Duration::from_secs(30)).await {
            Ok(raw) => (
                agent,
                match agent {
                    AgentKind::ClaudeCode => parse_claude_marketplaces(&raw),
                    _ => parse_codex_marketplaces(&raw),
                },
                None,
            ),
            Err(AppError::Invalid(_)) => (agent, Vec::new(), None), // CLI not installed
            Err(err) => (agent, Vec::new(), Some(format!("{binary}: {err}"))),
        }
    }));
    let (cli_results, agy_res) = tokio::join!(cli_task, agy_task);
    let mut by_agent: HashMap<AgentKind, Vec<MarketplaceEntry>> = HashMap::new();
    let mut warnings = Vec::new();
    for (agent, entries, warn) in cli_results {
        by_agent.insert(agent, entries);
        warnings.extend(warn);
    }
    by_agent.insert(AgentKind::Antigravity, agy_res.unwrap_or_default());
    let mut out = Vec::new();
    for agent in CATALOG_AGENTS {
        if let Some(entries) = by_agent.remove(&agent) {
            out.extend(entries);
        }
    }
    (out, warnings)
}

fn validate_marketplace_source(raw: &str) -> AppResult<String> {
    let src = raw.trim();
    let ok = !src.is_empty()
        && src.len() <= 400
        && !src.starts_with('-')
        && !src.chars().any(|c| c.is_whitespace() || c.is_control());
    if !ok {
        return Err(AppError::Invalid(crate::tr!(
            "source de marketplace invalide (owner/repo, URL git ou chemin)",
            "invalid marketplace source (owner/repo, git URL or path)"
        )));
    }
    Ok(src.to_string())
}

/// Add a marketplace (`owner/repo`, git / https URL or local path).
pub async fn add_marketplace(agent: AgentKind, source: &str) -> AppResult<()> {
    if !MARKETPLACE_CLI_AGENTS.contains(&agent) {
        return Err(AppError::Invalid(crate::tr!("ce CLI n'a pas de marketplaces", "this CLI has no marketplaces")));
    }
    let args = vec!["plugin".into(), "marketplace".into(), "add".into(), validate_marketplace_source(source)?];
    run(agent, args, None).await.map(|_| ())
}

pub async fn remove_marketplace(agent: AgentKind, name: &str) -> AppResult<()> {
    if !MARKETPLACE_CLI_AGENTS.contains(&agent) {
        return Err(AppError::Invalid(crate::tr!("ce CLI n'a pas de marketplaces", "this CLI has no marketplaces")));
    }
    let args = vec!["plugin".into(), "marketplace".into(), "remove".into(), validate_target(name)?];
    run(agent, args, None).await.map(|_| ())
}

/// Refresh marketplace snapshots (`claude plugin marketplace update`, `codex plugin marketplace upgrade`).
pub async fn update_marketplaces(agent: AgentKind) -> AppResult<()> {
    let verb = match agent {
        AgentKind::ClaudeCode => "update",
        AgentKind::Codex => "upgrade",
        _ => {
            return Err(AppError::Invalid(crate::tr!(
                "ce CLI n'a pas de marketplaces",
                "this CLI has no marketplaces"
            )));
        }
    };
    run(agent, vec!["plugin".into(), "marketplace".into(), verb.into()], None).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: &str = r#"{
      "installed": [{ "id": "demo@official", "version": "1.0.0", "scope": "user", "enabled": true }],
      "available": [
        { "pluginId": "demo@official", "name": "demo", "description": "Demo tools", "marketplaceName": "official",
          "source": "./plugins/demo", "installCount": 10 },
        { "pluginId": "rust-lsp@official", "name": "rust-lsp", "description": "Rust language server",
          "marketplaceName": "official", "installCount": 500,
          "source": { "source": "git-subdir", "url": "https://github.com/acme/plugins.git", "path": "plugins/rust",
                      "ref": "v1" } },
        { "pluginId": "xcode@official", "name": "xcode", "description": "Xcode", "marketplaceName": "official",
          "source": { "source": "command", "command": "xcrun agent plugin path" } },
        { "pluginId": "notes@dir", "name": "notes", "description": "Take rust notes", "marketplaceName": "dir",
          "source": { "source": "url", "url": "https://github.com/me/notes.git" }, "installCount": 3 }
      ]
    }"#;

    #[test]
    fn parses_claude_catalog() {
        let list = parse_claude_catalog(CLAUDE).unwrap();
        assert_eq!(list.len(), 4);
        assert!(list[0].installed);
        assert_eq!(list[1].source_url.as_deref(), Some("https://github.com/acme/plugins/tree/v1/plugins/rust"));
        assert!(list[2].requires_command);
        assert_eq!(list[3].source_url.as_deref(), Some("https://github.com/me/notes"));
        assert_eq!(list[0].source_url, None, "relative source has no URL of its own");
    }

    #[test]
    fn parses_codex_catalog_without_opaque_apps() {
        let raw = r#"{"installed":[{"pluginId":"visualize@remote","name":"visualize","marketplaceName":"remote",
            "installed":true}],
          "available":[{"pluginId":"app-6a83901dde988191b3f3cefdcc19acfa@remote",
            "name":"app-6a83901dde988191b3f3cefdcc19acfa","marketplaceName":"remote","installed":false},
            {"pluginId":"slack@remote","name":"slack","marketplaceName":"remote","installed":false},
            {"pluginId":"visualize@remote","name":"visualize","marketplaceName":"remote","installed":true}]}"#;
        let list = parse_codex_catalog(raw).unwrap();
        let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["visualize", "slack"]);
        assert!(list[0].installed && !list[1].installed);
    }

    #[test]
    fn searches_ranks_and_paginates() {
        let list = Arc::new(parse_claude_catalog(CLAUDE).unwrap());
        let lists = vec![(AgentKind::ClaudeCode, list)];
        let mut q = CatalogQuery {
            agent: None,
            query: "rust".into(),
            marketplace: None,
            sort: CatalogSort::Popular,
            offset: 0,
            limit: 10,
            hide_installed: false,
            refresh: false,
        };
        let (items, total, mps) = filter_page(&lists, &q);
        assert_eq!(total, 2);
        assert_eq!(items[0].name, "rust-lsp", "name match beats description match");
        assert_eq!(mps.iter().map(|m| (m.name.as_str(), m.count)).collect::<Vec<_>>(), [("official", 3), ("dir", 1)]);

        q.query.clear();
        q.hide_installed = true;
        q.limit = 2;
        let (items, total, _) = filter_page(&lists, &q);
        assert_eq!(total, 3);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "rust-lsp", "most installed first");

        q.marketplace = Some("dir".into());
        assert_eq!(filter_page(&lists, &q).1, 1);
    }

    #[test]
    fn builds_install_args_and_parses_marketplaces() {
        assert_eq!(
            build_install_args(AgentKind::ClaudeCode, "demo@official", ExtensionScope::Project).unwrap(),
            vec!["plugin", "install", "demo@official", "--scope", "project"]
        );
        assert_eq!(
            build_install_args(AgentKind::Codex, "slack@remote", ExtensionScope::User).unwrap(),
            vec!["plugin", "add", "slack@remote"]
        );
        assert!(build_install_args(AgentKind::ClaudeCode, "-y", ExtensionScope::User).is_err());
        assert!(validate_marketplace_source("acme/plugins").is_ok());
        assert!(validate_marketplace_source("--evil").is_err());
        assert!(validate_marketplace_source("a b").is_err());

        let claude = parse_claude_marketplaces(
            r#"[{"name":"claude-plugins-official","source":"github","repo":"anthropics/claude-plugins-official"},
                {"name":"roblox","source":"github","repo":"me/roblox","installLocation":"C:\\x"}]"#,
        );
        assert_eq!(claude.len(), 2);
        assert!(!claude[0].can_remove && claude[1].can_remove);
        assert_eq!(claude[1].source.as_deref(), Some("me/roblox"));
        let codex = parse_codex_marketplaces(r#"{"marketplaces":[{"name":"openai-curated","root":"C:\\t"}]}"#);
        assert_eq!(codex[0].path.as_deref(), Some("C:\\t"));
        assert_eq!(
            build_install_args(AgentKind::Antigravity, "gcalendar@antigravity-plugins-official", ExtensionScope::User)
                .unwrap(),
            vec!["plugin", "install", "gcalendar@antigravity-plugins-official"]
        );
    }

    #[test]
    fn parses_agy_marketplace_and_scores_slug() {
        let raw = r#"{
          "name": "antigravity-plugins-official",
          "plugins": [
            {
              "name": "gcalendar",
              "displayName": "Google Calendar",
              "version": "1.2.0",
              "description": "Read and create calendar events",
              "author": { "name": "Google LLC" },
              "repository": { "url": "https://github.com/google/gcalendar.git" },
              "category": "productivity",
              "hasHooks": true
            },
            {
              "name": "stripe-mcp",
              "version": "0.5.0",
              "description": "Stripe billing tools",
              "author": "Stripe",
              "homepage": "https://stripe.com/docs",
              "hasHooks": false
            },
            {
              "name": "unsafe-url",
              "description": "Non-https link ignored",
              "homepage": "http://example.com"
            }
          ]
        }"#;
        let installed = HashSet::from(["gcalendar".to_string()]);
        let list = parse_agy_marketplace(raw, "fallback", &installed).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].id, "gcalendar@antigravity-plugins-official");
        assert_eq!(list[0].name, "Google Calendar");
        assert_eq!(list[0].author.as_deref(), Some("Google LLC"));
        assert_eq!(list[0].source_url.as_deref(), Some("https://github.com/google/gcalendar"));
        assert_eq!(list[0].category.as_deref(), Some("productivity"));
        assert!(list[0].installed, "matches bare slug from agy plugin list");
        assert!(list[0].components.as_ref().is_some_and(|c| c.hooks));

        assert_eq!(list[1].id, "stripe-mcp@antigravity-plugins-official");
        assert_eq!(list[1].name, "stripe-mcp");
        assert_eq!(list[1].author.as_deref(), Some("Stripe"));
        assert_eq!(list[1].source_url.as_deref(), Some("https://stripe.com/docs"));
        assert!(!list[1].installed);
        assert!(list[1].components.is_none());

        assert_eq!(list[2].source_url, None, "non-https URLs are ignored");

        // Searching by slug matches displayName item with full score
        let q = CatalogQuery {
            agent: Some(AgentKind::Antigravity),
            query: "gcalendar".into(),
            marketplace: None,
            sort: CatalogSort::Popular,
            offset: 0,
            limit: 10,
            hide_installed: false,
            refresh: false,
        };
        let lists = vec![(AgentKind::Antigravity, Arc::new(list))];
        let (items, total, _) = filter_page(&lists, &q);
        assert_eq!(total, 1);
        assert_eq!(items[0].name, "Google Calendar");
    }

    #[test]
    fn reads_agy_catalog_and_marketplaces_from_disk() {
        let tmp = std::env::temp_dir().join(format!("neuron-agy-catalog-{}", uuid::Uuid::new_v4().simple()));
        let mp_root = agy_marketplaces_dir(&tmp);
        let official = mp_root.join("antigravity-plugins-official");
        let partners = mp_root.join("antigravity-plugins-partners");
        std::fs::create_dir_all(&official).unwrap();
        std::fs::create_dir_all(&partners).unwrap();
        std::fs::write(
            official.join("marketplace.json"),
            r#"{"name":"antigravity-plugins-official","plugins":[{"name":"gcalendar","displayName":"Google Calendar"}]}"#,
        )
        .unwrap();
        std::fs::write(
            official.join("meta.json"),
            r#"{"url":"https://www.gstatic.com/antigravity/plugins/marketplace.json"}"#,
        )
        .unwrap();
        std::fs::write(
            partners.join("marketplace.json"),
            r#"{"name":"antigravity-plugins-partners","plugins":[{"name":"linear","displayName":"Linear"}]}"#,
        )
        .unwrap();

        let installed = HashSet::from(["linear@antigravity-plugins-partners".to_string()]);
        let items = agy_catalog_from_disk(&tmp, &installed);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "gcalendar@antigravity-plugins-official");
        assert!(!items[0].installed);
        assert_eq!(items[1].id, "linear@antigravity-plugins-partners");
        assert!(items[1].installed);

        let mps = agy_marketplaces_from_disk(&tmp);
        assert_eq!(mps.len(), 2);
        assert_eq!(mps[0].name, "antigravity-plugins-official");
        assert_eq!(mps[0].source.as_deref(), Some("https://www.gstatic.com/antigravity/plugins/marketplace.json"));
        assert!(!mps[0].can_remove);
        assert_eq!(mps[1].name, "antigravity-plugins-partners");
        assert!(!mps[1].can_remove);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn stub_plugin(agent: AgentKind, id: &str, name: &str, mp: &str, install_count: Option<u64>) -> CatalogPlugin {
        CatalogPlugin {
            agent,
            id: id.into(),
            name: name.into(),
            description: String::new(),
            marketplace: mp.into(),
            version: None,
            install_count,
            category: None,
            author: None,
            source_url: None,
            components: None,
            context_tokens: None,
            requires_command: false,
            installed: false,
        }
    }

    #[test]
    fn recommended_sort_preserves_native_order_and_interleaves_agents() {
        let claude = Arc::new(vec![
            stub_plugin(AgentKind::ClaudeCode, "superpowers@dir", "superpowers", "dir", Some(1_000_000)),
            stub_plugin(AgentKind::ClaudeCode, "design@dir", "design", "dir", None),
            stub_plugin(AgentKind::ClaudeCode, "alpha@dir", "alpha", "dir", None),
            stub_plugin(AgentKind::ClaudeCode, "beta@dir", "beta", "dir", None),
        ]);
        let agy = Arc::new(vec![
            stub_plugin(AgentKind::Antigravity, "gcalendar@official", "Google Calendar", "official", None),
            stub_plugin(AgentKind::Antigravity, "aiven@partners", "Aiven", "partners", None),
        ]);
        let codex = Arc::new(vec![
            stub_plugin(AgentKind::Codex, "slack@remote", "slack", "remote", None),
            stub_plugin(AgentKind::Codex, "asana@remote", "asana", "remote", None),
        ]);
        let lists = vec![(AgentKind::ClaudeCode, claude), (AgentKind::Antigravity, agy), (AgentKind::Codex, codex)];

        let q = CatalogQuery {
            agent: None,
            query: String::new(),
            marketplace: None,
            sort: CatalogSort::Popular,
            offset: 0,
            limit: 10,
            hide_installed: false,
            refresh: false,
        };
        let (items, total, _) = filter_page(&lists, &q);
        assert_eq!(total, 8);
        // Sparse install_count (1/4 in Claude) preserves native rank and interleaves agents evenly.
        let ordered: Vec<(AgentKind, &str)> = items.iter().map(|p| (p.agent, p.name.as_str())).collect();
        assert_eq!(
            ordered,
            [
                (AgentKind::ClaudeCode, "superpowers"),
                (AgentKind::Antigravity, "Google Calendar"),
                (AgentKind::Codex, "slack"),
                (AgentKind::ClaudeCode, "design"),
                (AgentKind::Antigravity, "Aiven"),
                (AgentKind::Codex, "asana"),
                (AgentKind::ClaudeCode, "alpha"),
                (AgentKind::ClaudeCode, "beta"),
            ]
        );

        // Name sort produces pure A-Z, distinct from Popular.
        let mut by_name = q.clone();
        by_name.sort = CatalogSort::Name;
        let (alpha_items, _, _) = filter_page(&lists, &by_name);
        let alpha_names: Vec<&str> = alpha_items.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            alpha_names,
            ["Aiven", "alpha", "asana", "beta", "design", "Google Calendar", "slack", "superpowers"]
        );

        // With a search query, relevance comes first and native catalog rank breaks ties.
        let mut search_q = q;
        search_q.query = "a".into();
        let (hits, _, _) = filter_page(&lists, &search_q);
        // Prefix matches on 'a': Aiven (rank 1, agy), asana (rank 1, codex), alpha (rank 2, claude).
        let top3: Vec<&str> = hits.iter().take(3).map(|p| p.name.as_str()).collect();
        assert_eq!(top3, ["Aiven", "asana", "alpha"]);
    }

    #[test]
    fn enriches_claude_directory_entries_and_rejects_unrelated_slug_collisions() {
        let mut list = vec![
            CatalogPlugin {
                source_url: Some("https://github.com/obra/superpowers".into()),
                ..stub_plugin(
                    AgentKind::ClaudeCode,
                    "superpowers@anthropic-plugin-directory",
                    "superpowers",
                    "anthropic-plugin-directory",
                    None,
                )
            },
            CatalogPlugin {
                source_url: Some(
                    "https://github.com/anthropics/claude-plugins-official/tree/HEAD/plugins/frontend-design".into(),
                ),
                ..stub_plugin(
                    AgentKind::ClaudeCode,
                    "frontend-design@anthropic-plugin-directory",
                    "frontend-design",
                    "anthropic-plugin-directory",
                    None,
                )
            },
            CatalogPlugin {
                source_url: Some("https://github.com/anthropics/knowledge-work-plugins/tree/HEAD/data".into()),
                ..stub_plugin(
                    AgentKind::ClaudeCode,
                    "data@anthropic-plugin-directory",
                    "data",
                    "anthropic-plugin-directory",
                    None,
                )
            },
        ];
        let cache = r#"{
          "catalog": {
            "plugins": {
              "superpowers@claude-plugins-official": {
                "unique_installs": 1169209,
                "tokens": { "claude-sonnet": { "always_on": 850 } },
                "components": { "skills": [{}, {}], "commands": [], "agents": [], "mcpServers": [], "lspServers": [], "hooks": [] },
                "marketplace_entry": {
                  "category": "development",
                  "author": { "name": "Jesse Vincent" },
                  "source": { "source": "url", "url": "https://github.com/Obra/superpowers.git" }
                }
              },
              "frontend-design@claude-plugins-official": {
                "unique_installs": 1319975,
                "components": { "skills": [{}], "commands": [], "agents": [], "mcpServers": [], "lspServers": [], "hooks": [] },
                "marketplace_entry": {
                  "category": "design",
                  "author": "Anthropic",
                  "source": "./plugins/frontend-design"
                }
              },
              "data@claude-plugins-official": {
                "unique_installs": 8789,
                "marketplace_entry": {
                  "category": "data",
                  "author": "Astronomer",
                  "source": { "source": "url", "url": "https://github.com/astronomer/agents.git" }
                }
              }
            }
          }
        }"#;

        enrich_claude_from_json(&mut list, cache);

        assert_eq!(list[0].install_count, Some(1_169_209));
        assert_eq!(list[0].context_tokens, Some(850));
        assert_eq!(list[0].category.as_deref(), Some("development"));
        assert_eq!(list[0].author.as_deref(), Some("Jesse Vincent"));
        assert_eq!(list[0].components.as_ref().map(|c| c.skills), Some(2));

        assert_eq!(list[1].install_count, Some(1_319_975));
        assert_eq!(list[1].author.as_deref(), Some("Anthropic"));
        assert_eq!(list[1].category.as_deref(), Some("design"));

        // Different GitHub owner (`anthropics` vs `astronomer`): must not enrich with wrong plugin's metadata.
        assert_eq!(list[2].install_count, None);
        assert_eq!(list[2].author, None);
        assert_eq!(list[2].components, None);
    }
}
