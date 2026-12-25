//! Slash commands of each provider, for the « / » menu of the message box.
//!
//! - Claude Code: `initialize` control request → `commands` (built-ins, skills, plugins) with descriptions, merged
//!   with Neuron's local commands (`/skills`, `/plugin`, `/doctor`, `/hooks`, `/agents`, `/status`, `/cost`, `/help`).
//! - Antigravity: `agy acp` → `available_commands_update` (built-ins + skills), merged with Neuron's local commands
//!   (`/btw`, `/quota`, `/usage`, `/credits`, `/skills`, `/plugin`, `/mcp`, `/agents`, `/models`, `/changelog`,
//!   `/status`, `/cost`, `/help`).
//! - Codex: `codex exec` has no native slash commands. Neuron offers `/review` (→ `codex exec review`), local
//!   management commands (`/skills`, `/plugin`, `/mcp`, `/doctor`, `/features`, `/usage`, `/status`, `/cost`, `/help`),
//!   Codex skills (`~/.codex/skills`, `~/.agents/skills`, `<cwd>/.agents/skills`, `<cwd>/.codex/skills`), and custom
//!   prompts (`~/.codex/prompts/*.md`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use ts_rs::TS;

use crate::agents::events::AgentKind;
use crate::agents::local_commands;
use crate::agents::process::command;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SlashCommandKind {
    /// Built-in or Neuron command (`/compact`, `/status`, `/help`, `/review`…).
    #[default]
    Command,
    /// Management / inspection command (`/skills`, `/plugin`, `/mcp`, `/doctor`, `/hooks`, `/features`…).
    Manage,
    /// Skill or custom prompt (`/dataviz`, `/roblox-skills:roblox-luau`…).
    Skill,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SlashSubcommand {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub argument_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SlashCommand {
    /// Without the leading slash.
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub argument_hint: Option<String>,
    #[serde(default)]
    pub kind: SlashCommandKind,
    #[serde(default)]
    pub subcommands: Vec<SlashSubcommand>,
}

const LIST_TIMEOUT: Duration = Duration::from_secs(25);
const TTL: Duration = Duration::from_secs(15 * 60);

type CacheKey = (AgentKind, String);
type CacheMap = HashMap<CacheKey, (Instant, Vec<SlashCommand>)>;
static CACHE: Mutex<Option<CacheMap>> = Mutex::new(None);

fn first_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max { format!("{}…", flat.chars().take(max - 1).collect::<String>()) } else { flat }
}

/// Drops cached slash command lists (e.g. after installing/toggling a plugin or reloading skills).
pub fn invalidate(agent: Option<AgentKind>, cwd: Option<&Path>) {
    let Ok(mut guard) = CACHE.lock() else { return };
    let Some(map) = guard.as_mut() else { return };
    let target_cwd = cwd.map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string());
    map.retain(|(a, dir), _| {
        let agent_match = agent.is_none_or(|want| want == *a);
        let cwd_match = target_cwd.as_deref().is_none_or(|want| want == dir);
        !(agent_match && cwd_match)
    });
}

/// Commands for an agent in a working directory (cached 15 min). Local Neuron commands are always included even when
/// the CLI probe times out or is unavailable.
///
/// The cache stores raw CLI-probed entries so changing the app language takes effect immediately without re-spawning
/// the provider CLI.
pub async fn list(agent: AgentKind, cwd: &Path) -> Vec<SlashCommand> {
    let canon = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let key = (agent, canon.display().to_string());
    let cached = CACHE.lock().ok().and_then(|guard| {
        guard.as_ref().and_then(|m| m.get(&key)).filter(|(at, _)| at.elapsed() < TTL).map(|(_, list)| list.clone())
    });
    let probed = match cached {
        Some(list) => list,
        None => {
            let fresh = match agent {
                AgentKind::ClaudeCode => tokio::time::timeout(LIST_TIMEOUT, claude(cwd)).await.ok().flatten(),
                AgentKind::Antigravity => tokio::time::timeout(LIST_TIMEOUT, antigravity(cwd)).await.ok().flatten(),
                AgentKind::Codex => Some(codex(cwd)),
                AgentKind::Generic => Some(Vec::new()),
            };
            // Only cache when the CLI probe succeeded so transient CLI errors retry on the next `/` press.
            match fresh {
                Some(list) => {
                    if let Ok(mut guard) = CACHE.lock() {
                        guard.get_or_insert_with(HashMap::new).insert(key, (Instant::now(), list.clone()));
                    }
                    list
                }
                None => {
                    tracing::warn!(?agent, "slash commands probe unavailable; falling back to local commands");
                    Vec::new()
                }
            }
        }
    };

    // Local commands overwrite CLI entries so Neuron overrides (e.g. `/usage`, `/agents`, `/skills`, `/plugin`) win.
    let mut by_name: HashMap<String, SlashCommand> = HashMap::new();
    for c in probed {
        let localized = localize_command(agent, c);
        by_name.entry(localized.name.clone()).or_insert(localized);
    }
    for c in local_commands::menu_commands(agent) {
        by_name.insert(c.name.clone(), c);
    }

    let mut list: Vec<SlashCommand> = by_name.into_values().collect();
    list.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(&b.name)));
    list
}

