//! End-of-turn summary written by the agent itself.
//!
//! Every agent is asked (Neuron intro) to end its final answer with a hidden line
//! `<!-- neuron: ok | One-sentence summary -->` (`ok` / `partiel` / `échec`). Neuron reads it for the
//! notification and hides it in the chat. Without the line, the first sentence of the answer is used.

use serde::Serialize;
use ts_rs::TS;

/// How the agent judged its own work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TurnOutcome {
    Success,
    Partial,
    Failure,
    /// No summary line: nothing said about success.
    Unknown,
}

/// Parsed `<!-- neuron: … -->` marker (or fallback to the first sentence when missing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnMarker {
    pub outcome: TurnOutcome,
    pub summary: String,
    pub title: Option<String>,
}

/// Longest summary kept (a notification shows ~2 lines).
const MAX_CHARS: usize = 180;
/// Longest auto-generated chat title kept.
const MAX_TITLE_CHARS: usize = 60;

fn outcome_of(word: &str) -> Option<TurnOutcome> {
    match word.trim().to_lowercase().as_str() {
        "ok" | "succès" | "succes" | "success" | "done" | "réussi" => Some(TurnOutcome::Success),
        "partiel" | "partial" | "partielle" => Some(TurnOutcome::Partial),
        "échec" | "echec" | "fail" | "failed" | "failure" | "erreur" | "error" => Some(TurnOutcome::Failure),
        _ => None,
    }
}

fn shorten_to(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let cut: String = flat.chars().take(max_chars - 1).collect();
    format!("{}…", cut.trim_end())
}

fn shorten(text: &str) -> String {
    shorten_to(text, MAX_CHARS)
}

fn strip_title_prefix(segment: &str) -> Option<&str> {
    let trimmed = segment.trim();
    let (prefix, rest) = trimmed.split_once(':')?;
    if prefix.eq_ignore_ascii_case("titre") || prefix.eq_ignore_ascii_case("title") { Some(rest) } else { None }
}

fn clean_title(raw: &str) -> Option<String> {
    let stripped = raw.replace("**", "").replace('`', "");
    let trimmed = stripped.trim().trim_matches(['"', '\'', '«', '»', '“', '”', '‘', '’']).trim();
    let short = shorten_to(trimmed, MAX_TITLE_CHARS);
    if short.is_empty() { None } else { Some(short) }
}

/// The agent's `<!-- neuron: … -->` line (the last one), if any.
fn marker(text: &str) -> Option<TurnMarker> {
    let mut rest = text;
    let mut found = None;
    while let Some(start) = rest.find("<!--") {
        let after = &rest[start + 4..];
        let Some(end) = after.find("-->") else { break };
        let body = after[..end].trim();
        if let Some(inner) = body.strip_prefix("neuron").and_then(|b| b.trim_start().strip_prefix(':')) {
            let mut segments = inner.split('|');
            if let Some(outcome) = segments.next().and_then(outcome_of) {
                let mut summary_parts = Vec::new();
                let mut title = None;
                for seg in segments {
                    if let Some(raw_title) = strip_title_prefix(seg) {
                        title = clean_title(raw_title);
                    } else {
                        let trimmed = seg.trim();
                        if !trimmed.is_empty() {
                            summary_parts.push(trimmed);
                        }
                    }
                }
                found = Some(TurnMarker { outcome, summary: shorten(&summary_parts.join(" | ")), title });
            }
        }
        rest = &after[end + 3..];
    }
    found
}

/// First sentence of the visible answer (markdown noise removed), for agents that skipped the summary line.
fn first_sentence(text: &str) -> String {
    let visible: String = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("```") && !l.starts_with("<!--") && !l.starts_with('|'))
        .map(|l| l.trim_start_matches(['#', '>', '-', '*', ' ']).to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let visible = visible.replace("**", "").replace('`', "");
    let end = visible
        .char_indices()
        .find(|&(i, c)| matches!(c, '.' | '!' | '?') && visible[i + c.len_utf8()..].starts_with(' '))
        .map_or(visible.len(), |(i, c)| i + c.len_utf8());
    shorten(&visible[..end])
}

/// Full end-of-turn marker (outcome, summary, optional chat title) from the agent's last message.
pub fn turn_marker(last_text: &str) -> TurnMarker {
    match marker(last_text) {
        Some(TurnMarker { outcome, summary, title }) if !summary.is_empty() => TurnMarker { outcome, summary, title },
        Some(TurnMarker { outcome, title, .. }) => TurnMarker { outcome, summary: first_sentence(last_text), title },
        None => TurnMarker { outcome: TurnOutcome::Unknown, summary: first_sentence(last_text), title: None },
    }
}

/// Summary of a finished turn from the agent's last message.
pub fn turn_summary(last_text: &str) -> (TurnOutcome, String) {
    let m = turn_marker(last_text);
    (m.outcome, m.summary)
}

/// If `line` ends with an unquoted `<!-- neuron: … -->` marker, return the prefix before it (trimmed right).
fn strip_marker_from_line(line: &str) -> Option<&str> {
    let trimmed_end = line.trim_end_matches([' ', '\t']);
    let without_close = trimmed_end.strip_suffix("-->")?;
    let open = without_close.rfind("<!--")?;
    let before = &without_close[..open];
    if !before.is_empty() && !before.ends_with([' ', '\t']) {
        return None;
    }
    let body = without_close[open + 4..].trim();
    if body.len() < 6 || !body.as_bytes()[..6].eq_ignore_ascii_case(b"neuron") {
        return None;
    }
    if !body[6..].trim_start().starts_with(':') {
        return None;
    }
    Some(before.trim_end_matches([' ', '\t']))
}

