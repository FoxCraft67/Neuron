//! Models available per agent, read from the installed CLIs (cached), with static fallbacks.

use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use ts_rs::TS;

use crate::agents::events::AgentKind;
use crate::agents::process::command;

const CACHE_TTL: Duration = Duration::from_secs(600);
const CLI_TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ModelInfo {
    /// Exact id passed to the CLI (`--model` / `-m`).
    pub id: String,
    pub label: String,
    pub hint: Option<String>,
    /// Model vendor for the logo: anthropic | openai | google | other.
    pub vendor: String,
    /// Reasoning levels this model accepts (empty = no reasoning control).
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    /// Model families whose reasoning level is a separate model id (Antigravity: `gemini-4-neon-high`):
    /// effort -> concrete model id. The picker shows the family once and the level picks the variant.
    pub effort_models: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProviderCatalog {
    pub agent: AgentKind,
    pub label: String,
    /// The CLI is installed and answered.
    pub available: bool,
    pub models: Vec<ModelInfo>,
    /// Active CLI default model id when known (e.g. Antigravity's `/model`), so the UI knows
    /// which reasoning levels apply when "Modèle par défaut" is selected.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// Limitations worth showing (e.g. no interactive approvals).
    pub note: Option<String>,
}

static CACHE: Mutex<Option<(Instant, Vec<ProviderCatalog>)>> = Mutex::new(None);

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn vendor_of(id: &str) -> &'static str {
    if id.starts_with("claude") {
        "anthropic"
    } else if id.starts_with("gpt") || id.starts_with("o") || id.starts_with("codex") {
        "openai"
    } else if id.starts_with("gemini") {
        "google"
    } else {
        "other"
    }
}

fn model(id: &str, label: &str, hint: Option<&str>, efforts: &[&str], default_effort: Option<&str>) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        label: label.into(),
        hint: hint.map(str::to_string),
        vendor: vendor_of(id).into(),
        efforts: strings(efforts),
        default_effort: default_effort.map(str::to_string),
        effort_models: None,
    }
}

/// Run `binary args…` and return stdout when it succeeds in time.
pub(crate) async fn run_cli(binary: &str, args: &[&str]) -> Option<String> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let child = command(binary, &args, &std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match tokio::time::timeout(CLI_TIMEOUT, child).await {
        Ok(Ok(out)) if out.status.success() => Some(String::from_utf8_lossy(&out.stdout).into_owned()),
        _ => None,
    }
}

const CLAUDE_EFFORTS: &[&str] = crate::agents::claude::EFFORT_LEVELS;
const CLAUDE_INIT_REQUEST_ID: &str = "neuron-models";
const CLAUDE_INIT_REQUEST: &str =
    r#"{"type":"control_request","request_id":"neuron-models","request":{"subtype":"initialize"}}"#;

fn strip_bracket_suffix(id: &str) -> (&str, Option<&str>) {
    match id.rsplit_once('[') {
        Some((base, rest)) if rest.ends_with(']') && !base.is_empty() && rest.len() > 1 => {
            (base, Some(&rest[..rest.len() - 1]))
        }
        _ => (id, None),
    }
}

fn capitalize_word(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect(),
        None => String::new(),
    }
}

