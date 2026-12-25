//! Local slash commands handled directly by Neuron (0 token, no model turn).
//!
//! Covers interactive-TUI-only commands that headless CLIs hide or refuse (`/skills`, `/plugin`, `/doctor`, `/hooks`,
//! `/agents`, `/mcp` for agy/codex, `/features`, `/usage` for codex, `/quota` for agy, plus common `/status`, `/cost`,
//! `/help`). Outputs render in the chat's `CommandOutput` card (Markdown or quota meters).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::agents::access;
use crate::agents::antigravity::quota;
use crate::agents::events::AgentKind;
use crate::agents::process::{command, spawn_error};
use crate::agents::slash::{self, SlashCommand, SlashCommandKind, SlashSubcommand};
use crate::db::threads::ThreadRuntime;
use crate::db::{Db, providers, threads};
use crate::error::{AppError, AppResult};
use crate::events::EventSink;
use crate::util::now_ms;

const CLI_TIMEOUT: Duration = Duration::from_secs(60);

/// A matched local slash command ready to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalCommand {
    /// Canonical name without leading slash (e.g. `plugin`, `skills`, `quota`).
    pub name: String,
    /// Parsed arguments following the command name.
    pub args: Vec<String>,
    /// True when the command installs/removes/toggles plugins, MCP servers or feature flags.
    pub mutates: bool,
    /// True when the command can change the provider's slash command list (triggers cache invalidation).
    pub invalidates_slash: bool,
}

fn claude_bin() -> String {
    std::env::var("NEURON_CLAUDE_BIN").unwrap_or_else(|_| "claude".into())
}

fn codex_bin() -> String {
    std::env::var("NEURON_CODEX_BIN").unwrap_or_else(|_| "codex".into())
}

fn agy_bin() -> String {
    quota::binary()
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from)
}

/// Splits command arguments like a minimal shell (supports `"..."` and `'...'` quotes).
pub fn split_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();
    let mut has_token = false;

    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => {
                quote = None;
            }
            Some('"') if c == '\\' => {
                if let Some(&next) = chars.peek()
                    && matches!(next, '"' | '\\')
                {
                    current.push(next);
                    chars.next();
                } else {
                    current.push(c);
                }
            }
            Some(_) => current.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                has_token = true;
            }
            None if c.is_whitespace() => {
                if has_token {
                    out.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            None => {
                current.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        out.push(current);
    }
    out
}

/// Removes ANSI CSI/OSC escape sequences so CLI output reads cleanly in Markdown / `<pre>`.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            if c != '\r' {
                out.push(c);
            }
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                for ch in chars.by_ref() {
                    if ('@'..='~').contains(&ch) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(ch) = chars.next() {
                    if ch == '\x07' {
                        break;
                    }
                    if ch == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

/// Returns true if `text` is a local slash command that mutates host config (plugins, MCP, feature flags).
/// Used by remote RPC dispatch to require `AccessLevel::Full`.
pub fn is_mutating_slash(text: &str) -> bool {
    let Some((name, args)) = parse_slash_head(text) else {
        return false;
    };
    let sub = args.first().map(String::as_str).unwrap_or("");
    let sub2 = args.get(1).map(String::as_str).unwrap_or("");
    match name.as_str() {
        "plugin" | "plugins" => {
            if matches!(
                sub,
                "install"
                    | "i"
                    | "add"
                    | "uninstall"
                    | "remove"
                    | "rm"
                    | "enable"
                    | "disable"
                    | "update"
                    | "import"
                    | "prune"
                    | "autoremove"
            ) {
                return true;
            }
            sub == "marketplace" && matches!(sub2, "add" | "remove" | "rm" | "update" | "upgrade")
        }
        "mcp" => matches!(sub, "add" | "remove" | "rm" | "enable" | "disable" | "login" | "logout"),
        "features" => matches!(sub, "enable" | "disable"),
        _ => false,
    }
}

fn parse_slash_head(text: &str) -> Option<(String, Vec<String>)> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix('/')?;
    if rest.is_empty() || rest.starts_with('/') {
        return None;
    }
    let (raw_name, tail) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(n, a)| (n, a.trim()));
    if raw_name.is_empty() {
        return None;
    }
    Some((raw_name.to_lowercase(), split_args(tail)))
}

/// Matches a user message against the local slash commands supported for `agent`.
pub fn match_command(agent: AgentKind, text: &str) -> Option<LocalCommand> {
    let (raw_name, args) = parse_slash_head(text)?;
    let name = match raw_name.as_str() {
        "plugins" => "plugin".to_string(),
        other => other.to_string(),
    };

    let supported = match (agent, name.as_str()) {
        // Common to all agents (including generic CLIs).
        (_, "status" | "cost" | "help") => true,
        // Antigravity quota commands (exact match, no arguments).
        (AgentKind::Antigravity, "quota" | "usage" | "credits") => args.is_empty(),
        // Skills & plugins for the three managed agents.
        (AgentKind::ClaudeCode | AgentKind::Antigravity | AgentKind::Codex, "skills" | "plugin") => true,
        // Claude Code TUI-only commands bridged via CLI or config files.
        (AgentKind::ClaudeCode, "doctor" | "hooks" | "agents") => true,
        // Antigravity CLI subcommands.
        (AgentKind::Antigravity, "mcp" | "agents" | "models" | "changelog") => true,
        // Codex CLI subcommands & stored quota usage.
        (AgentKind::Codex, "mcp" | "doctor" | "features" | "usage") => true,
        _ => false,
    };
    if !supported {
        return None;
    }

    let mutates = is_mutating_slash(text);
    let invalidates_slash = mutates && matches!(name.as_str(), "plugin" | "mcp");
    Some(LocalCommand { name, args, mutates, invalidates_slash })
}

/// `/btw <question>` (Claude Code, Antigravity): the question, possibly empty. Asked apart from the turn, see
/// `AgentRegistry::ask_side_question`.
pub fn side_question(agent: AgentKind, text: &str) -> Option<String> {
    let rest = text.trim().strip_prefix('/')?;
    let (name, question) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    (matches!(agent, AgentKind::ClaudeCode | AgentKind::Antigravity) && name.eq_ignore_ascii_case("btw"))
        .then(|| question.trim().to_string())
}

/// Commands the CLI session answers itself, but only once the current turn is over: while the agent works, Neuron runs
/// them in a separate process so that the answer comes at once.
pub fn match_while_busy(agent: AgentKind, text: &str) -> Option<LocalCommand> {
    let (name, args) = parse_slash_head(text)?;
    (agent == AgentKind::ClaudeCode && name == "usage" && args.is_empty()).then_some(LocalCommand {
        name,
        args,
        mutates: false,
        invalidates_slash: false,
    })
}