/// French descriptions for Antigravity's built-in ACP commands and built-in skills (the `agy` CLI only emits English).
/// Unknown commands and user-installed skills keep their original upstream description.
pub fn antigravity_builtin_fr(name: &str) -> Option<&'static str> {
    match name {
        // Built-in ACP commands
        "goal" => Some("Exécuter jusqu'à ce que l'objectif indiqué soit complètement atteint"),
        "compact" => Some("Compacter la conversation maintenant (résumer l'historique pour libérer le contexte)"),
        "schedule" => Some("Exécuter une instruction de façon récurrente ou après un minuteur unique"),
        "browser" => Some("Invoquer un agent navigateur pour des tâches web"),
        "plan" => Some("Planifier soigneusement avant d'exécuter une tâche"),
        "grill-me" => Some("Me poser des questions pour aligner et affiner un plan"),
        "teamwork" => Some("Invoquer une équipe d'agents pour traiter en autonomie de gros projets"),
        "learn" => Some("Tirer parti des succès ou corrections récents pour créer des skills ou règles réutilisables"),
        "boost" => Some("Invoquer l'orchestrateur multi-agents Boost pour les tâches complexes"),
        "swarm" => Some("(Aperçu · fort quota) Lancer un essaim d'agents travaillant en parallèle sur une même tâche"),
        // Built-in Antigravity skills
        "agy-customizations" => {
            Some("Guide du système de personnalisation Antigravity (skills, règles, plugins, hooks, MCP)")
        }
        "antigravity-guide" => {
            Some("Guide et documentation en direct de Google Antigravity (CLI, modèles, plans, quotas, crédits…)")
        }
        "run-workflow" => Some("Écrire et exécuter un workflow Python orchestrant plusieurs agents avec run_workflow"),
        "automation" => Some("Concevoir, créer, vérifier et dépanner des automatisations planifiées en arrière-plan"),
        "conversations" => {
            Some("Gérer les conversations Antigravity locales par programme (créer, lister, renommer, archiver…)")
        }
        "document_deliverables" => {
            Some("Produire et vérifier des tableurs (.xlsx), documents (.docx), présentations (.pptx) et PDF")
        }
        "generative_ui" => Some("Afficher des widgets HTML interactifs riches dans le chat ou en artefact autonome"),
        "mcp-app-development" => {
            Some("Créer, empaqueter et déboguer des applications MCP interactives pour Antigravity")
        }
        "memory" => Some("Consulter, comprendre, modifier ou supprimer ce que l'agent retient entre les chats"),
        "migrate-agent-settings" => {
            Some("Migrer serveurs MCP, skills, commandes et règles depuis d'autres agents vers un plugin Antigravity")
        }
        "migrate-workflows" => Some("Migrer automatiquement les anciens workflows vers des skills modernes"),
        "permissioned-github" => {
            Some("Bonnes pratiques pour interagir avec GitHub et demander les permissions nécessaires")
        }
        "plugin" => Some("Gérer et créer des plugins Antigravity (skills, agents, règles, MCP et hooks)"),
        "swarm_monitor" => Some("Moniteur interne d'un essaim : détecte les blocages et relance le membre bloquant"),
        "swarm_narrator" => Some("Narrateur interne d'un essaim : maintient à jour la vue d'ensemble"),
        "swarm_pane" => Some("Coordinateur interne d'un essaim : alimente le panneau de vue d'ensemble"),
        "theme" => Some("Créer, personnaliser et empaqueter des plugins de thème d'interface Antigravity"),
        "ui-plugin-navigation" => {
            Some("Découvrir les panneaux de plugins UI pertinents et proposer un raccourci pour les ouvrir")
        }
        _ => None,
    }
}