/// Format a Claude model id (`claude-opus-5-6`, `claude-fable-5-2[1m]`, `claude-3-7-sonnet-20250219`) into
/// a readable label (`Claude Opus 5.6`, `Claude Fable 5.2`), falling back to `display_name` for custom ids.
fn format_claude_label(id: &str, display_name: Option<&str>, disambiguate_bracket: bool) -> String {
    let (base, bracket) = strip_bracket_suffix(id.trim());
    let without_date = match base.rsplit_once('-') {
        Some((prefix, tail)) if tail.len() == 8 && tail.chars().all(|c| c.is_ascii_digit()) => prefix,
        _ => base,
    };
    let lower = without_date.to_ascii_lowercase();
    let parsed = lower.strip_prefix("claude-").and_then(|rest| {
        let parts: Vec<&str> = rest.split('-').filter(|p| !p.is_empty()).collect();
        if parts.len() < 2 {
            return None;
        }
        // New naming: `claude-<family>-<major>[-<minor>][-<extra>...]`
        if parts[0].chars().all(|c| c.is_ascii_alphabetic()) && parts[1].chars().all(|c| c.is_ascii_digit()) {
            let family = capitalize_word(parts[0]);
            let (version, extra_start) = if parts.get(2).is_some_and(|p| p.chars().all(|c| c.is_ascii_digit())) {
                (format!("{}.{}", parts[1], parts[2]), 3)
            } else {
                (parts[1].to_string(), 2)
            };
            let mut label = format!("Claude {family} {version}");
            for extra in &parts[extra_start..] {
                label.push(' ');
                label.push_str(&capitalize_word(extra));
            }
            return Some(label);
        }
        // Legacy naming: `claude-<major>[-<minor>]-<family>`
        if parts[0].chars().all(|c| c.is_ascii_digit()) {
            let (version, fam_idx) = if parts.get(1).is_some_and(|p| p.chars().all(|c| c.is_ascii_digit())) {
                (format!("{}.{}", parts[0], parts[1]), 2)
            } else {
                (parts[0].to_string(), 1)
            };
            if let Some(fam) = parts.get(fam_idx)
                && fam.chars().all(|c| c.is_ascii_alphabetic())
                && parts.len() == fam_idx + 1
            {
                return Some(format!("Claude {} {version}", capitalize_word(fam)));
            }
        }
        None
    });

    let mut label = parsed.unwrap_or_else(|| {
        display_name.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| id.to_string())
    });
    if disambiguate_bracket
        && let Some(b) = bracket
        && !label.to_ascii_lowercase().contains(&b.to_ascii_lowercase())
    {
        label.push_str(&format!(" ({})", b.to_ascii_uppercase()));
    }
    label
}

/// Remove a redundant leading `<ShortName> · ` prefix from Claude Code's description when it duplicates `label`.
fn clean_claude_hint(description: Option<&str>, label: &str) -> Option<String> {
    let desc = description?.trim();
    if desc.is_empty() {
        return None;
    }
    let label_lower = label.to_ascii_lowercase();
    if let Some((head, rest)) = desc.split_once(" · ") {
        let head_lower = head.trim().to_ascii_lowercase();
        if !head_lower.is_empty() && (label_lower == head_lower || label_lower.ends_with(&format!(" {head_lower}"))) {
            let rest = rest.trim();
            if !rest.is_empty() {
                return Some(rest.to_string());
            }
        }
    }
    Some(desc.to_string())
}

