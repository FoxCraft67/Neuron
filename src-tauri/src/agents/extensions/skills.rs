//! Skill & custom slash-command discovery across Claude Code, Antigravity, and Codex.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::agents::events::AgentKind;
use crate::agents::slash::front_matter;

use super::{
    ExtensionLocation, ExtensionLocationKind, ExtensionScope, SkillEntry, agent_rank, is_link, strip_front_matter,
};

const EXTRA_SUBDIRS: [&str; 4] = ["scripts", "references", "examples", "resources"];
const MAX_COMMAND_DEPTH: usize = 3;

/// Global skill/command roots scanned across all agents (also used for path validation).
pub(crate) fn global_skill_roots(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".claude").join("skills"),
        home.join(".claude").join("commands"),
        home.join(".codex").join("skills"),
        home.join(".agents").join("skills"),
        home.join(".gemini").join("antigravity-cli").join("skills"),
        home.join(".gemini").join("antigravity-cli").join("builtin").join("skills"),
        home.join(".gemini").join("config").join("skills"),
    ]
}

/// Project skill/command roots under `cwd` (also used for path validation).
pub(crate) fn project_skill_roots(cwd: &Path) -> Vec<PathBuf> {
    vec![
        cwd.join(".claude").join("skills"),
        cwd.join(".claude").join("commands"),
        cwd.join(".codex").join("skills"),
        cwd.join(".agents").join("skills"),
        cwd.join(".agent").join("skills"),
        cwd.join(".agents").join("plugins"),
        cwd.join(".agent").join("plugins"),
    ]
}

pub(crate) fn locations_for(agent: AgentKind, home: &Path, cwd: Option<&Path>) -> Vec<ExtensionLocation> {
    let mut list = Vec::new();
    let push = |list: &mut Vec<ExtensionLocation>, scope: ExtensionScope, label: &str, path: PathBuf| {
        let exists = path.exists();
        list.push(ExtensionLocation {
            agent,
            kind: ExtensionLocationKind::Skills,
            scope,
            label: label.into(),
            path: path.display().to_string(),
            exists,
        });
    };
    match agent {
        AgentKind::ClaudeCode => {
            if let Some(dir) = cwd {
                push(&mut list, ExtensionScope::Project, ".claude/skills", dir.join(".claude").join("skills"));
                push(&mut list, ExtensionScope::Project, ".claude/commands", dir.join(".claude").join("commands"));
                push(&mut list, ExtensionScope::Project, ".agents/skills", dir.join(".agents").join("skills"));
            }
            push(&mut list, ExtensionScope::User, "~/.claude/skills", home.join(".claude").join("skills"));
            push(&mut list, ExtensionScope::User, "~/.claude/commands", home.join(".claude").join("commands"));
            push(&mut list, ExtensionScope::User, "~/.agents/skills", home.join(".agents").join("skills"));
        }
        AgentKind::Antigravity => {
            if let Some(dir) = cwd {
                push(&mut list, ExtensionScope::Project, ".agents/skills", dir.join(".agents").join("skills"));
            }
            push(
                &mut list,
                ExtensionScope::User,
                "~/.gemini/antigravity-cli/skills",
                home.join(".gemini").join("antigravity-cli").join("skills"),
            );
            let cfg_skills = home.join(".gemini").join("config").join("skills");
            if cfg_skills.exists() {
                push(&mut list, ExtensionScope::User, "~/.gemini/config/skills", cfg_skills);
            }
            push(
                &mut list,
                ExtensionScope::Builtin,
                "~/.gemini/antigravity-cli/builtin/skills",
                home.join(".gemini").join("antigravity-cli").join("builtin").join("skills"),
            );
        }
        AgentKind::Codex => {
            if let Some(dir) = cwd {
                push(&mut list, ExtensionScope::Project, ".codex/skills", dir.join(".codex").join("skills"));
                push(&mut list, ExtensionScope::Project, ".agents/skills", dir.join(".agents").join("skills"));
            }
            push(&mut list, ExtensionScope::User, "~/.codex/skills", home.join(".codex").join("skills"));
            push(&mut list, ExtensionScope::User, "~/.agents/skills", home.join(".agents").join("skills"));
        }
        AgentKind::Generic => {}
    }
    list
}

/// Optional subdirectories present beside `SKILL.md` (`scripts`, `references`, `examples`, `resources`).
pub(crate) fn detect_extra_dirs(dir: &Path) -> Vec<String> {
    EXTRA_SUBDIRS.iter().filter(|sub| dir.join(sub).is_dir()).map(|s| (*s).to_string()).collect()
}

