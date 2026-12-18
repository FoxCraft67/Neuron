//! Discovery and inspection of MCP servers and skills configured for each agent CLI
//! (Claude Code, Codex, Antigravity).
//!
//! Read-only by design (Lot 1): inspects config files directly whenever possible so listing is fast and never
//! spawns MCP servers or leaks secret environment variable / header values.

pub mod catalog;
pub mod manage;
pub mod mcp;
pub mod plugins;
pub mod skills;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::agents::events::AgentKind;
use crate::error::{AppError, AppResult};

pub use plugins::PluginEntry;

/// Maximum `SKILL.md` bytes returned for in-app preview (256 KB).
pub const MAX_SKILL_PREVIEW_BYTES: usize = 256 * 1024;

/// Where an MCP server or skill comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ExtensionScope {
    /// Project-private override (e.g. Claude Code `~/.claude.json` → `projects[cwd]`).
    Local,
    /// Checked into the project directory (`.mcp.json`, `<cwd>/.agents/skills`, `<cwd>/.codex/skills`…).
    Project,
    /// Bundled inside a workspace or user plugin (`.agents/plugins/<name>/`).
    Plugin,
    /// User-global configuration (`~/.claude.json`, `~/.codex/config.toml`, `~/.gemini/config/mcp_config.json`…).
    User,
    /// Shipped with the agent CLI itself (`builtin/skills`, `.codex/skills/.system`).
    Builtin,
    /// Injected automatically per session by Neuron (`neuron` memory/context/chats MCP).
    NeuronManaged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum McpTransport {
    Stdio { command: String, args: Vec<String> },
    Http { url: String },
    Sse { url: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpServerEntry {
    pub agent: AgentKind,
    pub name: String,
    pub scope: ExtensionScope,
    pub transport: McpTransport,
    /// `Some(true)` = enabled, `Some(false)` = disabled, `None` = unknown or pending project approval.
    pub enabled: Option<bool>,
    pub disabled_reason: Option<String>,
    /// Environment variable NAMES only — values are never exposed.
    pub env_keys: Vec<String>,
    /// HTTP header NAMES only — values are never exposed.
    pub header_keys: Vec<String>,
    /// File declaring this server (`None` for virtual Neuron-injected servers).
    pub source_path: Option<String>,
    /// Plugin name when `scope == ExtensionScope::Plugin`.
    pub plugin_name: Option<String>,
    /// True for Neuron's own `--mcp-memory` / `--mcp-remote` server.
    pub managed_by_neuron: bool,
    /// Higher-precedence scope shadowing this server for the same agent, if any.
    pub overridden_by: Option<ExtensionScope>,
    /// Whether Neuron can toggle this server on/off in the current view.
    pub can_toggle: bool,
    /// Whether Neuron can remove this server via the CLI.
    pub can_remove: bool,
    /// Whether an opt-in health check is supported for this server.
    pub can_check_health: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SkillEntry {
    pub agent: AgentKind,
    pub name: String,
    pub description: String,
    pub scope: ExtensionScope,
    /// Path to `SKILL.md` (or a Claude `.claude/commands/*.md` file).
    pub file_path: String,
    /// Directory holding the skill (or commands folder for single-file commands).
    pub dir_path: String,
    /// Plugin name when `scope == ExtensionScope::Plugin`.
    pub plugin_name: Option<String>,
    /// Optional subdirectories beside `SKILL.md` (`scripts`, `references`, `examples`, `resources`).
    pub extra_dirs: Vec<String>,
    /// Other agents that discover this exact same canonical skill file.
    pub shared_with: Vec<AgentKind>,
    /// Higher-precedence scope shadowing this skill for the same agent, if any.
    pub overridden_by: Option<ExtensionScope>,
    /// Whether this skill can be deleted from Neuron (user/project skills only; never built-in/plugin).
    pub can_delete: bool,
    /// True when the skill folder/file is a symlink or Windows NTFS junction (deletion only unlinks it).
    pub is_symlink: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ExtensionLocationKind {
    Mcp,
    Skills,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ExtensionLocation {
    pub agent: AgentKind,
    pub kind: ExtensionLocationKind,
    pub scope: ExtensionScope,
    pub label: String,
    pub path: String,
    pub exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentExtensionsSnapshot {
    /// Working directory scanned when scoped to a project or thread (`None` = global settings view).
    pub cwd: Option<String>,
    pub mcps: Vec<McpServerEntry>,
    /// Plugins installed through each CLI's plugin manager (their skills are also listed in `skills`).
    pub plugins: Vec<PluginEntry>,
    pub skills: Vec<SkillEntry>,
    pub locations: Vec<ExtensionLocation>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SkillDocument {
    pub name: String,
    pub description: String,
    pub file_path: String,
    pub dir_path: String,
    /// Markdown body without leading YAML front-matter.
    pub body: String,
    /// Raw file content (front-matter included).
    pub raw: String,
    pub extra_dirs: Vec<String>,
    pub truncated: bool,
}

/// Resolved user home directory (`USERPROFILE` on Windows, `HOME` elsewhere, falling back to `dirs::home_dir`).
pub(crate) fn home_dir() -> Option<PathBuf> {
    dirs::home_dir().or_else(|| std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from))
}

/// True when `path` is a symbolic link or Windows NTFS junction/reparse point.
pub(crate) fn is_link(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Agents whose MCP servers and skills Neuron inspects.
pub(crate) const MANAGED_AGENTS: [AgentKind; 3] = [AgentKind::ClaudeCode, AgentKind::Antigravity, AgentKind::Codex];

/// Normalize a path string for cross-format comparison (e.g. Claude's `projects` map keys on Windows).
pub(crate) fn normalize_path_key(raw: &str) -> String {
    let stripped = raw.trim().strip_prefix(r"\\?\").unwrap_or(raw.trim());
    let mut normalized = stripped.replace('\\', "/");
    while normalized.len() > 1 && normalized.ends_with('/') {
        // Keep Windows drive root `C:/`.
        if normalized.len() == 3 && normalized.as_bytes()[1] == b':' {
            break;
        }
        normalized.pop();
    }
    #[cfg(windows)]
    {
        normalized.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        normalized
    }
}

/// Collect MCP servers, skills, and config locations for all managed agents (or a single `agent`).
///
/// `neuron_mcp_enabled`: true when Neuron injects its own `neuron` MCP server into Claude Code & Codex sessions.
pub async fn snapshot(
    cwd: Option<PathBuf>,
    agent_filter: Option<AgentKind>,
    neuron_mcp_enabled: bool,
) -> AgentExtensionsSnapshot {
    let Some(home) = home_dir() else {
        return AgentExtensionsSnapshot {
            cwd: cwd.map(|p| p.display().to_string()),
            mcps: Vec::new(),
            plugins: Vec::new(),
            skills: Vec::new(),
            locations: Vec::new(),
            warnings: vec![crate::tr!("dossier personnel introuvable", "home directory not found")],
        };
    };

    let agents: Vec<AgentKind> = match agent_filter {
        Some(AgentKind::Generic) => Vec::new(),
        Some(a) => vec![a],
        None => MANAGED_AGENTS.to_vec(),
    };

    let want_codex_mcp = agents.contains(&AgentKind::Codex);
    let cwd_for_codex = cwd.clone();
    let codex_future = async move {
        if want_codex_mcp { mcp::codex_cli_list(cwd_for_codex.as_deref()).await } else { Ok(Vec::new()) }
    };

    // Installed plugins (one CLI call per agent, cached) are needed before the skills scan: their skills live in
    // the plugin folders.
    let plugins_future = {
        let agents = agents.clone();
        let home = home.clone();
        let cwd = cwd.clone();
        async move {
            let lists =
                futures_util::future::join_all(agents.iter().map(|&a| plugins::list(a, &home, cwd.as_deref()))).await;
            let mut all = Vec::new();
            let mut warns = Vec::new();
            for (list, warn) in lists {
                all.extend(list);
                warns.extend(warn);
            }
            (all, warns)
        }
    };

    let (codex_res, (plugin_list, plugin_warnings)) = tokio::join!(codex_future, plugins_future);

    let home_bg = home.clone();
    let cwd_bg = cwd.clone();
    let agents_bg = agents.clone();
    let plugins_bg = plugin_list.clone();
    let fs_res = tokio::task::spawn_blocking(move || {
        let mut mcps = Vec::new();
        let mut warnings = Vec::new();
        let mut locations = Vec::new();

        for &agent in &agents_bg {
            mcp::collect_fs(agent, &home_bg, cwd_bg.as_deref(), neuron_mcp_enabled, &mut mcps, &mut warnings);
            locations.extend(mcp::locations_for(agent, &home_bg, cwd_bg.as_deref()));
            locations.extend(skills::locations_for(agent, &home_bg, cwd_bg.as_deref()));
        }
        let skill_list = skills::collect(&agents_bg, &home_bg, cwd_bg.as_deref(), &plugins_bg);
        (mcps, skill_list, locations, warnings)
    })
    .await;
    let (mut mcps, skill_list, locations, mut warnings) = match fs_res {
        Ok(v) => v,
        Err(err) => warnings_only_snapshot(cwd.as_deref(), format!("extensions scan failed: {err}")),
    };
    warnings.extend(plugin_warnings);

    if want_codex_mcp {
        match codex_res {
            Ok(mut codex_mcps) => {
                mcp::tag_codex_scopes(&mut codex_mcps, cwd.as_deref(), &home);
                if neuron_mcp_enabled && !codex_mcps.iter().any(|m| m.managed_by_neuron) {
                    codex_mcps.push(mcp::neuron_injected_entry(AgentKind::Codex));
                }
                mcp::mark_overrides(&mut codex_mcps);
                mcps.extend(codex_mcps);
            }
            Err(warn) => {
                if !warn.is_empty() {
                    warnings.push(warn);
                }
                if neuron_mcp_enabled {
                    mcps.push(mcp::neuron_injected_entry(AgentKind::Codex));
                }
            }
        }
    }

    let has_cwd = cwd.is_some();
    for entry in &mut mcps {
        mcp::apply_capabilities(entry, has_cwd);
    }

    mcps.sort_by(|a, b| {
        agent_rank(a.agent)
            .cmp(&agent_rank(b.agent))
            .then_with(|| a.managed_by_neuron.cmp(&b.managed_by_neuron))
            .then_with(|| a.scope.cmp(&b.scope))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    AgentExtensionsSnapshot {
        cwd: cwd.map(|p| p.display().to_string()),
        mcps,
        plugins: plugin_list,
        skills: skill_list,
        locations,
        warnings,
    }
}

fn warnings_only_snapshot(
    cwd: Option<&Path>,
    warning: String,
) -> (Vec<McpServerEntry>, Vec<SkillEntry>, Vec<ExtensionLocation>, Vec<String>) {
    let _ = cwd;
    (Vec::new(), Vec::new(), Vec::new(), vec![warning])
}

pub(crate) fn agent_rank(agent: AgentKind) -> u8 {
    match agent {
        AgentKind::ClaudeCode => 0,
        AgentKind::Antigravity => 1,
        AgentKind::Codex => 2,
        AgentKind::Generic => 3,
    }
}

/// Canonicalized allowed roots for skill files and folders, including the resolved targets of
/// symlinked/junctioned skill folders directly installed under a known skill root (e.g. Windows
/// junctions created by skill installers inside `~/.agents/skills/`).
fn allowed_canonical_skill_paths(home: &Path, extra_cwds: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut push_canon = |p: &Path| {
        if let Ok(c) = std::fs::canonicalize(p)
            && !out.contains(&c)
        {
            out.push(c);
        }
    };

    // Plugin folders installed by the CLIs (cache / synced / marketplaces): readable, never deletable.
    for root in plugins::plugin_roots(home) {
        push_canon(&root);
    }
    // Global skill roots: allow resolved targets of first-level symlinks/junctions (e.g. Windows
    // junctions created by skill installers inside `~/.agents/skills/`).
    for root in skills::global_skill_roots(home) {
        push_canon(&root);
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        let is_plugins_root = root.file_name().and_then(|n| n.to_str()) == Some("plugins");
        for entry in entries.flatten() {
            let p = entry.path();
            push_canon(&p);
            if p.file_name().and_then(|n| n.to_str()) == Some(".system")
                && let Ok(sys_entries) = std::fs::read_dir(&p)
            {
                for sys in sys_entries.flatten() {
                    push_canon(&sys.path());
                }
            } else if is_plugins_root && let Ok(skill_entries) = std::fs::read_dir(p.join("skills")) {
                for sk in skill_entries.flatten() {
                    push_canon(&sk.path());
                }
            }
        }
    }
    // Project skill roots: never expand symlinks pointing outside the project folder itself.
    for cwd in extra_cwds {
        let Ok(cwd_canon) = std::fs::canonicalize(cwd) else { continue };
        for root in skills::project_skill_roots(cwd) {
            if let Ok(rc) = std::fs::canonicalize(&root)
                && rc.starts_with(&cwd_canon)
                && !out.contains(&rc)
            {
                out.push(rc);
            }
        }
    }
    out
}

/// Allowed files/directories that `open_extension_path` is permitted to open locally.
pub(crate) fn is_allowed_open_path(target: &Path, home: &Path, extra_cwds: &[PathBuf]) -> bool {
    let Ok(canon) = std::fs::canonicalize(target) else {
        return false;
    };
    // 1. Inside any known skill/command/plugin root (or target of a symlinked/junctioned skill inside one).
    if allowed_canonical_skill_paths(home, extra_cwds).iter().any(|root| canon.starts_with(root)) {
        return true;
    }
    // 2. Exact match on a known MCP config file.
    let mut mcp_files = mcp::known_config_files(home, None);
    for cwd in extra_cwds {
        mcp_files.extend(mcp::known_config_files(home, Some(cwd)));
    }
    for file in mcp_files {
        if let Ok(c_file) = std::fs::canonicalize(&file)
            && canon == c_file
        {
            return true;
        }
    }
    // 3. Plugin MCP config files under `<cwd>/.agents/plugins` or `<cwd>/.agent/plugins`.
    for cwd in extra_cwds {
        for sub in [".agents/plugins", ".agent/plugins"] {
            if let Ok(c_root) = std::fs::canonicalize(cwd.join(sub))
                && canon.starts_with(&c_root)
            {
                return true;
            }
        }
    }
    false
}

/// Read a skill Markdown document after verifying it lies inside an allowed skill root.
pub fn read_skill_document(path: &Path, home: &Path, extra_cwds: &[PathBuf]) -> AppResult<SkillDocument> {
    use std::io::Read;
    let outside_err = || {
        AppError::Invalid(crate::tr!(
            "chemin hors des dossiers de skills autorisés",
            "path is outside allowed skill folders"
        ))
    };
    let canon = std::fs::canonicalize(path).map_err(|_| outside_err())?;
    let allowed = allowed_canonical_skill_paths(home, extra_cwds).iter().any(|root| canon.starts_with(root));
    if !allowed {
        return Err(outside_err());
    }
    if !canon.is_file() {
        return Err(AppError::Invalid(crate::tr!("ce chemin n'est pas un fichier", "path is not a file")));
    }
    let is_md = canon.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md"));
    if !is_md {
        return Err(AppError::Invalid(crate::tr!(
            "seuls les fichiers Markdown de skills peuvent être lus",
            "only skill Markdown files can be read"
        )));
    }

    let file = std::fs::File::open(&canon)?;
    let mut bytes = Vec::new();
    file.take((MAX_SKILL_PREVIEW_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    let truncated = bytes.len() > MAX_SKILL_PREVIEW_BYTES;
    let slice = if truncated { &bytes[..MAX_SKILL_PREVIEW_BYTES] } else { &bytes[..] };
    let raw = String::from_utf8_lossy(slice).into_owned();
    let fm = crate::agents::slash::front_matter(&raw);
    let body = strip_front_matter(&raw).trim().to_string();

    let canon_dir = canon.parent().unwrap_or(&canon);
    let display_dir = path.parent().unwrap_or(path);
    let fallback_name =
        if canon.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("SKILL.md")) {
            display_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            canon.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        };
    let name = fm.get("name").cloned().filter(|s| !s.is_empty()).unwrap_or(fallback_name);
    let description = fm.get("description").cloned().unwrap_or_default();
    let extra_dirs = skills::detect_extra_dirs(canon_dir);

    Ok(SkillDocument {
        name,
        description,
        file_path: path.display().to_string(),
        dir_path: display_dir.display().to_string(),
        body,
        raw,
        extra_dirs,
        truncated,
    })
}

/// Remove a leading YAML front-matter block (`--- ... ---`) from a Markdown file.
pub(crate) fn strip_front_matter(text: &str) -> &str {
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = trimmed.strip_prefix("---") else {
        return trimmed;
    };
    // Require line break after opening `---`.
    let rest = if let Some(r) = rest.strip_prefix("\r\n") {
        r
    } else if let Some(r) = rest.strip_prefix('\n') {
        r
    } else {
        return trimmed;
    };
    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        let content = line.trim_end_matches(&['\r', '\n'][..]).trim();
        offset += line.len();
        if content == "---" {
            return &rest[offset..];
        }
    }
    trimmed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_yaml_front_matter() {
        let md = "---\nname: demo\ndescription: >-\n  hello\n---\n\n# Heading\nBody";
        assert_eq!(strip_front_matter(md).trim(), "# Heading\nBody");
        assert_eq!(strip_front_matter("# No frontmatter\nText"), "# No frontmatter\nText");
    }

    #[test]
    fn normalizes_paths_consistently() {
        let a = normalize_path_key(r"\\?\C:\Users\Dev\Repo\");
        let b = normalize_path_key("C:/Users/Dev/Repo");
        assert_eq!(a, b);
    }

    #[test]
    fn read_skill_document_rejects_outside_roots() {
        let tmp = std::env::temp_dir().join(format!("neuron-ext-sec-{}", uuid::Uuid::new_v4()));
        let home = tmp.join("home");
        let outside = tmp.join("secret.md");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(&outside, "# secret").unwrap();

        let err = read_skill_document(&outside, &home, &[]).unwrap_err();
        assert!(matches!(err, AppError::Invalid(_)));

        let skill_dir = home.join(".agents").join("skills").join("demo");
        std::fs::create_dir_all(skill_dir.join("scripts")).unwrap();
        let skill_file = skill_dir.join("SKILL.md");
        std::fs::write(&skill_file, "---\nname: demo\ndescription: Test skill\n---\n\n# Demo\nHello").unwrap();

        let doc = read_skill_document(&skill_file, &home, &[]).unwrap();
        assert_eq!(doc.name, "demo");
        assert_eq!(doc.description, "Test skill");
        assert_eq!(doc.body, "# Demo\nHello");
        assert_eq!(doc.extra_dirs, vec!["scripts".to_string()]);
        assert!(!doc.truncated);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn allows_linked_skill_folder_but_rejects_sibling_outside_target() {
        let tmp = std::env::temp_dir().join(format!("neuron-ext-link-{}", uuid::Uuid::new_v4()));
        let home = tmp.join("home");
        let skills_root = home.join(".agents").join("skills");
        let external_parent = tmp.join("external");
        let external_skill = external_parent.join("linked-skill");
        let sibling_secret = external_parent.join("secret.md");

        std::fs::create_dir_all(&skills_root).unwrap();
        std::fs::create_dir_all(&external_skill).unwrap();
        std::fs::write(external_skill.join("SKILL.md"), "---\nname: linked-skill\ndescription: Linked\n---\n# Hi")
            .unwrap();
        std::fs::write(&sibling_secret, "# Secret").unwrap();

        let link_path = skills_root.join("linked-skill");
        #[cfg(windows)]
        let linked = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link_path)
            .arg(&external_skill)
            .status()
            .is_ok_and(|s| s.success());
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&external_skill, &link_path).is_ok();

        if linked {
            assert!(is_allowed_open_path(&link_path, &home, &[]));
            assert!(is_allowed_open_path(&link_path.join("SKILL.md"), &home, &[]));
            assert!(!is_allowed_open_path(&sibling_secret, &home, &[]));

            let doc = read_skill_document(&link_path.join("SKILL.md"), &home, &[]).unwrap();
            assert_eq!(doc.name, "linked-skill");
            assert_eq!(doc.body, "# Hi");
            assert!(read_skill_document(&sibling_secret, &home, &[]).is_err());
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