fn localize_command(agent: AgentKind, mut cmd: SlashCommand) -> SlashCommand {
    match agent {
        AgentKind::Antigravity if !crate::i18n::is_en() => {
            if let Some(fr) = antigravity_builtin_fr(&cmd.name) {
                cmd.description = fr.to_string();
            }
        }
        AgentKind::Codex if cmd.name == "review" => {
            cmd.description = crate::i18n::pick(
                "Revue de code des modifications non commitées (codex exec review), ou selon tes instructions",
                "Code review of uncommitted changes (codex exec review), or following your instructions",
            )
            .into();
        }
        _ => {}
    }
    cmd
}

// ---- Claude Code ------------------------------------------------------------------------------------

fn classify_claude(name: &str) -> SlashCommandKind {
    match name {
        "skills" | "plugin" | "plugins" | "mcp" | "doctor" | "hooks" | "agents" | "list-agents" | "reload-plugins"
        | "reload-skills" | "skill-doctor" | "config" | "import" | "auto-mode-setup" => SlashCommandKind::Manage,
        "advisor" | "autocompact" | "clear" | "color" | "compact" | "context" | "cost" | "effort" | "extra-usage"
        | "fast" | "focus" | "goal" | "heapdump" | "help" | "init" | "insights" | "loop" | "model" | "output-style"
        | "recap" | "rename" | "schedule" | "security-review" | "status" | "ultrareview" | "usage"
        | "usage-credits" => SlashCommandKind::Command,
        _ => SlashCommandKind::Skill,
    }
}

async fn claude(cwd: &Path) -> Option<Vec<SlashCommand>> {
    let binary = std::env::var("NEURON_CLAUDE_BIN").unwrap_or_else(|_| "claude".into());
    let args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--strict-mcp-config",
        "--mcp-config={\"mcpServers\":{}}",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut child =
        command(&binary, &args, cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let pid = child.id();
    let mut stdin = child.stdin.take()?;
    let request =
        json!({ "type": "control_request", "request_id": "neuron-slash", "request": { "subtype": "initialize" } });
    stdin.write_all(format!("{request}\n").as_bytes()).await.ok()?;
    stdin.flush().await.ok()?;
    let mut lines = BufReader::new(child.stdout.take()?).lines();
    let mut found = None;
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if v.get("type").and_then(Value::as_str) != Some("control_response") {
            continue;
        }
        let response = v.pointer("/response/response").or_else(|| v.get("response"));
        found = response.and_then(|r| r.get("commands")).and_then(Value::as_array).map(|cmds| parse_claude(cmds));
        break;
    }
    drop(stdin);
    if let Some(pid) = pid {
        let _ = tokio::task::spawn_blocking(move || crate::agents::kill_process_tree(pid)).await;
    } else {
        let _ = child.kill().await;
    }
    found
}

fn parse_claude(cmds: &[Value]) -> Vec<SlashCommand> {
    cmds.iter()
        .filter_map(|c| {
            let name = c.get("name")?.as_str()?.trim_start_matches('/').to_string();
            // Internal entries (`__remote-workflow`, `workflow-launch-exec`) are not meant for users.
            if name.starts_with("__") || name == "workflow-launch-exec" {
                return None;
            }
            let kind = classify_claude(&name);
            Some(SlashCommand {
                name,
                description: first_line(c.get("description").and_then(Value::as_str).unwrap_or(""), 160),
                argument_hint: c
                    .get("argumentHint")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                kind,
                subcommands: Vec::new(),
            })
        })
        .collect()
}

// ---- Antigravity (ACP) ------------------------------------------------------------------------------

fn classify_acp(name: &str) -> SlashCommandKind {
    match name {
        "goal" | "compact" | "schedule" | "browser" | "plan" | "grill-me" | "teamwork" | "learn" | "boost"
        | "swarm" | "quota" | "usage" | "credits" | "status" | "cost" | "help" | "models" | "changelog" => {
            SlashCommandKind::Command
        }
        "skills" | "plugin" | "plugins" | "mcp" | "agents" => SlashCommandKind::Manage,
        _ => SlashCommandKind::Skill,
    }
}