/// Collect skills across `agents`, annotating shared files and per-agent name overrides.
pub(crate) fn collect(agents: &[AgentKind], home: &Path, cwd: Option<&Path>) -> Vec<SkillEntry> {
    let mut raw: Vec<(PathBuf, SkillEntry)> = Vec::new();
    for &agent in agents {
        let mut per_agent = collect_for_agent(agent, home, cwd);
        mark_agent_overrides(&mut per_agent);
        raw.extend(per_agent);
    }

    // Detect canonical skill files shared by multiple agents (e.g. `~/.agents/skills`, `<cwd>/.agents/skills`).
    let mut agents_by_canon: HashMap<PathBuf, Vec<AgentKind>> = HashMap::new();
    for (canon, entry) in &raw {
        let list = agents_by_canon.entry(canon.clone()).or_default();
        if !list.contains(&entry.agent) {
            list.push(entry.agent);
        }
    }

    let mut out: Vec<SkillEntry> = raw
        .into_iter()
        .map(|(canon, mut entry)| {
            if let Some(all_agents) = agents_by_canon.get(&canon) {
                let mut others: Vec<AgentKind> = all_agents.iter().copied().filter(|&a| a != entry.agent).collect();
                others.sort_by_key(|&a| agent_rank(a));
                entry.shared_with = others;
            }
            entry
        })
        .collect();

    out.sort_by(|a, b| {
        agent_rank(a.agent)
            .cmp(&agent_rank(b.agent))
            .then_with(|| a.scope.cmp(&b.scope))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    out
}

fn collect_for_agent(agent: AgentKind, home: &Path, cwd: Option<&Path>) -> Vec<(PathBuf, SkillEntry)> {
    let mut out: Vec<(PathBuf, SkillEntry)> = Vec::new();
    let mut seen_canon: HashSet<PathBuf> = HashSet::new();

    match agent {
        AgentKind::ClaudeCode => {
            if let Some(dir) = cwd {
                scan_skill_dir(
                    agent,
                    &dir.join(".claude").join("skills"),
                    ExtensionScope::Project,
                    None,
                    &mut seen_canon,
                    &mut out,
                );
                scan_commands_dir(
                    agent,
                    &dir.join(".claude").join("commands"),
                    ExtensionScope::Project,
                    &mut seen_canon,
                    &mut out,
                );
                scan_skill_dir(
                    agent,
                    &dir.join(".agents").join("skills"),
                    ExtensionScope::Project,
                    None,
                    &mut seen_canon,
                    &mut out,
                );
            }
            scan_skill_dir(
                agent,
                &home.join(".claude").join("skills"),
                ExtensionScope::User,
                None,
                &mut seen_canon,
                &mut out,
            );
            scan_commands_dir(
                agent,
                &home.join(".claude").join("commands"),
                ExtensionScope::User,
                &mut seen_canon,
                &mut out,
            );
            scan_skill_dir(
                agent,
                &home.join(".agents").join("skills"),
                ExtensionScope::User,
                None,
                &mut seen_canon,
                &mut out,
            );
        }
        AgentKind::Antigravity => {
            if let Some(dir) = cwd {
                scan_skill_dir(
                    agent,
                    &dir.join(".agents").join("skills"),
                    ExtensionScope::Project,
                    None,
                    &mut seen_canon,
                    &mut out,
                );
                scan_skill_dir(
                    agent,
                    &dir.join(".agent").join("skills"),
                    ExtensionScope::Project,
                    None,
                    &mut seen_canon,
                    &mut out,
                );
                for rel in [".agents", ".agent"] {
                    scan_plugin_skills(agent, &dir.join(rel).join("plugins"), &mut seen_canon, &mut out);
                }
            }
            scan_skill_dir(
                agent,
                &home.join(".gemini").join("antigravity-cli").join("skills"),
                ExtensionScope::User,
                None,
                &mut seen_canon,
                &mut out,
            );
            scan_skill_dir(
                agent,
                &home.join(".gemini").join("config").join("skills"),
                ExtensionScope::User,
                None,
                &mut seen_canon,
                &mut out,
            );
            scan_skill_dir(
                agent,
                &home.join(".gemini").join("antigravity-cli").join("builtin").join("skills"),
                ExtensionScope::Builtin,
                None,
                &mut seen_canon,
                &mut out,
            );
        }
        AgentKind::Codex => {
            if let Some(dir) = cwd {
                scan_skill_dir(
                    agent,
                    &dir.join(".agents").join("skills"),
                    ExtensionScope::Project,
                    None,
                    &mut seen_canon,
                    &mut out,
                );
                scan_skill_dir(
                    agent,
                    &dir.join(".codex").join("skills"),
                    ExtensionScope::Project,
                    None,
                    &mut seen_canon,
                    &mut out,
                );
            }
            let codex_user = home.join(".codex").join("skills");
            scan_skill_dir(agent, &codex_user, ExtensionScope::User, None, &mut seen_canon, &mut out);
            scan_skill_dir(
                agent,
                &home.join(".agents").join("skills"),
                ExtensionScope::User,
                None,
                &mut seen_canon,
                &mut out,
            );
            scan_skill_dir(
                agent,
                &codex_user.join(".system"),
                ExtensionScope::Builtin,
                None,
                &mut seen_canon,
                &mut out,
            );
        }
        AgentKind::Generic => {}
    }

    out
}

fn mark_agent_overrides(entries: &mut [(PathBuf, SkillEntry)]) {
    let mut winner_by_name: HashMap<String, ExtensionScope> = HashMap::new();
    for (_, entry) in entries.iter() {
        let key = entry.name.to_lowercase();
        winner_by_name.entry(key).or_insert(entry.scope);
    }
    for (_, entry) in entries.iter_mut() {
        if let Some(&winner) = winner_by_name.get(&entry.name.to_lowercase())
            && winner < entry.scope
        {
            entry.overridden_by = Some(winner);
        }
    }
}

fn scan_skill_dir(
    agent: AgentKind,
    dir: &Path,
    scope: ExtensionScope,
    plugin_name: Option<String>,
    seen_canon: &mut HashSet<PathBuf>,
    out: &mut Vec<(PathBuf, SkillEntry)>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        if !path.is_dir() {
            continue;
        }
        let Some(folder_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // Skip hidden helper folders like `.system` (scanned separately as `Builtin`).
        if folder_name.starts_with('.') {
            continue;
        }
        let skill_file = path.join("SKILL.md");
        if !skill_file.is_file() {
            continue;
        }
        let canon = std::fs::canonicalize(&skill_file).unwrap_or_else(|_| skill_file.clone());
        if !seen_canon.insert(canon.clone()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&skill_file) else {
            continue;
        };
        let fm = front_matter(&text);
        let name = fm.get("name").cloned().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| folder_name.to_string());
        let description = fm
            .get("description")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| fallback_description(&text));

        out.push((
            canon,
            SkillEntry {
                agent,
                name,
                description: compact_line(&description, 220),
                scope,
                file_path: skill_file.display().to_string(),
                dir_path: path.display().to_string(),
                plugin_name: plugin_name.clone(),
                extra_dirs: detect_extra_dirs(&path),
                shared_with: Vec::new(),
                overridden_by: None,
                can_delete: matches!(scope, ExtensionScope::User | ExtensionScope::Project),
                is_symlink: is_link(&path),
            },
        ));
    }
}