/// True when a native CLI slash command (sent to the agent) can alter the available slash commands.
pub fn native_command_invalidates_slash(text: &str) -> bool {
    parse_slash_head(text).is_some_and(|(name, _)| matches!(name.as_str(), "reload-plugins" | "reload-skills"))
}

fn sub(name: &str, fr: &'static str, en: &'static str, hint: Option<&str>) -> SlashSubcommand {
    SlashSubcommand {
        name: name.into(),
        description: crate::i18n::pick(fr, en).into(),
        argument_hint: hint.map(str::to_string),
    }
}

fn cmd(
    name: &str,
    fr: &'static str,
    en: &'static str,
    hint: Option<&str>,
    kind: SlashCommandKind,
    subcommands: Vec<SlashSubcommand>,
) -> SlashCommand {
    SlashCommand {
        name: name.into(),
        description: crate::i18n::pick(fr, en).into(),
        argument_hint: hint.map(str::to_string),
        kind,
        subcommands,
    }
}

/// Catalog of local slash commands advertised in the `/` menu for `agent`.
pub fn menu_commands(agent: AgentKind) -> Vec<SlashCommand> {
    use SlashCommandKind::{Command, Manage};

    let mut list = vec![
        cmd(
            "status",
            "État du chat (agent, version, modèle, dossier, session)",
            "Chat status (agent, version, model, folder, session)",
            None,
            Command,
            Vec::new(),
        ),
        cmd(
            "cost",
            "Tokens et coût estimé du chat courant",
            "Tokens and estimated cost of the current chat",
            None,
            Command,
            Vec::new(),
        ),
        cmd(
            "help",
            "Liste résumée des commandes disponibles pour cet agent",
            "Summary of available commands for this agent",
            None,
            Command,
            Vec::new(),
        ),
    ];

    if agent == AgentKind::Generic {
        return list;
    }

    list.push(cmd(
        "skills",
        "Lister les skills chargés (projet, utilisateur, plugins)",
        "List loaded skills (project, user, plugins)",
        Some(crate::i18n::pick("[filtre]", "[filter]")),
        Manage,
        Vec::new(),
    ));

    if matches!(agent, AgentKind::ClaudeCode | AgentKind::Antigravity) {
        list.push(cmd(
            "btw",
            "Poser une question à part, sans interrompre le travail en cours",
            "Ask a side question without interrupting the current work",
            Some("<question>"),
            Command,
            Vec::new(),
        ));
    }

    match agent {
        AgentKind::ClaudeCode => {
            list.push(cmd(
                "plugin",
                "Gérer les plugins Claude Code (liste, activer, installer, marketplace…)",
                "Manage Claude Code plugins (list, enable, install, marketplace…)",
                Some("[list|enable|disable|install|uninstall|update|details|marketplace]"),
                Manage,
                vec![
                    sub("list", "Lister les plugins installés", "List installed plugins", None),
                    sub("enable", "Activer un plugin", "Enable a plugin", Some("<plugin>")),
                    sub("disable", "Désactiver un plugin", "Disable a plugin", Some("<plugin>")),
                    sub("install", "Installer un plugin", "Install a plugin", Some("<plugin[@marketplace]>")),
                    sub("uninstall", "Désinstaller un plugin", "Uninstall a plugin", Some("<plugin>")),
                    sub("update", "Mettre à jour un plugin", "Update a plugin", Some("<plugin>")),
                    sub(
                        "details",
                        "Composants et coût tokens d'un plugin",
                        "Plugin inventory and token cost",
                        Some("<plugin>"),
                    ),
                    sub(
                        "marketplace",
                        "Gérer les marketplaces (list, add, remove, update)",
                        "Manage marketplaces (list, add, remove, update)",
                        Some("[list|add|remove|update]"),
                    ),
                    sub("prune", "Nettoyer les dépendances inutilisées", "Remove unused dependencies", None),
                ],
            ));
            list.push(cmd(
                "doctor",
                "Diagnostic de l'installation Claude Code",
                "Check the health of your Claude Code installation",
                None,
                Manage,
                Vec::new(),
            ));
            list.push(cmd(
                "hooks",
                "Afficher les hooks configurés (utilisateur et projet)",
                "Show configured hooks (user and project)",
                None,
                Manage,
                Vec::new(),
            ));
            list.push(cmd(
                "agents",
                "Lister les sous-agents configurés (.claude/agents) et sessions en arrière-plan",
                "List configured subagents (.claude/agents) and background sessions",
                None,
                Manage,
                Vec::new(),
            ));
        }
        AgentKind::Antigravity => {
            for (name, fr, en) in quota::LOCAL_COMMANDS {
                list.push(cmd(name, fr, en, None, Command, Vec::new()));
            }
            list.push(cmd(
                "plugin",
                "Gérer les plugins Antigravity (liste, installer, activer, importer…)",
                "Manage Antigravity plugins (list, install, enable, import…)",
                Some("[list|install|uninstall|enable|disable|import]"),
                Manage,
                vec![
                    sub("list", "Lister les plugins installés", "List installed plugins", None),
                    sub(
                        "install",
                        "Installer un plugin",
                        "Install a plugin",
                        Some(crate::i18n::pick("<cible>", "<target>")),
                    ),
                    sub(
                        "uninstall",
                        "Désinstaller un plugin",
                        "Uninstall a plugin",
                        Some(crate::i18n::pick("<nom>", "<name>")),
                    ),
                    sub("enable", "Activer un plugin", "Enable a plugin", Some(crate::i18n::pick("<nom>", "<name>"))),
                    sub(
                        "disable",
                        "Désactiver un plugin",
                        "Disable a plugin",
                        Some(crate::i18n::pick("<nom>", "<name>")),
                    ),
                    sub(
                        "import",
                        "Importer des plugins depuis gemini ou claude",
                        "Import plugins from gemini or claude",
                        Some("[claude|gemini]"),
                    ),
                ],
            ));
            list.push(cmd(
                "mcp",
                "Gérer les serveurs MCP Antigravity",
                "Manage Antigravity MCP servers",
                Some("[list|enable|disable|add|remove]"),
                Manage,
                vec![
                    sub("list", "Lister les serveurs MCP", "List configured MCP servers", None),
                    sub(
                        "enable",
                        "Activer un serveur MCP",
                        "Enable an MCP server",
                        Some(crate::i18n::pick("<nom>", "<name>")),
                    ),
                    sub(
                        "disable",
                        "Désactiver un serveur MCP",
                        "Disable an MCP server",
                        Some(crate::i18n::pick("<nom>", "<name>")),
                    ),
                    sub(
                        "add",
                        "Ajouter ou modifier un serveur MCP",
                        "Add or update an MCP server",
                        Some(crate::i18n::pick("<nom> <cmd|url>", "<name> <cmd|url>")),
                    ),
                    sub(
                        "remove",
                        "Supprimer un serveur MCP",
                        "Remove an MCP server",
                        Some(crate::i18n::pick("<nom>", "<name>")),
                    ),
                ],
            ));
            list.push(cmd(
                "agents",
                "Lister les agents Antigravity disponibles",
                "List available Antigravity agents",
                None,
                Manage,
                Vec::new(),
            ));
            list.push(cmd(
                "models",
                "Lister les modèles Antigravity disponibles",
                "List available Antigravity models",
                None,
                Command,
                Vec::new(),
            ));
            list.push(cmd(
                "changelog",
                "Notes de version d'Antigravity CLI",
                "Antigravity CLI changelog and release notes",
                None,
                Command,
                Vec::new(),
            ));
        }
        AgentKind::Codex => {
            list.push(cmd(
                "usage",
                "Quotas Codex connus (fenêtres 5 h et hebdomadaire)",
                "Known Codex quotas (5-hour and weekly windows)",
                None,
                Command,
                Vec::new(),
            ));
            list.push(cmd(
                "plugin",
                "Gérer les plugins Codex (liste, installer, retirer, marketplace)",
                "Manage Codex plugins (list, add, remove, marketplace)",
                Some("[list|add|remove|marketplace]"),
                Manage,
                vec![
                    sub("list", "Lister les plugins installés", "List installed plugins", Some("[--available]")),
                    sub("add", "Installer un plugin", "Install a plugin", Some("<plugin>")),
                    sub("remove", "Désinstaller un plugin", "Uninstall a plugin", Some("<plugin>")),
                    sub(
                        "marketplace",
                        "Gérer les marketplaces (list, add, remove, upgrade)",
                        "Manage marketplaces (list, add, remove, upgrade)",
                        Some("[list|add|remove|upgrade]"),
                    ),
                ],
            ));
            list.push(cmd(
                "mcp",
                "Gérer les serveurs MCP Codex",
                "Manage Codex MCP servers",
                Some("[list|get|add|remove]"),
                Manage,
                vec![
                    sub("list", "Lister les serveurs MCP", "List configured MCP servers", None),
                    sub("get", "Détails d'un serveur MCP", "Show MCP server details", Some("<name>")),
                    sub("add", "Ajouter un serveur MCP", "Add an MCP server", Some("<name> <args…>")),
                    sub("remove", "Supprimer un serveur MCP", "Remove an MCP server", Some("<name>")),
                ],
            ));
            list.push(cmd(
                "doctor",
                "Diagnostic de l'installation Codex",
                "Diagnose local Codex installation, config and auth",
                Some("[--summary|--network-only]"),
                Manage,
                vec![
                    sub("--summary", "Affichage condensé", "Summary rows only", None),
                    sub("--network-only", "Vérifications réseau uniquement", "Network checks only", None),
                ],
            ));
            list.push(cmd(
                "features",
                "Lister ou activer les feature flags Codex",
                "List or toggle Codex feature flags",
                Some("[list|enable|disable]"),
                Manage,
                vec![
                    sub("list", "Lister les feature flags", "List known features", None),
                    sub(
                        "enable",
                        "Activer un flag dans config.toml",
                        "Enable a feature in config.toml",
                        Some("<feature>"),
                    ),
                    sub(
                        "disable",
                        "Désactiver un flag dans config.toml",
                        "Disable a feature in config.toml",
                        Some("<feature>"),
                    ),
                ],
            ));
        }
        AgentKind::Generic => {}
    }

    list
}

