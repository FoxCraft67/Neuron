//! Names of the participants: the model each one runs (« Opus-5.6 », « GPT-6-Luna »), and who a text mentions.
//! `src/lib/group.ts` follows the same rules (names shown before the chat exists, highlighted mentions).

use crate::agents::catalog::ProviderCatalog;
use crate::agents::events::AgentKind;

/// A participant as others call it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub id: String,
    pub handle: String,
    pub agent: AgentKind,
}

/// When its model is unknown.
fn provider_name(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::ClaudeCode => "Claude",
        AgentKind::Codex => "Codex",
        AgentKind::Antigravity => "Antigravity",
        AgentKind::Generic => "CLI",
    }
}

/// Name given by a model (`None`: the CLI's default one).
pub fn model_name(catalog: &[ProviderCatalog], agent: AgentKind, model: Option<&str>) -> String {
    let provider = catalog.iter().find(|p| p.agent == agent);
    let id = model.filter(|m| !m.is_empty()).or_else(|| provider.and_then(|p| p.default_model.as_deref()));
    let Some(id) = id else { return provider_name(agent).to_string() };
    let info = provider.and_then(|p| {
        p.models
            .iter()
            .find(|m| m.id == id || m.effort_models.as_ref().is_some_and(|levels| levels.values().any(|v| v == id)))
    });
    let label = info.map_or(id, |m| m.label.as_str());
    // « Claude Opus 5.6 (1M) » -> « Opus-5.6 »
    let label = label.split(['(', '[']).next().unwrap_or_default().trim();
    let label = match label.get(..7) {
        Some(head) if head.eq_ignore_ascii_case("claude ") || head.eq_ignore_ascii_case("claude-") => &label[7..],
        _ => label,
    };
    let mut name = String::new();
    for c in label.chars() {
        if c.is_alphanumeric() || matches!(c, '.' | '_') {
            name.push(c);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = name.trim_matches(['-', '.', '_']);
    match (name.is_empty(), info) {
        (true, _) => provider_name(agent).to_string(),
        (_, Some(_)) => name.to_string(),
        (_, None) => name.split('-').map(capitalized).collect::<Vec<_>>().join("-"),
    }
}

/// A bare model id has no capitals: `gpt-6.1-sol` -> `GPT-6.1-Sol`.
fn capitalized(word: &str) -> String {
    if word == "gpt" {
        return "GPT".into();
    }
    let mut chars = word.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// `base`, or `base-2`, `base-3`… when it is taken.
pub fn free_name(base: &str, taken: &[String]) -> String {
    let mut name = base.to_string();
    let mut n = 1;
    while taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
        n += 1;
        name = format!("{base}-{n}");
    }
    name
}

pub fn unique(bases: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for base in bases {
        names.push(free_name(base, &names));
    }
    names
}

/// `handle` already says `base` (« Opus-5.6-2 » for « Opus-5.6 »).
pub fn is_named(handle: &str, base: &str) -> bool {
    handle.strip_prefix(base).is_some_and(|rest| {
        rest.is_empty()
            || rest.strip_prefix('-').is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    })
}

/// Participants mentioned in `text` (`@Opus-5.6`, `@all`). Case-insensitive.
pub fn mentions(text: &str, members: &[Named]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut before: Option<char> = None;
    for (i, c) in text.char_indices() {
        let prev = before.replace(c);
        if c != '@' || prev.is_some_and(|p| p.is_alphanumeric() || p == '`' || p == '/') {
            continue;
        }
        let word: String =
            text[i + 1..].chars().take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
        // `@types/node`: not a mention.
        if text[i + 1 + word.len()..].starts_with('/') {
            continue;
        }
        for id in named(word.trim_end_matches(['-', '_', '.']), members) {
            if !found.contains(&id) {
                found.push(id);
            }
        }
    }
    found
}

/// Who `name` stands for: a full name, everyone, the start of a name (`opus`), or the usual names of the agents
/// (`claude`, `chatgpt`, `gemini-2` = the second one).
fn named(name: &str, members: &[Named]) -> Vec<String> {
    let name = name.to_lowercase();
    if name.is_empty() {
        return Vec::new();
    }
    if matches!(name.as_str(), "all" | "tous" | "everyone" | "everybody") {
        return members.iter().map(|m| m.id.clone()).collect();
    }
    let one = |m: Option<&Named>| m.map(|m| vec![m.id.clone()]);
    let exact = members.iter().find(|m| m.handle.to_lowercase() == name);
    let start = || {
        members
            .iter()
            .find(|m| m.handle.to_lowercase().strip_prefix(&name).is_some_and(|rest| rest.starts_with(['-', '.', '_'])))
    };
    let alias = || {
        let (word, nth) = match name.rsplit_once('-') {
            Some((word, n)) => (word, n.parse::<usize>().ok()?.checked_sub(1)?),
            None => (name.as_str(), 0),
        };
        let agent = match word {
            "claude" => AgentKind::ClaudeCode,
            "codex" | "chatgpt" | "gpt" => AgentKind::Codex,
            "antigravity" | "gemini" => AgentKind::Antigravity,
            _ => return None,
        };
        members.iter().filter(|m| m.agent == agent).nth(nth)
    };
    one(exact.or_else(start).or_else(alias)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::catalog::{parse_agy_models, parse_codex_models};

    fn group(list: &[(&str, &str, AgentKind)]) -> Vec<Named> {
        list.iter().map(|(id, h, agent)| Named { id: id.to_string(), handle: h.to_string(), agent: *agent }).collect()
    }

    #[test]
    fn names_come_from_the_models() {
        let provider = |agent, models, default: Option<&str>| ProviderCatalog {
            agent,
            label: String::new(),
            available: true,
            models,
            default_model: default.map(str::to_string),
            note: None,
        };
        let agy = "gemini-4-neon-high\tGemini Neon (High)\ngemini-4-neon-low\tGemini Neon (Low)\n";
        let codex = r#"{"models":[{"slug":"gpt-6-luna","display_name":"GPT-6-Luna","visibility":"list"}]}"#;
        let catalog = [
            provider(AgentKind::ClaudeCode, Vec::new(), Some("claude-opus-5-6")),
            provider(AgentKind::Antigravity, parse_agy_models(agy), Some("gemini-4-neon-low")),
            provider(AgentKind::Codex, parse_codex_models(codex), None),
        ];
        let name = |agent, model| model_name(&catalog, agent, model);
        assert_eq!(name(AgentKind::ClaudeCode, None), "Opus-5-6");
        assert_eq!(name(AgentKind::Codex, Some("gpt-6.1-sol")), "GPT-6.1-Sol");
        assert_eq!(name(AgentKind::ClaudeCode, Some("claude-opus-5.6[1m]")), "Opus-5.6");
        assert_eq!(name(AgentKind::Antigravity, None), "Gemini-Neon");
        assert_eq!(name(AgentKind::Antigravity, Some("gemini-4-neon-high")), "Gemini-Neon");
        assert_eq!(name(AgentKind::Codex, Some("gpt-6-luna")), "GPT-6-Luna");
        assert_eq!(name(AgentKind::Codex, None), "Codex");
        assert_eq!(model_name(&[], AgentKind::ClaudeCode, None), "Claude");
    }

    #[test]
    fn names_are_unique() {
        let bases = ["Opus-5.6", "Codex", "Opus-5.6", "Opus-5.6"].map(str::to_string);
        assert_eq!(unique(&bases), ["Opus-5.6", "Codex", "Opus-5.6-2", "Opus-5.6-3"]);
        assert!(is_named("Opus-5.6-2", "Opus-5.6") && is_named("Codex", "Codex"));
        assert!(!is_named("GPT-6-Luna", "GPT-6") && !is_named("Claude", "Opus-5.6"));
    }

    #[test]
    fn reads_mentions() {
        let members = group(&[
            ("a", "Opus-5.6", AgentKind::ClaudeCode),
            ("b", "Opus-5.6-2", AgentKind::ClaudeCode),
            ("c", "GPT-6-Luna", AgentKind::Codex),
            ("d", "Gemini-Neon", AgentKind::Antigravity),
        ]);
        let m = |t: &str| mentions(t, &members);
        assert_eq!(m("@opus-5.6, tu peux relire ?"), ["a"]);
        assert_eq!(m("Vois avec @Opus-5.6-2 et @GPT-6-Luna."), ["b", "c"]);
        // Shortened, or by the agent's usual name.
        assert_eq!(m("@opus puis @gemini"), ["a", "d"]);
        assert_eq!(m("@Claude, @claude-2 et @chatgpt"), ["a", "b", "c"]);
        assert_eq!(m("@tous on y va").len(), 4);
        assert!(m("npm i @codex/sdk, moi@codex.fr, `@claude`, @types/node, @codex.com, @claude-3").is_empty());
    }
}
