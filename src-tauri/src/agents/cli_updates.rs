//! Update checks for the managed agent CLIs (Claude Code, Codex, Antigravity).
//!
//! Sources (read-only: Neuron only reads the published version number and never downloads or installs a CLI itself):
//! - Claude Code: `https://registry.npmjs.org/@anthropic-ai/claude-code/<channel>` → JSON `version`; `<channel>` =
//!   `autoUpdatesChannel` of `~/.claude/settings.json` (`latest` by default; `stable` lags a few versions behind and
//!   is then what `claude update` installs).
//! - Codex: `https://registry.npmjs.org/@openai/codex/latest` → JSON `version`.
//! - Antigravity: the manifest read by its official installer (`antigravity.google/cli/install.ps1|sh`),
//!   `https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/<platform>.json` →
//!   JSON `{ "version": "1.5.24", "url": …, "sha512": … }`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::agents::access;
use crate::agents::events::AgentKind;
use crate::error::{AppError, AppResult};
use crate::state::{AppState, Shared};
use crate::util::now_ms;

/// A newer version of an agent CLI was found (payload: [`CliUpdateInfo`]); emitted once per agent & version.
pub const CLI_UPDATE_AVAILABLE_EVENT: &str = "cli-updates://available";

const CACHE_KEY: &str = "cli_updates.latest";
const NOTIFIED_KEY: &str = "cli_updates.notified";
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(90);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

/// Installed and latest version of an agent CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CliUpdateInfo {
    pub agent: AgentKind,
    pub label: String,
    /// `None` = not installed (or version unreadable).
    pub installed: Option<String>,
    /// `None` = never checked or source unreachable.
    pub latest: Option<String>,
    pub update_available: bool,
    /// Command run by « Mettre à jour » (shown in the UI).
    pub update_command: String,
    /// When `latest` was fetched (0 = never).
    #[ts(type = "number")]
    pub checked_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedLatest {
    version: String,
    checked_at: i64,
}

fn agy_platform() -> Option<String> {
    let os = match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "darwin",
        "linux" => "linux",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return None,
    };
    Some(format!("{os}_{arch}"))
}

/// Release channel Claude Code updates from: `stable` when `autoUpdatesChannel` says so, `latest` otherwise.
pub fn parse_claude_channel(settings: &[u8]) -> &'static str {
    let settings = serde_json::from_slice::<Value>(settings).ok();
    match settings.as_ref().and_then(|v| v.get("autoUpdatesChannel")).and_then(Value::as_str) {
        Some("stable") => "stable",
        _ => "latest",
    }
}

/// [`parse_claude_channel`] of `<CLAUDE_CONFIG_DIR or ~/.claude>/settings.json`.
async fn claude_channel() -> &'static str {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")));
    let Some(dir) = dir else { return "latest" };
    match tokio::fs::read(dir.join("settings.json")).await {
        Ok(bytes) => parse_claude_channel(&bytes),
        Err(_) => "latest",
    }
}

/// Where the latest version of `agent` is published (`claude_channel`: see [`parse_claude_channel`]).
fn latest_url(agent: AgentKind, claude_channel: &str) -> Option<String> {
    match agent {
        AgentKind::ClaudeCode => Some(format!("https://registry.npmjs.org/@anthropic-ai/claude-code/{claude_channel}")),
        AgentKind::Codex => Some("https://registry.npmjs.org/@openai/codex/latest".into()),
        AgentKind::Antigravity => agy_platform().map(|platform| {
            format!("https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/{platform}.json")
        }),
        AgentKind::Generic => None,
    }
}

/// Extracts a valid version string from an npm registry response or Antigravity manifest.
pub fn parse_latest(body: &Value) -> Option<String> {
    body.get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty() && crate::release::parse_version(v).is_some())
        .map(String::from)
}

async fn fetch_latest(http: &reqwest::Client, agent: AgentKind, claude_channel: &str) -> AppResult<Option<String>> {
    let Some(url) = latest_url(agent, claude_channel) else { return Ok(None) };
    let label = access::label(agent);
    let net_err = |e: reqwest::Error| {
        AppError::Other(crate::tr!(
            "impossible de vérifier la version de {label} ({e})",
            "could not check {label}'s version ({e})"
        ))
    };
    let response = http.get(&url).send().await.map_err(net_err)?.error_for_status().map_err(net_err)?;
    let bytes = response.bytes().await.map_err(net_err)?;
    let body: Value = serde_json::from_slice(&bytes)?;
    Ok(parse_latest(&body))
}