/// Runs a matched local slash command and returns the rendered text (Markdown or quota meters).
pub async fn run(db: &Db, events: &Arc<dyn EventSink>, rt: &ThreadRuntime, cmd: &LocalCommand) -> AppResult<String> {
    let cwd = rt.cwd.as_deref().map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(std::env::temp_dir);

    let out = match (rt.agent, cmd.name.as_str()) {
        (AgentKind::Antigravity, "quota" | "usage" | "credits") => {
            let result = quota::run(&cmd.name, &cwd).await?;
            let windows = if cmd.name == "credits" { Vec::new() } else { quota::windows(&result) };
            quota::store(db, events.as_ref(), windows).await;
            Ok(quota::render(&cmd.name, &result, now_ms()))
        }
        (_, "status") => render_status(db, rt, &cwd).await,
        (_, "cost") => render_cost(db, rt).await,
        (_, "help") => render_help(rt.agent, &cwd).await,
        (agent, "skills") => render_skills(agent, &cwd, cmd.args.first().map(String::as_str)).await,
        (agent, "plugin") => run_plugin(agent, &cwd, &cmd.args).await,
        (AgentKind::Antigravity | AgentKind::Codex, "mcp") => run_mcp(rt.agent, &cwd, &cmd.args).await,
        (AgentKind::ClaudeCode, "doctor") => run_cli(&claude_bin(), &["doctor".into()], &cwd).await,
        (AgentKind::Codex, "doctor") => {
            let mut cli_args = vec!["doctor".to_string(), "--no-color".to_string()];
            for a in &cmd.args {
                if matches!(a.as_str(), "--summary" | "--network-only" | "--all" | "--ascii") {
                    cli_args.push(a.clone());
                }
            }
            run_cli(&codex_bin(), &cli_args, &cwd).await
        }
        (AgentKind::ClaudeCode, "usage") => crate::agents::claude::quota::run_for_chat(db, events.as_ref()).await,
        (AgentKind::ClaudeCode, "hooks") => Ok(render_claude_hooks(&cwd)),
        (AgentKind::ClaudeCode, "agents") => render_claude_agents(&cwd).await,
        (AgentKind::Antigravity, "agents") => run_cli(&agy_bin(), &["agents".into()], &cwd).await,
        (AgentKind::Antigravity, "models") => run_cli(&agy_bin(), &["models".into()], &cwd).await,
        (AgentKind::Antigravity, "changelog") => run_cli(&agy_bin(), &["changelog".into()], &cwd).await,
        (AgentKind::Codex, "features") => run_codex_features(&cwd, &cmd.args).await,
        (AgentKind::Codex, "usage") => render_codex_usage(db).await,
        _ => Err(AppError::Invalid(crate::tr!(
            "commande locale non prise en charge : /{}",
            "unsupported local command: /{}",
            cmd.name
        ))),
    };

    if out.is_ok() && cmd.invalidates_slash {
        slash::invalidate(Some(rt.agent), None);
    }
    out
}