async fn antigravity(cwd: &Path) -> Option<Vec<SlashCommand>> {
    let binary = std::env::var("NEURON_AGY_BIN").unwrap_or_else(|_| "agy".into());
    let mut child = command(&binary, &["acp".to_string()], cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let pid = child.id();
    let mut stdin = child.stdin.take()?;
    let mut lines = BufReader::new(child.stdout.take()?).lines();
    let send = |v: Value| format!("{v}\n");
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": 1,
        "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
    }});
    stdin.write_all(send(init).as_bytes()).await.ok()?;
    stdin.flush().await.ok()?;
    let mut found = None;
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if v.get("id").and_then(Value::as_i64) == Some(1) {
            if v.get("error").is_some() {
                break;
            }
            let new = json!({ "jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {
                "cwd": cwd.display().to_string(), "mcpServers": [],
            }});
            stdin.write_all(send(new).as_bytes()).await.ok()?;
            stdin.flush().await.ok()?;
            continue;
        }
        if v.get("id").and_then(Value::as_i64) == Some(2) && v.get("error").is_some() {
            break;
        }
        let update = v.pointer("/params/update");
        if update.and_then(|u| u.get("sessionUpdate")).and_then(Value::as_str) == Some("available_commands_update") {
            found =
                update.and_then(|u| u.get("availableCommands")).and_then(Value::as_array).map(|cmds| parse_acp(cmds));
            break;
        }
    }
    drop(stdin);
    if let Some(pid) = pid {
        let _ = tokio::task::spawn_blocking(move || crate::agents::kill_process_tree(pid)).await;
    } else {
        let _ = child.kill().await;
    }
    found
}

fn parse_acp(cmds: &[Value]) -> Vec<SlashCommand> {
    cmds.iter()
        .filter_map(|c| {
            let name = c.get("name")?.as_str()?.trim_start_matches('/').to_string();
            let kind = classify_acp(&name);
            Some(SlashCommand {
                name,
                description: first_line(c.get("description").and_then(Value::as_str).unwrap_or(""), 160),
                argument_hint: c.pointer("/input/hint").and_then(Value::as_str).map(str::to_string),
                kind,
                subcommands: Vec::new(),
            })
        })
        .collect()
}

// ---- Codex --------------------------------------------------------------------------------------

/// A Codex skill folder (`<dir>/<skill>/SKILL.md`) or custom prompt (`~/.codex/prompts/<name>.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub file: PathBuf,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from)
}

/// `name` / `description` from a SKILL.md front matter (`key: value`, or folded `key: >-` + indented lines).
pub fn front_matter(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return out;
    }
    let mut current: Option<String> = None;
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if let Some(key) = &current {
            if line.starts_with(' ') || line.starts_with('\t') {
                let entry = out.entry(key.clone()).or_insert_with(String::new);
                if !entry.is_empty() {
                    entry.push(' ');
                }
                entry.push_str(line.trim());
                continue;
            }
            current = None;
        }
        if let Some((k, v)) = line.split_once(':') {
            let (k, v) = (k.trim().to_string(), v.trim());
            if matches!(v, ">" | ">-" | "|" | "|-") {
                current = Some(k);
            } else {
                out.insert(k, v.trim_matches('"').trim_matches('\'').to_string());
            }
        }
    }
    out
}

/// Strips optional YAML front matter (`---\n...\n---`) from a markdown prompt file.
fn strip_front_matter(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else {
        return text;
    };
    for marker in ["\n---\n", "\n---\r\n", "\r\n---\r\n", "\r\n---\n"] {
        if let Some(pos) = rest.find(marker) {
            return rest[pos + marker.len()..].trim();
        }
    }
    text
}

pub fn codex_skills(cwd: &Path) -> Vec<Skill> {
    let mut dirs = vec![cwd.join(".agents").join("skills"), cwd.join(".codex").join("skills")];
    if let Some(h) = home() {
        dirs.push(h.join(".codex").join("skills"));
        dirs.push(h.join(".agents").join("skills"));
    }
    let mut out: Vec<Skill> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let file = entry.path().join("SKILL.md");
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let fm = front_matter(&text);
            let name = fm.get("name").cloned().unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());
            if out.iter().any(|s| s.name == name) {
                continue; // project skills win over user ones (listed first)
            }
            out.push(Skill { name, description: fm.get("description").cloned().unwrap_or_default(), file });
        }
    }
    out
}