fn scan_plugin_skills(
    agent: AgentKind,
    plugins_dir: &Path,
    seen_canon: &mut HashSet<PathBuf>,
    out: &mut Vec<(PathBuf, SkillEntry)>,
) {
    let Ok(entries) = std::fs::read_dir(plugins_dir) else { return };
    for entry in entries.flatten() {
        let pdir = entry.path();
        if !pdir.is_dir() {
            continue;
        }
        let skills_dir = pdir.join("skills");
        if !skills_dir.is_dir() {
            continue;
        }
        let plugin_name = std::fs::read_to_string(pdir.join("plugin.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_string))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());
        scan_skill_dir(agent, &skills_dir, ExtensionScope::Plugin, Some(plugin_name), seen_canon, out);
    }
}

/// Claude Code custom commands (`<dir>/*.md` or `<dir>/sub/cmd.md` → `sub:cmd`).
fn scan_commands_dir(
    agent: AgentKind,
    root: &Path,
    scope: ExtensionScope,
    seen_canon: &mut HashSet<PathBuf>,
    out: &mut Vec<(PathBuf, SkillEntry)>,
) {
    if !root.is_dir() {
        return;
    }
    scan_commands_walk(agent, root, root, scope, 0, seen_canon, out);
}

fn scan_commands_walk(
    agent: AgentKind,
    root: &Path,
    current: &Path,
    scope: ExtensionScope,
    depth: usize,
    seen_canon: &mut HashSet<PathBuf>,
    out: &mut Vec<(PathBuf, SkillEntry)>,
) {
    if depth > MAX_COMMAND_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(current) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.starts_with('.')) {
                scan_commands_walk(agent, root, &path, scope, depth + 1, seen_canon, out);
            }
            continue;
        }
        if !path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md")) {
            continue;
        }
        let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen_canon.insert(canon.clone()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let fm = front_matter(&text);
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let default_name = rel
            .with_extension("")
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(":");
        let name = fm.get("name").cloned().filter(|s| !s.trim().is_empty()).unwrap_or(default_name);
        let description = fm
            .get("description")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| fallback_description(&text));
        let dir_path = path.parent().unwrap_or(root).display().to_string();

        out.push((
            canon,
            SkillEntry {
                agent,
                name,
                description: compact_line(&description, 220),
                scope,
                file_path: path.display().to_string(),
                dir_path,
                plugin_name: None,
                extra_dirs: Vec::new(),
                shared_with: Vec::new(),
                overridden_by: None,
                can_delete: matches!(scope, ExtensionScope::User | ExtensionScope::Project),
                is_symlink: is_link(&path),
            },
        ));
    }
}