/// Runs a CLI binary non-interactively (closed stdin, `NO_COLOR=1`, bounded timeout) and returns clean text.
async fn run_cli(bin: &str, args: &[String], cwd: &Path) -> AppResult<String> {
    let mut c = command(bin, args, cwd);
    c.env("NO_COLOR", "1").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = c.spawn().map_err(|e| spawn_error(bin, e))?;
    let output = tokio::time::timeout(CLI_TIMEOUT, child.wait_with_output()).await.map_err(|_| {
        let secs = CLI_TIMEOUT.as_secs();
        AppError::Other(crate::tr!("« {bin} » n'a pas répondu en {secs} s", "“{bin}” did not answer within {secs} s"))
    })??;
    let stdout = strip_ansi(&String::from_utf8_lossy(&output.stdout)).trim().to_string();
    let stderr = strip_ansi(&String::from_utf8_lossy(&output.stderr)).trim().to_string();
    if !output.status.success() {
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exit {}", output.status.code().unwrap_or(1))
        };
        return Err(AppError::Other(detail));
    }
    if !stdout.is_empty() {
        Ok(stdout)
    } else if !stderr.is_empty() {
        Ok(stderr)
    } else {
        Ok(crate::tr!("Terminé.", "Done."))
    }
}

// ---- /status & /cost & /help ------------------------------------------------------------------------

async fn render_status(db: &Db, rt: &ThreadRuntime, cwd: &Path) -> AppResult<String> {
    let tid = rt.id.clone();
    let summary = db.call(move |c| threads::get(c, &tid)).await?;
    let access_info = access::list(false).await.into_iter().find(|a| a.agent == rt.agent);

    let mut lines = Vec::new();
    let agent_label = access_info.as_ref().map(|a| a.label.as_str()).unwrap_or(rt.agent.as_str());
    let version =
        access_info.as_ref().and_then(|a| a.version.as_deref()).map(|v| format!(" `{v}`")).unwrap_or_default();
    lines.push(format!("### {agent_label}{version}"));

    if let Some(acc) = access_info.as_ref().and_then(|a| a.account.as_deref()) {
        lines.push(format!("- **{}** : {acc}", crate::tr!("Compte", "Account")));
    }
    let model = rt.model.as_deref().unwrap_or_else(|| crate::i18n::pick("par défaut", "default"));
    let effort = rt.effort.as_deref().map(|e| format!(" · effort `{e}`")).unwrap_or_default();
    lines.push(format!("- **{}** : `{model}`{effort}", crate::tr!("Modèle", "Model")));
    lines.push(format!("- **{}** : `{}`", crate::tr!("Permissions", "Permissions"), rt.permission_mode));
    lines.push(format!("- **{}** : `{}`", crate::tr!("Dossier", "Folder"), cwd.display()));
    if let Some(ref session) = rt.session_ref {
        lines.push(format!("- **{}** : `{session}`", crate::tr!("Session", "Session")));
    }
    if let Some(s) = summary {
        if let Some(ctx) = s.context_tokens {
            let ctx_str = match s.context_window {
                Some(win) if win > 0 => format!("{} / {} ({} %)", fmt_int(ctx), fmt_int(win), (ctx * 100) / win),
                _ => fmt_int(ctx),
            };
            lines.push(format!("- **{}** : {ctx_str}", crate::tr!("Contexte", "Context")));
        }
        if s.tokens > 0 || s.cost_usd > 0.0 {
            lines.push(format!(
                "- **{}** : {} tokens · ${:.4}",
                crate::tr!("Consommation", "Usage"),
                fmt_int(s.tokens),
                s.cost_usd
            ));
        }
    }
    Ok(lines.join("\n"))
}

async fn render_cost(db: &Db, rt: &ThreadRuntime) -> AppResult<String> {
    let tid = rt.id.clone();
    let (turns, input, output, cache_read, cache_write, cost): (i64, i64, i64, i64, i64, f64) = db
        .call(move |c| {
            c.query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(input_tokens), 0),
                        COALESCE(SUM(output_tokens), 0),
                        COALESCE(SUM(cache_read_tokens), 0),
                        COALESCE(SUM(cache_write_tokens), 0),
                        COALESCE(SUM(cost_usd), 0.0)
                 FROM token_usage WHERE thread_id = ?1",
                [&tid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .map_err(Into::into)
        })
        .await?;

    if turns == 0 {
        return Ok(crate::tr!(
            "Aucune consommation enregistrée dans ce chat pour l'instant.",
            "No token usage recorded in this chat yet."
        ));
    }

    let mut lines = vec![
        format!("### {}", crate::tr!("Coût du chat", "Chat cost")),
        format!(
            "- **{}** : **${cost:.4}** ({turns} {})",
            crate::tr!("Coût estimé", "Estimated cost"),
            crate::tr!("tours", "turns")
        ),
        format!(
            "- **{}** : {} ({} {} · {} {})",
            crate::tr!("Tokens", "Tokens"),
            fmt_int(input + output),
            fmt_int(input),
            crate::tr!("entrée", "in"),
            fmt_int(output),
            crate::tr!("sortie", "out"),
        ),
    ];
    if cache_read > 0 || cache_write > 0 {
        lines.push(format!(
            "- **Cache** : {} {} · {} {}",
            fmt_int(cache_read),
            crate::tr!("lus", "read"),
            fmt_int(cache_write),
            crate::tr!("écrits", "written"),
        ));
    }
    Ok(lines.join("\n"))
}