/// Custom Codex slash prompts in `~/.codex/prompts/*.md` (and `<cwd>/.codex/prompts/*.md`).
pub fn codex_prompts(cwd: &Path) -> Vec<Skill> {
    let mut dirs = vec![cwd.join(".codex").join("prompts")];
    if let Some(h) = home() {
        dirs.push(h.join(".codex").join("prompts"));
    }
    let mut out: Vec<Skill> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let file = entry.path();
            if file.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let fm = front_matter(&text);
            let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if stem.is_empty() {
                continue;
            }
            let name = fm.get("name").cloned().unwrap_or(stem);
            if out.iter().any(|p| p.name == name) {
                continue;
            }
            let description = fm.get("description").cloned().unwrap_or_else(|| {
                strip_front_matter(&text)
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("")
                    .trim_start_matches('#')
                    .trim()
                    .to_string()
            });
            out.push(Skill { name, description, file });
        }
    }
    out
}

fn codex(cwd: &Path) -> Vec<SlashCommand> {
    let mut list = vec![SlashCommand {
        name: "review".into(),
        description: crate::i18n::pick(
            "Revue de code des modifications non commitées (codex exec review), ou selon tes instructions",
            "Code review of uncommitted changes (codex exec review), or following your instructions",
        )
        .into(),
        argument_hint: Some("[instructions]".into()),
        kind: SlashCommandKind::Command,
        subcommands: Vec::new(),
    }];
    list.extend(codex_skills(cwd).into_iter().map(|s| SlashCommand {
        description: first_line(&s.description, 160),
        name: s.name,
        argument_hint: None,
        kind: SlashCommandKind::Skill,
        subcommands: Vec::new(),
    }));
    list.extend(codex_prompts(cwd).into_iter().map(|p| SlashCommand {
        description: first_line(&p.description, 160),
        name: p.name,
        argument_hint: None,
        kind: SlashCommandKind::Skill,
        subcommands: Vec::new(),
    }));
    list
}

/// What a Codex turn starting with « / » becomes.
#[derive(Debug, Clone, PartialEq)]
pub enum CodexSlash {
    /// `/review [instructions]` → `codex exec review`.
    Review(Option<String>),
    /// `/<skill|prompt> args` → explicit instruction or expanded custom prompt.
    Prompt(String),
}