fn fallback_description(text: &str) -> String {
    strip_front_matter(text)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("")
        .to_string()
}

fn compact_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        format!("{}…", flat.chars().take(max.saturating_sub(1)).collect::<String>())
    } else {
        flat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_shared_overridden_and_builtin_skills() {
        let tmp = std::env::temp_dir().join(format!("neuron-skills-{}", uuid::Uuid::new_v4()));
        let home = tmp.join("home");
        let repo = tmp.join("repo");

        // Shared user skill in `~/.agents/skills/common-skill` (discovered by Claude & Codex).
        let shared = home.join(".agents").join("skills").join("common-skill");
        std::fs::create_dir_all(shared.join("references")).unwrap();
        std::fs::write(shared.join("SKILL.md"), "---\nname: common-skill\ndescription: Global skill\n---\nBody")
            .unwrap();

        // Project override in `<repo>/.codex/skills/common-skill` (overrides user for Codex).
        let proj_override = repo.join(".codex").join("skills").join("common-skill");
        std::fs::create_dir_all(&proj_override).unwrap();
        std::fs::write(
            proj_override.join("SKILL.md"),
            "---\nname: common-skill\ndescription: Project skill\n---\nBody",
        )
        .unwrap();

        // Codex builtin `.system` skill.
        let codex_sys = home.join(".codex").join("skills").join(".system").join("sys-tool");
        std::fs::create_dir_all(&codex_sys).unwrap();
        std::fs::write(codex_sys.join("SKILL.md"), "---\nname: sys-tool\ndescription: Builtin\n---\nBody").unwrap();

        // Claude nested command `<repo>/.claude/commands/git/deploy.md`.
        let cmd_dir = repo.join(".claude").join("commands").join("git");
        std::fs::create_dir_all(&cmd_dir).unwrap();
        std::fs::write(cmd_dir.join("deploy.md"), "---\ndescription: Deploy helper\n---\nRun deploy").unwrap();

        let list = collect(&[AgentKind::ClaudeCode, AgentKind::Antigravity, AgentKind::Codex], &home, Some(&repo));

        // Shared file across Claude & Codex.
        let claude_shared = list.iter().find(|s| s.agent == AgentKind::ClaudeCode && s.name == "common-skill").unwrap();
        assert_eq!(claude_shared.shared_with, vec![AgentKind::Codex]);
        assert_eq!(claude_shared.extra_dirs, vec!["references".to_string()]);

        // Codex user entry is overridden by Project.
        let codex_user = list
            .iter()
            .find(|s| s.agent == AgentKind::Codex && s.name == "common-skill" && s.scope == ExtensionScope::User)
            .unwrap();
        assert_eq!(codex_user.overridden_by, Some(ExtensionScope::Project));

        // Codex `.system` entry is tagged Builtin.
        let codex_builtin = list.iter().find(|s| s.agent == AgentKind::Codex && s.name == "sys-tool").unwrap();
        assert_eq!(codex_builtin.scope, ExtensionScope::Builtin);

        // Claude command `git:deploy`.
        let cmd = list.iter().find(|s| s.agent == AgentKind::ClaudeCode && s.name == "git:deploy").unwrap();
        assert_eq!(cmd.description, "Deploy helper");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