async fn render_help(agent: AgentKind, cwd: &Path) -> AppResult<String> {
    let all = slash::list(agent, cwd).await;
    let mut commands = Vec::new();
    let mut manage = Vec::new();
    let mut skills = Vec::new();
    for c in all {
        match c.kind {
            SlashCommandKind::Command => commands.push(c),
            SlashCommandKind::Manage => manage.push(c),
            SlashCommandKind::Skill => skills.push(c),
        }
    }

    let mut out = Vec::new();
    if !manage.is_empty() {
        out.push(format!("### {}", crate::tr!("Gestion & inspection", "Management & inspection")));
        for c in &manage {
            let hint = c.argument_hint.as_deref().map(|h| format!(" `{h}`")).unwrap_or_default();
            out.push(format!("- **`/{}`**{hint} — {}", c.name, c.description));
        }
    }
    if !commands.is_empty() {
        out.push(format!("\n### {}", crate::tr!("Commandes", "Commands")));
        for c in &commands {
            let hint = c.argument_hint.as_deref().map(|h| format!(" `{h}`")).unwrap_or_default();
            let desc = if c.description.is_empty() { String::new() } else { format!(" — {}", c.description) };
            out.push(format!("- **`/{}`**{hint}{desc}", c.name));
        }
    }
    if !skills.is_empty() {
        out.push(format!("\n### {} ({})", crate::tr!("Skills", "Skills"), skills.len()));
        let preview: Vec<String> = skills.iter().take(12).map(|s| format!("`/{}`", s.name)).collect();
        let more =
            if skills.len() > 12 { format!(" … *(+{} — `/skills`)*", skills.len() - 12) } else { String::new() };
        out.push(format!("{}{more}", preview.join(", ")));
    }
    Ok(out.join("\n"))
}

// ---- /skills ----------------------------------------------------------------------------------------

struct SkillEntry {
    name: String,
    description: String,
    source: &'static str,
}

fn scan_skill_dir(dir: &Path, source: &'static str, out: &mut Vec<SkillEntry>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let file = path.join("SKILL.md");
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let fm = slash::front_matter(&text);
            let name = fm.get("name").cloned().unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());
            let description = fm.get("description").cloned().unwrap_or_default();
            out.push(SkillEntry { name, description, source });
        } else if path.extension().and_then(|e| e.to_str()) == Some("md") {
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let fm = slash::front_matter(&text);
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if stem.is_empty() {
                continue;
            }
            let name = fm.get("name").cloned().unwrap_or(stem);
            let description = fm.get("description").cloned().unwrap_or_else(|| {
                text.lines()
                    .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with("---"))
                    .unwrap_or("")
                    .trim_start_matches('#')
                    .trim()
                    .to_string()
            });
            out.push(SkillEntry { name, description, source });
        }
    }
}

async fn render_skills(agent: AgentKind, cwd: &Path, filter: Option<&str>) -> AppResult<String> {
    let mut entries: Vec<SkillEntry> = Vec::new();
    let home = home_dir();

    match agent {
        AgentKind::ClaudeCode => {
            scan_skill_dir(&cwd.join(".claude").join("skills"), "project", &mut entries);
            scan_skill_dir(&cwd.join(".claude").join("commands"), "project", &mut entries);
            if let Some(ref h) = home {
                scan_skill_dir(&h.join(".claude").join("skills"), "user", &mut entries);
                scan_skill_dir(&h.join(".claude").join("commands"), "user", &mut entries);
            }
        }
        AgentKind::Antigravity => {
            scan_skill_dir(&cwd.join(".agent").join("skills"), "project", &mut entries);
            scan_skill_dir(&cwd.join(".agents").join("skills"), "project", &mut entries);
            scan_skill_dir(&cwd.join(".agent").join("workflows"), "project", &mut entries);
            if let Some(ref h) = home {
                scan_skill_dir(&h.join(".gemini").join("antigravity").join("skills"), "user", &mut entries);
                scan_skill_dir(
                    &h.join(".gemini").join("antigravity-cli").join("builtin").join("skills"),
                    "builtin",
                    &mut entries,
                );
            }
            if !crate::i18n::is_en() {
                for entry in &mut entries {
                    if entry.source == "builtin"
                        && let Some(fr) = slash::antigravity_builtin_fr(&entry.name)
                    {
                        entry.description = fr.to_string();
                    }
                }
            }
        }
        AgentKind::Codex => {
            scan_skill_dir(&cwd.join(".agents").join("skills"), "project", &mut entries);
            scan_skill_dir(&cwd.join(".codex").join("skills"), "project", &mut entries);
            if let Some(ref h) = home {
                scan_skill_dir(&h.join(".codex").join("skills"), "user", &mut entries);
                scan_skill_dir(&h.join(".agents").join("skills"), "user", &mut entries);
                scan_skill_dir(&h.join(".codex").join("prompts"), "prompts", &mut entries);
            }
        }
        AgentKind::Generic => {}
    }

    // Merge skills reported by the CLI itself (plugins, synced & built-in skills) that aren't already listed.
    let cli_skills = slash::list(agent, cwd).await;
    for c in cli_skills.into_iter().filter(|c| c.kind == SlashCommandKind::Skill) {
        if !entries.iter().any(|e| e.name == c.name) {
            let source = if c.name.contains(':') { "plugin" } else { "builtin" };
            entries.push(SkillEntry { name: c.name, description: c.description, source });
        }
    }

    // Deduplicate preserving earlier priority (project > user > plugin > builtin).
    let mut seen = std::collections::HashSet::new();
    entries.retain(|e| seen.insert(e.name.clone()));

    let q = filter.map(|f| f.trim().to_lowercase()).filter(|f| !f.is_empty());
    if let Some(ref needle) = q {
        entries.retain(|e| e.name.to_lowercase().contains(needle) || e.description.to_lowercase().contains(needle));
    }

    if entries.is_empty() {
        return Ok(match q {
            Some(needle) => crate::tr!("Aucun skill ne correspond à « {needle} ».", "No skills match “{needle}”."),
            None => crate::tr!(
                "Aucun skill détecté dans ce dossier ni dans le profil utilisateur.",
                "No skills detected in this folder or user profile."
            ),
        });
    }

    let groups: [(&str, &str, &str); 5] = [
        ("project", "Projet", "Project"),
        ("user", "Utilisateur", "User"),
        ("prompts", "Prompts perso", "Custom prompts"),
        ("plugin", "Plugins", "Plugins"),
        ("builtin", "Intégrés / synchronisés", "Built-in / synced"),
    ];

    let mut out = vec![format!("### {} ({})", crate::tr!("Skills disponibles", "Available skills"), entries.len())];
    for (key, fr, en) in groups {
        let mut group: Vec<&SkillEntry> = entries.iter().filter(|e| e.source == key).collect();
        if group.is_empty() {
            continue;
        }
        group.sort_by(|a, b| a.name.cmp(&b.name));
        out.push(format!("\n**{}** ({})", crate::i18n::pick(fr, en), group.len()));
        for s in group {
            let desc = compact_line(&s.description, 120);
            if desc.is_empty() {
                out.push(format!("- `/{}`", s.name));
            } else {
                out.push(format!("- **`/{}`** — {desc}", s.name));
            }
        }
    }
    out.push(format!(
        "\n*{}*",
        crate::tr!(
            "Tape `/<nom>` dans le chat pour invoquer un skill (ou `/skills <mot>` pour filtrer).",
            "Type `/<name>` in chat to invoke a skill (or `/skills <word>` to filter)."
        )
    ));
    Ok(out.join("\n"))
}