/// Remove hidden `<!-- neuron: … -->` summary lines from an assistant message.
/// Keeps other HTML comments and inline examples quoted in backticks.
pub fn strip_marker(text: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(prefix) = strip_marker_from_line(line) {
            if !prefix.is_empty() {
                kept.push(prefix);
            }
        } else {
            kept.push(line);
        }
    }
    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }
    kept.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_agent_summary_line() {
        let text = "J'ai corrigé le bug.\n\nDétails…\n\n<!-- neuron: ok | Bug de connexion corrigé, tests verts -->";
        assert_eq!(turn_summary(text), (TurnOutcome::Success, "Bug de connexion corrigé, tests verts".into()));
        let text = "<!-- neuron: échec | Impossible d'installer la dépendance (réseau) -->";
        assert_eq!(turn_summary(text).0, TurnOutcome::Failure);
        let text = "<!--neuron:partiel|Deux fichiers sur trois migrés-->";
        assert_eq!(turn_summary(text), (TurnOutcome::Partial, "Deux fichiers sur trois migrés".into()));
    }

    #[test]
    fn falls_back_to_the_first_sentence() {
        let text = "## Résultat\n**Le fichier** `a.rs` est prêt. Ensuite il faudra tester.";
        assert_eq!(turn_summary(text), (TurnOutcome::Unknown, "Résultat Le fichier a.rs est prêt.".into()));
        assert_eq!(turn_summary("").1, "");
        let long = "mot ".repeat(100);
        assert!(turn_summary(&long).1.chars().count() <= MAX_CHARS);
    }

    #[test]
    fn other_html_comments_are_ignored() {
        let text = "Voilà.\n<!-- note interne -->";
        assert_eq!(turn_summary(text), (TurnOutcome::Unknown, "Voilà.".into()));
        assert_eq!(
            turn_marker(text),
            TurnMarker { outcome: TurnOutcome::Unknown, summary: "Voilà.".into(), title: None }
        );
    }

    #[test]
    fn parses_marker_with_fr_and_en_titles() {
        let fr = "Détails.\n<!-- neuron: ok | Résumé clair | titre: Infos matérielles du serveur -->";
        assert_eq!(
            turn_marker(fr),
            TurnMarker {
                outcome: TurnOutcome::Success,
                summary: "Résumé clair".into(),
                title: Some("Infos matérielles du serveur".into()),
            }
        );

        let en = "<!-- neuron: partiel | Half done | TITLE: \"Fix `login` **flow**\" -->";
        assert_eq!(
            turn_marker(en),
            TurnMarker {
                outcome: TurnOutcome::Partial,
                summary: "Half done".into(),
                title: Some("Fix login flow".into())
            }
        );

        let apostrophe = "<!-- neuron: ok | Fait | titre: « Correction de l'auth » -->";
        assert_eq!(turn_marker(apostrophe).title.as_deref(), Some("Correction de l'auth"));
    }

    #[test]
    fn handles_missing_or_empty_title_and_pipes_in_summary() {
        let no_title = "<!-- neuron: ok | Résumé simple -->";
        assert_eq!(
            turn_marker(no_title),
            TurnMarker { outcome: TurnOutcome::Success, summary: "Résumé simple".into(), title: None }
        );

        let empty_title = "<!-- neuron: ok | Résumé simple | titre:   -->";
        assert_eq!(
            turn_marker(empty_title),
            TurnMarker { outcome: TurnOutcome::Success, summary: "Résumé simple".into(), title: None }
        );

        let piped = "<!-- neuron: ok | Étape 1 | Étape 2 -->";
        assert_eq!(
            turn_marker(piped),
            TurnMarker { outcome: TurnOutcome::Success, summary: "Étape 1 | Étape 2".into(), title: None }
        );

        let long_title = format!("<!-- neuron: ok | Résumé | title: {} -->", "mot ".repeat(30));
        let title = turn_marker(&long_title).title.unwrap();
        assert!(title.chars().count() <= MAX_TITLE_CHARS);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn strip_marker_removes_summary_line_and_keeps_other_content() {
        assert_eq!(strip_marker("J'ai corrigé le bug.\n\n<!-- neuron: ok | Bug corrigé -->"), "J'ai corrigé le bug.");
        assert_eq!(
            strip_marker("Ligne 1\nLigne 2\n<!-- NEURON: partiel | En cours | titre: Test -->  \n"),
            "Ligne 1\nLigne 2"
        );
        assert_eq!(strip_marker("Fait. <!-- neuron: ok | Terminé -->"), "Fait.");
        assert_eq!(strip_marker("<!-- neuron: ok | Seul -->"), "");
        assert_eq!(strip_marker("Texte.\n<!-- autre commentaire -->"), "Texte.\n<!-- autre commentaire -->");
        assert_eq!(
            strip_marker("Utilise `<!-- neuron: ok | résumé -->` à la fin."),
            "Utilise `<!-- neuron: ok | résumé -->` à la fin."
        );
        assert_eq!(strip_marker("Format : `<!-- neuron: ok | résumé -->`"), "Format : `<!-- neuron: ok | résumé -->`");
    }
}