/// Parse Claude Code's `stream-json` `initialize` `control_response` into `(models, default_model)`.
pub fn parse_claude_models(raw: &str) -> (Vec<ModelInfo>, Option<String>) {
    let entries = raw.lines().rev().find_map(|line| {
        let trimmed = line.trim();
        if !trimmed.contains("\"control_response\"") {
            return None;
        }
        let v = serde_json::from_str::<Value>(trimmed).ok()?;
        if v.get("type").and_then(Value::as_str) != Some("control_response")
            || v.pointer("/response/subtype").and_then(Value::as_str) != Some("success")
        {
            return None;
        }
        v.pointer("/response/response/models").and_then(Value::as_array).cloned()
    });
    let Some(entries) = entries else {
        return (Vec::new(), None);
    };

    struct RawClaudeModel {
        id: String,
        base: String,
        display_name: Option<String>,
        description: Option<String>,
        efforts: Vec<String>,
    }

    let mut default_resolved: Option<String> = None;
    let mut parsed: Vec<RawClaudeModel> = Vec::new();
    let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut base_counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();

    for entry in &entries {
        let Some(value) = entry.get("value").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let resolved = entry.get("resolvedModel").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        if value.eq_ignore_ascii_case("default") {
            if let Some(r) = resolved {
                default_resolved = Some(r.to_string());
            }
            continue;
        }
        let (_, val_bracket) = strip_bracket_suffix(value);
        let id = match (resolved, val_bracket) {
            (Some(r), Some(b)) => {
                let suffix = format!("[{b}]");
                if r.ends_with(&suffix) { r.to_string() } else { format!("{r}{suffix}") }
            }
            (Some(r), None) => r.to_string(),
            (None, _) => value.to_string(),
        };
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        let base = strip_bracket_suffix(&id).0.to_ascii_lowercase();
        *base_counts.entry(base.clone()).or_default() += 1;

        let efforts = if entry.get("supportsEffort").and_then(Value::as_bool) == Some(false) {
            Vec::new()
        } else {
            let listed: Vec<String> = entry
                .get("supportedEffortLevels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if listed.is_empty() { strings(CLAUDE_EFFORTS) } else { listed }
        };

        parsed.push(RawClaudeModel {
            id,
            base,
            display_name: entry.get("displayName").and_then(Value::as_str).map(str::to_string),
            description: entry.get("description").and_then(Value::as_str).map(str::to_string),
            efforts,
        });
    }

    let models: Vec<ModelInfo> = parsed
        .into_iter()
        .map(|m| {
            let disambiguate = base_counts.get(&m.base).copied().unwrap_or(0) > 1;
            let label = format_claude_label(&m.id, m.display_name.as_deref(), disambiguate);
            let hint = clean_claude_hint(m.description.as_deref(), &label);
            ModelInfo {
                id: m.id,
                label,
                hint,
                vendor: "anthropic".into(),
                efforts: m.efforts,
                default_effort: None,
                effort_models: None,
            }
        })
        .collect();

    let default_model = default_resolved.map(|target| {
        models
            .iter()
            .find(|m| m.id == target || strip_bracket_suffix(&m.id).0 == target)
            .map(|m| m.id.clone())
            .unwrap_or(target)
    });

    (models, default_model)
}

/// Ask Claude Code for its live model catalog via `stream-json` `initialize` (0 tokens, no session, no MCP).
async fn run_claude_initialize(binary: &str) -> Option<String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--strict-mcp-config",
        r#"--mcp-config={"mcpServers":{}}"#,
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let mut child = command(binary, &args, &std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;

    let response = tokio::time::timeout(CLI_TIMEOUT, async {
        stdin.write_all(CLAUDE_INIT_REQUEST.as_bytes()).await.ok()?;
        stdin.write_all(b"\n").await.ok()?;
        stdin.flush().await.ok()?;
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if !trimmed.contains("\"control_response\"") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(trimmed) else { continue };
            if v.get("type").and_then(Value::as_str) == Some("control_response")
                && v.pointer("/response/request_id").and_then(Value::as_str) == Some(CLAUDE_INIT_REQUEST_ID)
            {
                return Some(trimmed.to_string());
            }
        }
        None
    })
    .await
    .ok()
    .flatten();

    drop(stdin);
    if tokio::time::timeout(Duration::from_millis(500), child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
    response
}

fn claude_fallback_models() -> Vec<ModelInfo> {
    let entry = |id: &str, label: &str, hint: Option<&str>| ModelInfo {
        id: id.into(),
        label: label.into(),
        hint: hint.map(str::to_string),
        vendor: "anthropic".into(),
        efforts: strings(CLAUDE_EFFORTS),
        default_effort: None,
        effort_models: None,
    };
    vec![
        entry("opus", "Claude Opus", Some(crate::i18n::pick("Le plus capable", "Most capable"))),
        entry("sonnet", "Claude Sonnet", Some(crate::i18n::pick("Équilibré", "Balanced"))),
        entry("haiku", "Claude Haiku", Some(crate::i18n::pick("Rapide et économique", "Fast and cheap"))),
        entry("fable", "Claude Fable", None),
    ]
}

async fn claude() -> ProviderCatalog {
    let bin = crate::agents::claude::quota::binary();
    let (live_models, default_model) =
        run_claude_initialize(&bin).await.map(|raw| parse_claude_models(&raw)).unwrap_or_default();
    let (available, models) = if !live_models.is_empty() {
        (true, live_models)
    } else {
        let installed = run_cli(&bin, &["--version"]).await.is_some();
        (installed, claude_fallback_models())
    };
    ProviderCatalog {
        agent: AgentKind::ClaudeCode,
        label: "Claude Code".into(),
        available,
        models,
        default_model,
        note: None,
    }
}

/// Parse `codex debug models` (JSON catalog): keep listed models.
pub fn parse_codex_models(raw: &str) -> Vec<ModelInfo> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else { return Vec::new() };
    v.get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .filter(|m| m.get("visibility").and_then(Value::as_str) == Some("list"))
                .filter_map(|m| {
                    let id = m.get("slug").and_then(Value::as_str)?;
                    let efforts: Vec<String> = m
                        .get("supported_reasoning_levels")
                        .and_then(Value::as_array)
                        .map(|l| l.iter().filter_map(|r| r.get("effort")?.as_str().map(str::to_string)).collect())
                        .unwrap_or_default();
                    Some(ModelInfo {
                        id: id.into(),
                        label: m.get("display_name").and_then(Value::as_str).unwrap_or(id).into(),
                        hint: m.get("description").and_then(Value::as_str).map(str::to_string),
                        vendor: "openai".into(),
                        efforts,
                        default_effort: m.get("default_reasoning_level").and_then(Value::as_str).map(str::to_string),
                        effort_models: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Top-level `model = "…"` of Codex's `config.toml`.
fn codex_config_model(toml: &str) -> Option<String> {
    toml.lines().map(str::trim).take_while(|l| !l.starts_with('[')).find_map(|l| {
        let value = l.strip_prefix("model")?.trim_start().strip_prefix('=')?.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        value[1..].split(quote).next().map(str::trim).filter(|m| !m.is_empty()).map(str::to_string)
    })
}

async fn codex() -> ProviderCatalog {
    let bin = crate::agents::access::binary_for(AgentKind::Codex).unwrap_or_else(|| "codex".into());
    let models = match run_cli(&bin, &["debug", "models"]).await {
        Some(raw) => parse_codex_models(&raw),
        None => Vec::new(),
    };
    let default_model = match crate::agents::codex::limits::codex_home() {
        Some(home) => tokio::fs::read_to_string(home.join("config.toml")).await.ok(),
        None => None,
    }
    .and_then(|toml| codex_config_model(&toml));
    let available = !models.is_empty() || run_cli(&bin, &["--version"]).await.is_some();
    ProviderCatalog {
        agent: AgentKind::Codex,
        label: "Codex".into(),
        available,
        models,
        default_model,
        note: Some(crate::tr!(
            "Pas d'approbation interactive : la sandbox de Codex décide (lecture seule en mode Plan).",
            "No interactive approval: Codex's sandbox decides (read-only in Plan mode)."
        )),
    }
}

/// Effort suffixes used by Antigravity model ids, weakest first.
const AGY_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// `gemini-4-neon-high` -> (`gemini-4-neon`, `high`); ids without a level suffix -> None.
fn split_level(id: &str) -> Option<(&str, &str)> {
    let (base, level) = id.rsplit_once('-')?;
    AGY_LEVELS.contains(&level).then_some((base, level))
}

/// "Gemini 4 Neon (High)" -> "Gemini 4 Neon".
fn strip_level_label(label: &str) -> String {
    match label.rsplit_once(" (") {
        Some((name, rest)) if rest.ends_with(')') => name.to_string(),
        _ => label.to_string(),
    }
}

/// Parse `agy models` (`id<TAB>Label` lines) and fold per-level variants into one family each:
/// `gemini-4-neon-{low,medium,high,xhigh}` -> "Gemini 4 Neon" with 4 reasoning levels.
/// Models without a level suffix (e.g. `gemini-pro-orchestrator-*`) do not support `--effort` in `agy`.
pub fn parse_agy_models(raw: &str) -> Vec<ModelInfo> {
    let mut families: Vec<ModelInfo> = Vec::new();
    for line in raw.lines() {
        let Some((id, label)) = line.split_once('\t') else { continue };
        let (id, label) = (id.trim(), label.trim());
        if id.is_empty() || id.contains(' ') {
            continue;
        }
        let hint = match vendor_of(id) {
            "anthropic" => Some("Anthropic via Antigravity"),
            "google" => Some("Google"),
            "openai" => Some("OpenAI via Antigravity"),
            _ => None,
        };
        match split_level(id) {
            Some((base, level)) => {
                let idx = match families.iter().position(|f| f.id == base) {
                    Some(i) => i,
                    None => {
                        let mut family = model(base, &strip_level_label(label), hint, &[], None);
                        family.effort_models = Some(BTreeMap::new());
                        families.push(family);
                        families.len() - 1
                    }
                };
                if let Some(map) = families[idx].effort_models.as_mut() {
                    map.insert(level.to_string(), id.to_string());
                }
            }
            // No level suffix: fixed model in `agy` — `--effort` is rejected for these models.
            None => families.push(model(id, label, hint, &[], None)),
        }
    }
    for family in &mut families {
        if let Some(map) = &family.effort_models {
            family.efforts = AGY_LEVELS.iter().filter(|l| map.contains_key(**l)).map(|l| l.to_string()).collect();
            family.default_effort =
                ["medium", "high", "low", "xhigh", "max"].iter().find(|l| map.contains_key(**l)).map(|l| l.to_string());
        }
    }
    families
}

/// Parse `agy --print /model --output-format json` to find the CLI's active default model id.
pub fn parse_agy_default_model(raw: &str) -> Option<String> {
    let v = raw.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok())?;
    if v.get("status").and_then(Value::as_str) != Some("SUCCESS") {
        return None;
    }
    v.pointer("/command/data/id").and_then(Value::as_str).map(str::trim).filter(|id| !id.is_empty()).map(str::to_string)
}

async fn antigravity() -> ProviderCatalog {
    let bin = crate::agents::antigravity::quota::binary();
    let (models_raw, default_raw) =
        tokio::join!(run_cli(&bin, &["models"]), run_cli(&bin, &["--print", "/model", "--output-format", "json"]));
    let models = models_raw.map(|raw| parse_agy_models(&raw)).unwrap_or_default();
    let available = !models.is_empty();
    let default_model = if available { default_raw.and_then(|raw| parse_agy_default_model(&raw)) } else { None };
    ProviderCatalog {
        agent: AgentKind::Antigravity,
        label: "Antigravity".into(),
        available,
        models,
        default_model,
        note: None,
    }
}

/// Forget the cached catalog (a CLI was installed or signed in).
pub fn invalidate() {
    if let Ok(mut guard) = CACHE.lock() {
        *guard = None;
    }
}

/// All providers (cached for 10 min unless `refresh`).
/// The "Generic" provider: one model per CLI configured in Paramètres.
pub fn generic_provider(profiles: &[crate::app_settings::GenericCliProfile]) -> ProviderCatalog {
    ProviderCatalog {
        agent: AgentKind::Generic,
        label: crate::tr!("CLI génériques", "Generic CLIs"),
        available: true,
        models: profiles
            .iter()
            .map(|p| ModelInfo {
                id: p.id.clone(),
                label: p.name.clone(),
                hint: Some(format!("{}{}", p.command, if p.pty { " · PTY" } else { "" })),
                vendor: "other".into(),
                efforts: Vec::new(),
                default_effort: None,
                effort_models: None,
            })
            .collect(),
        default_model: None,
        note: Some(crate::tr!(
            "CLI générique : un processus par message, sans mémoire entre les messages ni demande d'autorisation.",
            "Generic CLI: one process per message, no memory between messages and no permission requests."
        )),
    }
}

/// The last catalog read, however old (naming a model doesn't need a fresh one).
pub async fn known() -> Vec<ProviderCatalog> {
    if cfg!(test) {
        return Vec::new();
    }
    let last = CACHE.lock().ok().and_then(|guard| guard.as_ref().map(|(_, list)| list.clone()));
    match last {
        Some(list) => list,
        None => catalog(false).await,
    }
}

pub async fn catalog(refresh: bool) -> Vec<ProviderCatalog> {
    if !refresh {
        if let Ok(guard) = CACHE.lock() {
            if let Some((at, list)) = guard.as_ref() {
                if at.elapsed() < CACHE_TTL {
                    return list.clone();
                }
            }
        }
    } else {
        crate::env_path::refresh_path();
    }
    let (c, x, a) = tokio::join!(claude(), codex(), antigravity());
    let list = vec![c, x, a];
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((Instant::now(), list.clone()));
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_default_codex_model() {
        let toml = "model_provider = \"x\"\nmodel = \"gpt-6-luna\" # mine\n[profiles.a]\nmodel = \"other\"\n";
        assert_eq!(codex_config_model(toml).as_deref(), Some("gpt-6-luna"));
        assert_eq!(codex_config_model("[profiles.a]\nmodel = \"other\""), None);
    }

    #[test]
    fn parses_cli_listings() {
        let codex = parse_codex_models(
            r#"{"models":[
                {"slug":"gpt-x","display_name":"GPT-X","visibility":"list","default_reasoning_level":"medium",
                 "supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}],"description":"Rapide"},
                {"slug":"hidden","visibility":"hide"}]}"#,
        );
        assert_eq!(codex.len(), 1);
        assert_eq!(codex[0].efforts, ["low", "high"]);
        assert_eq!(codex[0].vendor, "openai");

        let agy = parse_agy_models(concat!(
            "Fetching available models...\n",
            "gemini-4-neon-high\tGemini 4 Neon (High)\n",
            "gemini-4-neon-low\tGemini 4 Neon (Low)\n",
            "gemini-4-neon-xhigh\tGemini 4 Neon (XHigh)\n",
            "gemini-pro-orchestrator-neon\tOrchestrator (Neon)\n",
            "claude-opus-5-5-low\tClaude Opus 5.5 (Low)\n",
            "claude-opus-5-5-high\tClaude Opus 5.5 (High)\n",
        ));
        assert_eq!(agy.len(), 3, "variants folded into families");
        let neon = &agy[0];
        assert_eq!(
            (neon.id.as_str(), neon.label.as_str(), neon.vendor.as_str()),
            ("gemini-4-neon", "Gemini 4 Neon", "google")
        );
        assert_eq!(neon.efforts, ["low", "high", "xhigh"], "ordered weakest first");
        assert_eq!(neon.default_effort.as_deref(), Some("high"));
        assert_eq!(neon.effort_models.as_ref().unwrap()["xhigh"], "gemini-4-neon-xhigh");
        let orchestrator = &agy[1];
        assert!(orchestrator.effort_models.is_none() && orchestrator.efforts.is_empty());
        assert_eq!(agy[2].label, "Claude Opus 5.5");
        assert_eq!(agy[2].vendor, "anthropic");

        assert_eq!(
            parse_agy_default_model(
                r#"{"status":"SUCCESS","command":{"name":"model","data":{"id":"gemini-4-hydrogen-high","effort":"high"}}}"#,
            )
            .as_deref(),
            Some("gemini-4-hydrogen-high"),
        );
        assert_eq!(parse_agy_default_model(r#"{"status":"ERROR","error":"not signed in"}"#), None);
        assert_eq!(parse_agy_default_model("not json"), None);
    }

    #[test]
    fn parses_claude_initialize_models() {
        let raw = concat!(
            r#"{"type":"system","subtype":"ui_invalidate"}"#,
            "\n",
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"neuron-models","response":{"models":["#,
            r#"{"value":"default","resolvedModel":"claude-opus-5-6","displayName":"Default (recommended)","description":"Use the default model (currently Opus 5.6)","supportsEffort":true,"supportedEffortLevels":["low","medium","high","xhigh","max"]},"#,
            r#"{"value":"opus","resolvedModel":"claude-opus-5-6","displayName":"Opus","description":"Opus 5.6 · For complex work · $4/$20 per Mtok","supportsEffort":true,"supportedEffortLevels":["low","medium","high","xhigh","max"]},"#,
            r#"{"value":"claude-fable-5-2[1m]","resolvedModel":"claude-fable-5-2","displayName":"Fable","description":"Fable 5.2 · Most capable for hardest tasks","supportsEffort":true,"supportedEffortLevels":["low","medium","high","xhigh","max"]},"#,
            r#"{"value":"sonnet","resolvedModel":"claude-sonnet-5-6","displayName":"Sonnet","description":"Sonnet 5.6 · Most efficient · $2/$10 per Mtok","supportsEffort":true,"supportedEffortLevels":["low","medium","high"]},"#,
            r#"{"value":"sonnet[1m]","resolvedModel":"claude-sonnet-5-6","displayName":"Sonnet (1M context)","description":"Sonnet 5.6 · Long context","supportsEffort":true,"supportedEffortLevels":["low","medium","high"]},"#,
            r#"{"value":"haiku","resolvedModel":"claude-haiku-5-5-20261001","displayName":"Haiku","description":"Haiku 5.5 · Fastest","supportsEffort":false}"#,
            r#"]}}}"#
        );
        let (models, default_model) = parse_claude_models(raw);
        assert_eq!(default_model.as_deref(), Some("claude-opus-5-6"));
        assert_eq!(models.len(), 5, "default alias excluded, concrete variants kept");

        assert_eq!(models[0].id, "claude-opus-5-6");
        assert_eq!(models[0].label, "Claude Opus 5.6");
        assert_eq!(models[0].hint.as_deref(), Some("For complex work · $4/$20 per Mtok"));
        assert_eq!(models[0].vendor, "anthropic");
        assert_eq!(models[0].efforts, ["low", "medium", "high", "xhigh", "max"]);

        assert_eq!(models[1].id, "claude-fable-5-2[1m]");
        assert_eq!(models[1].label, "Claude Fable 5.2");
        assert_eq!(models[1].hint.as_deref(), Some("Most capable for hardest tasks"));

        assert_eq!(models[2].id, "claude-sonnet-5-6");
        assert_eq!(models[2].label, "Claude Sonnet 5.6");
        assert_eq!(models[2].efforts, ["low", "medium", "high"]);

        assert_eq!(models[3].id, "claude-sonnet-5-6[1m]");
        assert_eq!(models[3].label, "Claude Sonnet 5.6 (1M)");

        assert_eq!(models[4].id, "claude-haiku-5-5-20261001");
        assert_eq!(models[4].label, "Claude Haiku 5.5");
        assert!(models[4].efforts.is_empty(), "supportsEffort=false clears efforts");

        // Error or garbage yields empty list (caller falls back to static aliases).
        assert_eq!(parse_claude_models(r#"{"type":"control_response","response":{"subtype":"error"}}"#).0.len(), 0);
        assert_eq!(parse_claude_models("not json").0.len(), 0);
    }
}