// ---- /plugin ----------------------------------------------------------------------------------------

async fn run_plugin(agent: AgentKind, cwd: &Path, args: &[String]) -> AppResult<String> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };

    match agent {
        AgentKind::ClaudeCode => {
            if sub == "list" && rest.is_empty() {
                let raw = run_cli(&claude_bin(), &["plugin".into(), "list".into(), "--json".into()], cwd).await?;
                return Ok(render_claude_plugins_json(&raw));
            }
            let allowed = matches!(
                sub,
                "list"
                    | "details"
                    | "enable"
                    | "disable"
                    | "install"
                    | "i"
                    | "uninstall"
                    | "remove"
                    | "update"
                    | "marketplace"
                    | "validate"
                    | "prune"
                    | "autoremove"
            );
            if !allowed {
                return Ok(crate::tr!(
                    "Usage : `/plugin [list | enable <nom> | disable <nom> | install <nom> | uninstall <nom> | update <nom> | details <nom> | marketplace list|add|remove|update]`",
                    "Usage: `/plugin [list | enable <name> | disable <name> | install <name> | uninstall <name> | update <name> | details <name> | marketplace list|add|remove|update]`"
                ));
            }
            let mut cli_args = vec!["plugin".to_string(), sub.to_string()];
            cli_args.extend(rest.iter().cloned());
            run_cli(&claude_bin(), &cli_args, cwd).await
        }
        AgentKind::Antigravity => {
            if sub == "list" && rest.is_empty() {
                let raw = run_cli(&agy_bin(), &["plugin".into(), "list".into(), "--json".into()], cwd).await?;
                return Ok(render_generic_plugins_json(&raw, "Antigravity"));
            }
            let allowed =
                matches!(sub, "list" | "install" | "uninstall" | "enable" | "disable" | "import" | "validate");
            if !allowed {
                return Ok(crate::tr!(
                    "Usage : `/plugin [list | install <cible> | uninstall <nom> | enable <nom> | disable <nom> | import [claude|gemini]]`",
                    "Usage: `/plugin [list | install <target> | uninstall <name> | enable <name> | disable <name> | import [claude|gemini]]`"
                ));
            }
            let mut cli_args = vec!["plugin".to_string(), sub.to_string()];
            cli_args.extend(rest.iter().cloned());
            run_cli(&agy_bin(), &cli_args, cwd).await
        }
        AgentKind::Codex => {
            if sub == "list" && rest.is_empty() {
                let raw = run_cli(&codex_bin(), &["plugin".into(), "list".into(), "--json".into()], cwd).await?;
                return Ok(render_generic_plugins_json(&raw, "Codex"));
            }
            let mapped = match sub {
                "install" | "i" => "add",
                "uninstall" | "rm" => "remove",
                other => other,
            };
            let allowed = matches!(mapped, "list" | "add" | "remove" | "marketplace");
            if !allowed {
                return Ok(crate::tr!(
                    "Usage : `/plugin [list [--available] | add <plugin> | remove <plugin> | marketplace list|add|remove|upgrade]`",
                    "Usage: `/plugin [list [--available] | add <plugin> | remove <plugin> | marketplace list|add|remove|upgrade]`"
                ));
            }
            let mut cli_args = vec!["plugin".to_string(), mapped.to_string()];
            cli_args.extend(rest.iter().cloned());
            run_cli(&codex_bin(), &cli_args, cwd).await
        }
        AgentKind::Generic => Ok(String::new()),
    }
}

pub fn render_claude_plugins_json(raw: &str) -> String {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return raw.to_string();
    };
    if items.is_empty() {
        return crate::tr!("Aucun plugin Claude Code installé.", "No Claude Code plugins installed.");
    }
    let mut user_plugins = Vec::new();
    let mut builtin_plugins = Vec::new();
    for item in &items {
        let id = item.get("id").and_then(Value::as_str).unwrap_or("?");
        let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        let version = item.get("version").and_then(Value::as_str).filter(|v| *v != "unknown");
        let scope = item.get("scope").and_then(Value::as_str).unwrap_or("");
        let display = item.get("displayName").and_then(Value::as_str);
        let summary = item.get("summary").and_then(Value::as_str);
        let badge = if enabled { "●" } else { "○" };
        let ver = version.map(|v| format!(" `{v}`")).unwrap_or_default();
        let sc = if !scope.is_empty() { format!(" *({scope})*") } else { String::new() };
        let line = match (display, summary) {
            (Some(name), Some(desc)) => format!("- {badge} **{name}** (`{id}`){ver} — {desc}"),
            _ => format!("- {badge} **`{id}`**{ver}{sc}"),
        };
        if id.ends_with("@builtin") {
            builtin_plugins.push(line);
        } else {
            user_plugins.push(line);
        }
    }
    let mut out = vec![format!("### {} ({})", crate::tr!("Plugins Claude Code", "Claude Code plugins"), items.len())];
    if !user_plugins.is_empty() {
        out.push(format!("\n**{}**", crate::tr!("Installés", "Installed")));
        out.extend(user_plugins);
    }
    if !builtin_plugins.is_empty() {
        out.push(format!("\n**{}**", crate::tr!("Intégrés", "Built-in")));
        out.extend(builtin_plugins);
    }
    out.push(format!(
        "\n*{}*",
        crate::tr!(
            "Commandes : `/plugin enable <id>`, `/plugin disable <id>`, `/plugin install <id>`, `/plugin update <id>`, `/plugin marketplace list`",
            "Commands: `/plugin enable <id>`, `/plugin disable <id>`, `/plugin install <id>`, `/plugin update <id>`, `/plugin marketplace list`"
        )
    ));
    out.join("\n")
}