pub fn codex_rewrite(cwd: &Path, text: &str) -> Option<CodexSlash> {
    let rest = text.trim_start().strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(n, a)| (n, a.trim()));
    if name == "review" {
        return Some(CodexSlash::Review((!args.is_empty()).then(|| args.to_string())));
    }
    if let Some(skill) = codex_skills(cwd).into_iter().find(|s| s.name == name) {
        let task = if args.is_empty() {
            crate::i18n::pick("la tâche en cours", "the current task").to_string()
        } else {
            args.to_string()
        };
        let file = skill.file.display();
        return Some(CodexSlash::Prompt(crate::tr!(
            "${name} — Applique le skill « {name} » (instructions : {file}) pour : {task}",
            "${name} — Apply the « {name} » skill (instructions: {file}) to: {task}"
        )));
    }
    let prompt = codex_prompts(cwd).into_iter().find(|p| p.name == name)?;
    let raw = std::fs::read_to_string(&prompt.file).ok()?;
    let body = strip_front_matter(&raw);
    let expanded = if body.contains("$ARGUMENTS") {
        body.replace("$ARGUMENTS", args)
    } else if args.is_empty() {
        body.to_string()
    } else {
        format!("{body}\n\n{args}")
    };
    Some(CodexSlash::Prompt(expanded))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_front_matter() {
        let fm = front_matter(
            "---\nname: run-workflow\ndescription: >-\n  How to write\n  a workflow.\nother: x\n---\n# Body",
        );
        assert_eq!(fm["name"], "run-workflow");
        assert_eq!(fm["description"], "How to write a workflow.");
        assert_eq!(fm["other"], "x");
        assert!(front_matter("# no front matter").is_empty());
    }

    #[test]
    fn claude_and_acp_lists_and_kinds() {
        let c: Vec<Value> = serde_json::from_str(
            r#"[{"name":"compact","description":"Clear history\n but keep a summary","argumentHint":"<instructions>"},
                {"name":"mcp","description":"Manage MCP servers"},
                {"name":"roblox-skills:roblox-luau","description":"Luau skill"},
                {"name":"__remote-workflow","description":"internal"}]"#,
        )
        .unwrap();
        let list = parse_claude(&c);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].description, "Clear history but keep a summary");
        assert_eq!(list[0].argument_hint.as_deref(), Some("<instructions>"));
        assert_eq!(list[0].kind, SlashCommandKind::Command);
        assert_eq!(list[1].kind, SlashCommandKind::Manage);
        assert_eq!(list[2].kind, SlashCommandKind::Skill);

        let a: Vec<Value> = serde_json::from_str(
            r#"[{"name":"goal","description":"Run until done","input":{"hint":"objectif"}},
                {"name":"run-workflow","description":"Workflow skill"},
                {"name":"custom-skill","description":"User custom skill"}]"#,
        )
        .unwrap();
        let acp = parse_acp(&a);
        assert_eq!(acp[0].argument_hint.as_deref(), Some("objectif"));
        assert_eq!(acp[0].kind, SlashCommandKind::Command);
        assert_eq!(acp[1].kind, SlashCommandKind::Skill);

        // Default test language is French: built-in Antigravity commands & skills get French descriptions,
        // while unknown / user skills keep their upstream description.
        let loc_goal = localize_command(AgentKind::Antigravity, acp[0].clone());
        assert_eq!(loc_goal.description, antigravity_builtin_fr("goal").unwrap());
        let loc_wf = localize_command(AgentKind::Antigravity, acp[1].clone());
        assert_eq!(loc_wf.description, antigravity_builtin_fr("run-workflow").unwrap());
        let loc_custom = localize_command(AgentKind::Antigravity, acp[2].clone());
        assert_eq!(loc_custom.description, "User custom skill");
    }

    #[test]
    fn all_known_acp_native_commands_have_french_descriptions() {
        for name in [
            "goal",
            "compact",
            "schedule",
            "browser",
            "plan",
            "grill-me",
            "teamwork",
            "learn",
            "boost",
            "swarm",
            "agy-customizations",
            "antigravity-guide",
            "run-workflow",
        ] {
            assert!(antigravity_builtin_fr(name).is_some(), "missing French description for /{name}");
        }
    }

    #[test]
    fn codex_review_skills_and_prompts() {
        let cwd = std::env::temp_dir().join(format!("neuron-slash-{}", uuid::Uuid::new_v4().simple()));
        let skill = cwd.join(".agents").join("skills").join("lint-fix");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "---\nname: lint-fix\ndescription: Fix lint errors\n---\n").unwrap();

        let prompts = cwd.join(".codex").join("prompts");
        std::fs::create_dir_all(&prompts).unwrap();
        std::fs::write(
            prompts.join("explain.md"),
            "---\ndescription: Explain a symbol\n---\nExplain in detail: $ARGUMENTS",
        )
        .unwrap();

        assert_eq!(codex_rewrite(&cwd, "/review"), Some(CodexSlash::Review(None)));
        assert_eq!(codex_rewrite(&cwd, "/review  focus perf"), Some(CodexSlash::Review(Some("focus perf".into()))));
        match codex_rewrite(&cwd, "/lint-fix src/main.rs") {
            Some(CodexSlash::Prompt(p)) => {
                assert!(p.starts_with("$lint-fix") && p.contains("SKILL.md") && p.ends_with("src/main.rs"))
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            codex_rewrite(&cwd, "/explain AppState"),
            Some(CodexSlash::Prompt("Explain in detail: AppState".into()))
        );
        assert_eq!(codex_rewrite(&cwd, "/unknown x"), None);
        assert_eq!(codex_rewrite(&cwd, "pas une commande"), None);
        assert!(codex(&cwd).iter().any(|c| c.name == "lint-fix"));
        assert!(codex(&cwd).iter().any(|c| c.name == "explain"));
        let _ = std::fs::remove_dir_all(cwd);
    }

    #[test]
    fn deserializes_legacy_slash_command() {
        let legacy = r#"{"name":"compact","description":"Summarize","argumentHint":null}"#;
        let cmd: SlashCommand = serde_json::from_str(legacy).unwrap();
        assert_eq!(cmd.kind, SlashCommandKind::Command);
        assert!(cmd.subcommands.is_empty());
    }
}