/// True when both versions are known and `latest` is strictly newer than `installed`.
/// Pre-release suffixes are ignored by [`crate::release::parse_version`].
pub fn is_update(installed: Option<&str>, latest: Option<&str>) -> bool {
    match (installed, latest) {
        (Some(inst), Some(lat)) => crate::release::is_newer(lat, inst),
        _ => false,
    }
}

fn build(agent: AgentKind, installed: Option<String>, latest: Option<(String, i64)>) -> CliUpdateInfo {
    let (latest, checked_at) = match latest {
        Some((version, at)) => (Some(version), at),
        None => (None, 0),
    };
    let update_available = is_update(installed.as_deref(), latest.as_deref());
    CliUpdateInfo {
        agent,
        label: access::label(agent).to_string(),
        installed,
        latest,
        update_available,
        update_command: access::update_command(agent).unwrap_or_default(),
        checked_at,
    }
}

fn parse_cache(stored: Option<Value>) -> HashMap<String, CachedLatest> {
    let Some(Value::Object(map)) = stored else { return HashMap::new() };
    map.into_iter()
        .filter_map(|(k, v)| serde_json::from_value::<CachedLatest>(v).ok().map(|entry| (k, entry)))
        .collect()
}

/// Installed and latest version of each managed agent CLI.
/// `refresh = false` never touches the network; `refresh = true` queries the registries in parallel.
pub async fn status(state: &AppState, refresh: bool) -> AppResult<Vec<CliUpdateInfo>> {
    crate::env_path::refresh_path();
    let (v_claude, v_codex, v_agy) = tokio::join!(
        access::installed_version(AgentKind::ClaudeCode),
        access::installed_version(AgentKind::Codex),
        access::installed_version(AgentKind::Antigravity),
    );
    let stored = state.db.call(|c| crate::db::settings::get(c, CACHE_KEY)).await?;
    let mut cache = parse_cache(stored);

    if refresh {
        let http = crate::release::http_client(Some(FETCH_TIMEOUT))?;
        let now = now_ms();
        let channel = claude_channel().await;
        let (r_claude, r_codex, r_agy) = tokio::join!(
            fetch_latest(&http, AgentKind::ClaudeCode, channel),
            fetch_latest(&http, AgentKind::Codex, channel),
            fetch_latest(&http, AgentKind::Antigravity, channel),
        );
        let results = [(AgentKind::ClaudeCode, r_claude), (AgentKind::Codex, r_codex), (AgentKind::Antigravity, r_agy)];
        let mut first_err: Option<AppError> = None;
        let mut any_ok = false;
        let mut cache_changed = false;
        for (agent, res) in results {
            match res {
                Ok(Some(version)) => {
                    any_ok = true;
                    cache_changed = true;
                    cache.insert(agent.as_str().to_string(), CachedLatest { version, checked_at: now });
                }
                Ok(None) => {
                    any_ok = true;
                }
                Err(err) => {
                    tracing::info!(agent = agent.as_str(), %err, "cli update check failed");
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        if !any_ok {
            if let Some(err) = first_err {
                return Err(err);
            }
        }
        if cache_changed {
            let to_save = serde_json::to_value(&cache)?;
            state.db.call(move |c| crate::db::settings::set(c, CACHE_KEY, &to_save)).await?;
        }
    }

    let installed = [(AgentKind::ClaudeCode, v_claude), (AgentKind::Codex, v_codex), (AgentKind::Antigravity, v_agy)];
    let list = installed
        .into_iter()
        .map(|(agent, inst)| {
            let latest = cache.get(agent.as_str()).map(|c| (c.version.clone(), c.checked_at));
            build(agent, inst, latest)
        })
        .collect();
    Ok(list)
}

/// 90 s after start then every 6 h, when `updates.auto_check` is on: checks the CLI registries and emits
/// [`CLI_UPDATE_AVAILABLE_EVENT`] once per agent and version.
pub fn spawn_periodic(state: &Shared) {
    let state = std::sync::Arc::clone(state);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK_DELAY).await;
        loop {
            let auto = state.db.call(|c| crate::app_settings::load(c)).await.map(|s| s.updates.auto_check);
            if auto.unwrap_or(true) {
                match status(&state, true).await {
                    Ok(list) => {
                        for info in list.into_iter().filter(|i| i.update_available) {
                            announce_once(&state, info).await;
                        }
                    }
                    Err(err) => tracing::info!(%err, "cli updates check failed"),
                }
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}

async fn announce_once(state: &Shared, info: CliUpdateInfo) {
    let Some(latest) = info.latest.clone() else { return };
    let key = info.agent.as_str().to_string();
    let stored = state.db.call(|c| crate::db::settings::get(c, NOTIFIED_KEY)).await.ok().flatten();
    let mut map = match stored {
        Some(Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    if map.get(&key).and_then(Value::as_str) == Some(latest.as_str()) {
        return;
    }
    map.insert(key, Value::String(latest.clone()));
    let value = Value::Object(map);
    if let Err(err) = state.db.call(move |c| crate::db::settings::set(c, NOTIFIED_KEY, &value)).await {
        tracing::warn!(%err, "cli update notification not recorded");
    }
    tracing::info!(agent = info.agent.as_str(), installed = ?info.installed, latest = %latest, "cli update available");
    crate::events::emit_local(state.events.as_ref(), CLI_UPDATE_AVAILABLE_EVENT, &info);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_cli_versions() {
        assert!(is_update(Some("2.1.333"), Some("2.1.336")));
        assert!(is_update(Some("0.162.1"), Some("0.174.0")));
        assert!(is_update(Some("1.5.19"), Some("1.5.24")));
        assert!(!is_update(Some("1.5.24"), Some("1.5.24")));
        assert!(!is_update(Some("1.5.25"), Some("1.5.24")));
        assert!(!is_update(None, Some("1.5.24")));
        assert!(!is_update(Some("1.5.24"), None));
        assert!(!is_update(None, None));
        // `release::parse_version` strips pre-release suffixes (`-alpha.2` → `(0, 175, 0)`), so 0.175.0 > 0.174.0.
        assert!(is_update(Some("0.174.0"), Some("0.175.0-alpha.2")));
    }

    #[test]
    fn parses_registry_and_manifest_versions() {
        assert_eq!(
            parse_latest(&json!({"version": "2.1.336", "name": "@anthropic-ai/claude-code"})).as_deref(),
            Some("2.1.336")
        );
        assert_eq!(
            parse_latest(&json!({"version": "1.5.24", "url": "https://example.com/agy.zip", "sha512": "abc"}))
                .as_deref(),
            Some("1.5.24")
        );
        assert_eq!(parse_latest(&json!({})), None);
        assert_eq!(parse_latest(&json!({"version": ""})), None);
        assert_eq!(parse_latest(&json!({"version": "latest"})), None);
    }

    #[test]
    fn reads_claude_update_channel() {
        assert_eq!(parse_claude_channel(br#"{"autoUpdatesChannel": "stable", "model": "opus"}"#), "stable");
        assert_eq!(parse_claude_channel(br#"{"autoUpdatesChannel": "latest"}"#), "latest");
        assert_eq!(parse_claude_channel(br#"{"model": "opus"}"#), "latest");
        assert_eq!(parse_claude_channel(b"not json"), "latest");
        assert_eq!(
            latest_url(AgentKind::ClaudeCode, "stable").as_deref(),
            Some("https://registry.npmjs.org/@anthropic-ai/claude-code/stable")
        );
    }

    #[test]
    fn resolves_agy_platform() {
        let platform = agy_platform().expect("supported platform on test machine");
        assert!(
            platform.starts_with("windows_") || platform.starts_with("linux_") || platform.starts_with("darwin_"),
            "unexpected platform: {platform}"
        );
    }

    #[test]
    fn builds_update_info() {
        let info = build(AgentKind::ClaudeCode, Some("2.1.333".into()), Some(("2.1.336".into(), 1234)));
        assert!(info.update_available);
        assert_eq!(info.label, "Claude Code");
        assert_eq!(info.installed.as_deref(), Some("2.1.333"));
        assert_eq!(info.latest.as_deref(), Some("2.1.336"));
        assert_eq!(info.checked_at, 1234);
        assert!(info.update_command.ends_with(" update"), "got: {}", info.update_command);

        let same = build(AgentKind::Antigravity, Some("1.5.24".into()), Some(("1.5.24".into(), 99)));
        assert!(!same.update_available);
        assert!(same.update_command.ends_with(" update"));

        let never = build(AgentKind::Codex, Some("0.162.1".into()), None);
        assert!(!never.update_available);
        assert_eq!(never.checked_at, 0);
        assert!(never.latest.is_none());
    }

    /// Live registry / manifest check: `cargo test live_cli_updates -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live_cli_updates() {
        let http = crate::release::http_client(Some(FETCH_TIMEOUT)).unwrap();
        for agent in access::MANAGED {
            println!("{:?} => {:?}", agent, fetch_latest(&http, agent, claude_channel().await).await);
        }
    }
}