fn render_generic_plugins_json(raw: &str, provider: &str) -> String {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return raw.to_string();
    };
    let arr = val.as_array().or_else(|| val.get("plugins").and_then(Value::as_array));
    let Some(items) = arr else {
        return raw.to_string();
    };
    if items.is_empty() {
        return crate::tr!(
            "Aucun plugin {provider} installé. Utilise `/plugin install <cible>` pour en ajouter.",
            "No {provider} plugins installed. Use `/plugin install <target>` to add one."
        );
    }
    let mut out = vec![format!("### Plugins {provider} ({})", items.len())];
    for item in items {
        let name = item.get("id").or_else(|| item.get("name")).and_then(Value::as_str).unwrap_or("?");
        let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        let desc = item.get("description").or_else(|| item.get("summary")).and_then(Value::as_str).unwrap_or("");
        let badge = if enabled { "●" } else { "○" };
        if desc.is_empty() {
            out.push(format!("- {badge} **`{name}`**"));
        } else {
            out.push(format!("- {badge} **`{name}`** — {}", compact_line(desc, 120)));
        }
    }
    out.join("\n")
}

// ---- /mcp, /hooks, /agents, /features, /usage (Codex) -----------------------------------------------

async fn run_mcp(agent: AgentKind, cwd: &Path, args: &[String]) -> AppResult<String> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    let (bin, allowed) = match agent {
        AgentKind::Antigravity => (agy_bin(), matches!(sub, "list" | "enable" | "disable" | "add" | "remove")),
        AgentKind::Codex => (codex_bin(), matches!(sub, "list" | "get" | "add" | "remove" | "login" | "logout")),
        _ => return Ok(String::new()),
    };
    if !allowed {
        return Ok(crate::tr!(
            "Usage : `/mcp [list | enable <nom> | disable <nom> | add … | remove <nom>]`",
            "Usage: `/mcp [list | enable <name> | disable <name> | add … | remove <name>]`"
        ));
    }
    let mut cli_args = vec!["mcp".to_string(), sub.to_string()];
    cli_args.extend(rest.iter().cloned());
    run_cli(&bin, &cli_args, cwd).await
}

async fn run_codex_features(cwd: &Path, args: &[String]) -> AppResult<String> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    if !matches!(sub, "list" | "enable" | "disable") {
        return Ok(crate::tr!(
            "Usage : `/features [list | enable <nom> | disable <nom>]`",
            "Usage: `/features [list | enable <name> | disable <name>]`"
        ));
    }
    let mut cli_args = vec!["features".to_string(), sub.to_string()];
    cli_args.extend(rest.iter().cloned());
    run_cli(&codex_bin(), &cli_args, cwd).await
}

pub fn render_claude_hooks(cwd: &Path) -> String {
    let mut sources: Vec<(&str, PathBuf)> = vec![
        ("Projet (.claude/settings.local.json)", cwd.join(".claude").join("settings.local.json")),
        ("Projet (.claude/settings.json)", cwd.join(".claude").join("settings.json")),
    ];
    if let Some(h) = home_dir() {
        sources.push(("Utilisateur (~/.claude/settings.json)", h.join(".claude").join("settings.json")));
    }

    let mut sections = Vec::new();
    for (label, path) in sources {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(val) = serde_json::from_str::<Value>(&text) else { continue };
        let Some(hooks) = val.get("hooks").and_then(Value::as_object) else { continue };
        if hooks.is_empty() {
            continue;
        }
        let mut by_event: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (event, entries) in hooks {
            let Some(arr) = entries.as_array() else { continue };
            for entry in arr {
                let matcher = entry.get("matcher").and_then(Value::as_str).filter(|m| !m.is_empty());
                let cmds = entry.get("hooks").and_then(Value::as_array);
                if let Some(cmds) = cmds {
                    for h in cmds {
                        let cmd_text =
                            h.get("command").or_else(|| h.get("prompt")).and_then(Value::as_str).unwrap_or("(hook)");
                        let prefix = matcher.map(|m| format!("[`{m}`] ")).unwrap_or_default();
                        by_event
                            .entry(event.as_str())
                            .or_default()
                            .push(format!("{prefix}`{}`", compact_line(cmd_text, 100)));
                    }
                }
            }
        }
        if !by_event.is_empty() {
            let mut block = vec![format!("**{label}**")];
            for (event, list) in by_event {
                for line in list {
                    block.push(format!("- **{event}** : {line}"));
                }
            }
            sections.push(block.join("\n"));
        }
    }

    if sections.is_empty() {
        crate::tr!(
            "Aucun hook Claude Code configuré (ni dans le projet, ni dans `~/.claude/settings.json`).",
            "No Claude Code hooks configured (neither in this project nor in `~/.claude/settings.json`)."
        )
    } else {
        format!("### {}\n\n{}", crate::tr!("Hooks Claude Code", "Claude Code hooks"), sections.join("\n\n"))
    }
}

async fn render_claude_agents(cwd: &Path) -> AppResult<String> {
    let mut configured: Vec<SkillEntry> = Vec::new();
    scan_skill_dir(&cwd.join(".claude").join("agents"), "project", &mut configured);
    if let Some(h) = home_dir() {
        scan_skill_dir(&h.join(".claude").join("agents"), "user", &mut configured);
    }

    let bg_json = run_cli(&claude_bin(), &["agents".into(), "--json".into()], cwd).await.ok();
    let mut out = vec![format!("### {}", crate::tr!("Agents Claude Code", "Claude Code agents"))];

    if !configured.is_empty() {
        out.push(format!("\n**{}**", crate::tr!("Sous-agents configurés", "Configured subagents")));
        for a in configured {
            let scope = if a.source == "project" {
                crate::i18n::pick("projet", "project")
            } else {
                crate::i18n::pick("utilisateur", "user")
            };
            let desc = compact_line(&a.description, 120);
            if desc.is_empty() {
                out.push(format!("- **`{}`** *({scope})*", a.name));
            } else {
                out.push(format!("- **`{}`** *({scope})* — {desc}", a.name));
            }
        }
    }

    if let Some(raw) = bg_json
        && let Ok(Value::Array(sessions)) = serde_json::from_str::<Value>(&raw)
        && !sessions.is_empty()
    {
        out.push(format!("\n**{}** ({})", crate::tr!("Sessions actives", "Active sessions"), sessions.len()));
        for s in sessions.iter().take(15) {
            let id = s.get("id").and_then(Value::as_str).unwrap_or("?");
            let name = s.get("name").or_else(|| s.get("title")).and_then(Value::as_str).unwrap_or(id);
            let status = s.get("status").and_then(Value::as_str).unwrap_or("");
            out.push(format!("- `{id}` — {name} *{status}*"));
        }
    }

    if out.len() == 1 {
        return Ok(crate::tr!(
            "Aucun sous-agent configuré (`.claude/agents/` ou `~/.claude/agents/`) ni session en arrière-plan.",
            "No configured subagents (`.claude/agents/` or `~/.claude/agents/`) or background sessions."
        ));
    }
    Ok(out.join("\n"))
}

async fn render_codex_usage(db: &Db) -> AppResult<String> {
    let now = now_ms();
    let quotas = db.call(move |c| providers::live_quotas(c, now)).await?;
    let Some(codex) = quotas.into_iter().find(|q| q.agent == AgentKind::Codex && !q.windows.is_empty()) else {
        return Ok(crate::tr!(
            "Aucune fenêtre de quota Codex enregistrée pour l'instant (elles se remplissent dès qu'un tour Codex tourne).",
            "No Codex quota windows recorded yet (they populate as soon as a Codex turn runs)."
        ));
    };
    // Emit `label: N% utilisé · note` lines so CommandOutput renders progress meters automatically.
    let mut lines = Vec::new();
    for w in &codex.windows {
        let pct = (w.utilization * 100.0).round().clamp(0.0, 100.0) as u32;
        let label = match (w.group.as_deref(), w.window.as_str()) {
            (Some(g), "five_hour") => format!("{g} (5 h)"),
            (Some(g), "seven_day") => format!("{g} ({})", crate::i18n::pick("7 j", "7 d")),
            (None, "five_hour") => crate::i18n::pick("Fenêtre 5 h", "5-hour window").to_string(),
            (None, "seven_day") => crate::i18n::pick("Fenêtre hebdomadaire", "Weekly window").to_string(),
            (Some(g), other) => format!("{g} ({other})"),
            (None, other) => other.to_string(),
        };
        let used = crate::i18n::pick("utilisé", "used");
        lines.push(format!("{label}: {pct}% {used}"));
    }
    Ok(lines.join("\n"))
}

fn compact_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        format!("{}…", flat.chars().take(max.saturating_sub(1)).collect::<String>())
    } else {
        flat
    }
}

fn fmt_int(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 && ch != '-' {
            out.push(' ');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_and_plain_args() {
        assert_eq!(split_args("install foo@bar"), vec!["install", "foo@bar"]);
        assert_eq!(split_args(r#"add "my server" --arg 'two words'"#), vec!["add", "my server", "--arg", "two words"]);
        assert!(split_args("   ").is_empty());
    }

    #[test]
    fn strips_ansi_codes() {
        assert_eq!(strip_ansi("\x1b[32mOK\x1b[0m\r\nnext"), "OK\nnext");
        assert_eq!(strip_ansi("\x1b]0;title\x07body"), "body");
    }

    #[test]
    fn matches_commands_and_detects_mutations() {
        let p = match_command(AgentKind::ClaudeCode, "/plugins list").unwrap();
        assert_eq!(p.name, "plugin");
        assert!(!p.mutates);
        assert!(!p.invalidates_slash);

        let ins = match_command(AgentKind::ClaudeCode, "/plugin install foo@bar").unwrap();
        assert!(ins.mutates);
        assert!(ins.invalidates_slash);
        assert!(is_mutating_slash("/plugin install foo@bar"));
        assert!(is_mutating_slash("/plugin marketplace add https://example.com"));
        assert!(!is_mutating_slash("/plugin marketplace list"));
        assert!(is_mutating_slash("/mcp remove github"));
        assert!(!is_mutating_slash("/mcp list"));
        assert!(is_mutating_slash("/features enable fast_mode"));
        assert!(!is_mutating_slash("/features list"));

        // Claude Code handles /mcp natively, so Neuron does not intercept it there.
        assert!(match_command(AgentKind::ClaudeCode, "/mcp list").is_none());
        assert!(match_command(AgentKind::Antigravity, "/mcp list").is_some());
        assert!(match_command(AgentKind::Codex, "/mcp list").is_some());

        // The question is kept as typed (quotes, line breaks).
        assert_eq!(
            side_question(AgentKind::ClaudeCode, "/btw what's \"x\"?\nand y").as_deref(),
            Some("what's \"x\"?\nand y")
        );
        assert_eq!(side_question(AgentKind::ClaudeCode, "/btw").as_deref(), Some(""));
        assert_eq!(side_question(AgentKind::ClaudeCode, "/btwx a"), None);
        assert_eq!(
            side_question(AgentKind::Antigravity, "/btw what's \"x\"?\nand y").as_deref(),
            Some("what's \"x\"?\nand y")
        );
        assert_eq!(side_question(AgentKind::Antigravity, "/btw").as_deref(), Some(""));
        assert_eq!(side_question(AgentKind::Antigravity, "/btwx a"), None);
        assert_eq!(side_question(AgentKind::Codex, "/btw a"), None);

        // Claude's /usage goes to its session, except while a turn is running.
        assert!(match_command(AgentKind::ClaudeCode, "/usage").is_none());
        assert_eq!(match_while_busy(AgentKind::ClaudeCode, " /usage ").unwrap().name, "usage");
        assert!(match_while_busy(AgentKind::ClaudeCode, "/usage now").is_none());
        assert!(match_while_busy(AgentKind::ClaudeCode, "/context").is_none());
        assert!(match_while_busy(AgentKind::Codex, "/usage").is_none());

        // /quota with arguments is not intercepted for Antigravity.
        assert!(match_command(AgentKind::Antigravity, "/quota").is_some());
        assert!(match_command(AgentKind::Antigravity, "/quota extra").is_none());
    }

    #[test]
    fn formats_claude_plugins_json() {
        let sample = r#"[
            {"id":"roblox-skills@roblox-skills","version":"1.1.0","scope":"user","enabled":true},
            {"id":"cc-plugin-verbs@builtin","version":"unknown","scope":"user","enabled":false,"displayName":"Spinner verbs","summary":"The words beside the spinner"}
        ]"#;
        let md = render_claude_plugins_json(sample);
        assert!(md.contains("roblox-skills@roblox-skills"));
        assert!(md.contains("Spinner verbs"));
        assert!(md.contains("●"));
        assert!(md.contains("○"));
    }

    #[test]
    fn renders_hooks_from_project_settings() {
        let dir = std::env::temp_dir().join(format!("neuron-hooks-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        std::fs::write(
            dir.join(".claude").join("settings.json"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo check"}]}]}}"#,
        )
        .unwrap();
        let out = render_claude_hooks(&dir);
        assert!(out.contains("PreToolUse"));
        assert!(out.contains("Bash"));
        assert!(out.contains("echo check"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
