//! Project context injected into new chats: `.neuron/context.md` + a light git snapshot + recently
//! modified files. Built once when a chat is created and frozen with it.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::AppResult;

/// Location of the editable context file, relative to the project root.
pub const CONTEXT_REL: &str = ".neuron/context.md";

const MAX_CONTEXT_CHARS: usize = 20_000;
const RECENT_FILES: usize = 12;
const RECENT_WINDOW: Duration = Duration::from_secs(7 * 24 * 3600);
const MAX_WALK_ENTRIES: usize = 20_000;
const GIT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ContextSourceKind {
    File,
    Git,
    Recent,
    Memory,
}

/// One ingredient of the injected context (for the UI indicator).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ContextSource {
    pub kind: ContextSourceKind,
    pub label: String,
    pub detail: Option<String>,
}

/// Assembled context: what the agent receives, and where it came from.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ContextBundle {
    pub markdown: String,
    pub sources: Vec<ContextSource>,
}

#[derive(Debug, Clone, Default, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GitSnapshot {
    pub branch: Option<String>,
    /// `git status --porcelain` lines (max 30).
    pub changed: Vec<String>,
    /// `git log --oneline -5`.
    pub recent_commits: Vec<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RecentFile {
    pub path: String,
    /// Unix ms.
    #[ts(type = "number")]
    pub modified_at: i64,
}

pub fn context_path(root: &Path) -> PathBuf {
    root.join(CONTEXT_REL)
}

pub fn template(project_name: &str) -> String {
    crate::tr!(
        "# Contexte du projet {project_name}\n\n\
         > Ce fichier est injecté automatiquement au début de chaque nouveau chat de ce projet dans Neuron.\n\
         > Décris ici ce que tout agent doit savoir avant de travailler.\n\n\
         ## Objectif\n\n\
         ## Architecture\n\n\
         ## Conventions & règles\n\n\
         ## Commandes utiles\n",
        "# Project context: {project_name}\n\n\
         > This file is injected automatically at the start of every new chat of this project in Neuron.\n\
         > Describe here what any agent must know before working.\n\n\
         ## Goal\n\n\
         ## Architecture\n\n\
         ## Conventions & rules\n\n\
         ## Useful commands\n"
    )
}

/// Never create `.neuron/` in a folder that doesn't exist.
fn require_dir(root: &Path) -> AppResult<()> {
    if root.is_dir() {
        return Ok(());
    }
    let dir = root.display();
    let message = crate::tr!(
        "dossier du projet introuvable : {dir} (déplacé ou supprimé ?)",
        "project folder not found: {dir} (moved or deleted?)"
    );
    Err(crate::error::AppError::NotFound(message))
}

fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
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

/// Ensures `.neuron` (if present) is a real directory inside `root`, not a symlink/junction escaping it.
fn ensure_safe_neuron_dir(root: &Path) -> AppResult<PathBuf> {
    let dir = root.join(".neuron");
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) || !meta.file_type().is_dir() {
                return Err(crate::error::AppError::Invalid(crate::tr!(
                    "le dossier .neuron est un lien symbolique ou invalide",
                    ".neuron is a symlink or not a real directory"
                )));
            }
            Ok(dir)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(dir),
        Err(err) => Err(err.into()),
    }
}

/// Create `.neuron/context.md` with a template when it doesn't exist. Returns (path, created).
pub fn ensure_context_file(root: &Path, project_name: &str) -> AppResult<(PathBuf, bool)> {
    require_dir(root)?;
    let dir = ensure_safe_neuron_dir(root)?;
    let path = dir.join("context.md");
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if !is_symlink_or_reparse(&meta) && meta.file_type().is_file() => return Ok((path, false)),
        Ok(_) => {
            return Err(crate::error::AppError::Invalid(crate::tr!(
                "le fichier .neuron/context.md est un lien symbolique ou invalide",
                ".neuron/context.md is a symlink or not a regular file"
            )));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    std::fs::create_dir_all(&dir)?;
    let tmp_name = format!("context.{}.{}.tmp", std::process::id(), uuid::Uuid::new_v4().simple());
    let tmp = dir.join(&tmp_name);
    std::fs::write(&tmp, template(project_name))?;
    if let Err(err) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok((path, true))
}

pub fn read_context(root: &Path) -> AppResult<Option<String>> {
    use std::io::Read;
    let dir = ensure_safe_neuron_dir(root)?;
    let path = dir.join("context.md");
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if is_symlink_or_reparse(&meta) || !meta.file_type().is_file() {
        return Err(crate::error::AppError::Invalid(crate::tr!(
            "le fichier .neuron/context.md est un lien symbolique ou invalide",
            ".neuron/context.md is a symlink or not a regular file"
        )));
    }
    let file = std::fs::File::open(&path)?;
    let mut buf = Vec::new();
    file.take((MAX_CONTEXT_BYTES + 1) as u64).read_to_end(&mut buf)?;
    let truncated = buf.len() > MAX_CONTEXT_BYTES;
    if truncated {
        buf.truncate(MAX_CONTEXT_BYTES);
    }
    let s = if truncated {
        // Walk back off any split multi-byte UTF-8 sequence before converting.
        while !buf.is_empty() && std::str::from_utf8(&buf).is_err() && buf.len() > MAX_CONTEXT_BYTES - 4 {
            buf.pop();
        }
        String::from_utf8(buf)
    } else {
        String::from_utf8(buf)
    }
    .map_err(|_| {
        crate::error::AppError::Invalid(crate::tr!(
            "le fichier .neuron/context.md n'est pas en UTF-8 valide",
            ".neuron/context.md is not valid UTF-8"
        ))
    })?;
    Ok(Some(s))
}

/// Largest `.neuron/context.md` accepted by `write_context` (100 KiB, matches MCP limit).
pub const MAX_CONTEXT_BYTES: usize = 100 * 1024;

pub fn write_context(root: &Path, content: &str) -> AppResult<()> {
    if content.len() > MAX_CONTEXT_BYTES {
        return Err(crate::error::AppError::Invalid(crate::tr!(
            "contexte trop volumineux (max {} Ko)",
            "context too large (max {} KiB)",
            MAX_CONTEXT_BYTES / 1024
        )));
    }
    require_dir(root)?;
    let dir = ensure_safe_neuron_dir(root)?;
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("context.md");
    // Atomic temp+rename so crashes or concurrent UI/MCP edits never leave a truncated `.neuron/context.md`.
    let tmp_name = format!("context.{}.{}.tmp", std::process::id(), uuid::Uuid::new_v4().simple());
    let tmp = dir.join(&tmp_name);
    std::fs::write(&tmp, content)?;
    if let Err(err) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

/// Run `git args…` in `root` (no console window), draining stdout concurrently so large output never deadlocks
/// the OS pipe buffer.
fn git(root: &Path, args: &[&str]) -> Option<String> {
    use std::io::Read;
    let hooks_null = if cfg!(windows) { "core.hooksPath=NUL" } else { "core.hooksPath=/dev/null" };
    let mut cmd = std::process::Command::new("git");
    cmd.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        hooks_null,
        "-c",
        "diff.external=",
        "-c",
        "core.pager=cat",
        "-c",
        "safe.bareRepository=explicit",
    ])
    .env("GIT_CONFIG_NOSYSTEM", "1")
    .args(args)
    .current_dir(root)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        // Cap read to 512 KiB so a huge repo status never blows RAM while still draining the pipe.
        let _ = (&mut stdout).take(512 * 1024).read_to_end(&mut buf);
        // Drain any remaining bytes so the child cannot block on write before exiting.
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
        String::from_utf8(buf).ok()
    });
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => {
                let _ = reader.join();
                return None;
            }
            Ok(None) if started.elapsed() > GIT_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(_) => {
                let _ = child.kill();
                let _ = reader.join();
                return None;
            }
        }
    }
    reader.join().ok().flatten()
}

pub fn git_snapshot(root: &Path) -> Option<GitSnapshot> {
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"])?.trim().to_string();
    let changed = git(root, &["status", "--porcelain"])
        .map(|s| s.lines().take(30).map(|l| l.trim_end().to_string()).collect())
        .unwrap_or_default();
    let recent_commits =
        git(root, &["log", "--oneline", "-5"]).map(|s| s.lines().map(str::to_string).collect()).unwrap_or_default();
    Some(GitSnapshot { branch: (!branch.is_empty()).then_some(branch), changed, recent_commits })
}

/// Files modified in the last 7 days (respects .gitignore; skips `.neuron/`), newest first.
pub fn recent_files(root: &Path) -> Vec<RecentFile> {
    let now = SystemTime::now();
    let mut files: Vec<(SystemTime, String)> = Vec::new();
    let walker = ignore::WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .git_global(false)
        .max_depth(Some(8))
        .filter_entry(|e| e.file_name() != ".neuron" && e.file_name() != ".git")
        .build();
    for entry in walker.flatten().take(MAX_WALK_ENTRIES) {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Some(modified) = entry.metadata().ok().and_then(|m| m.modified().ok()) else { continue };
        if now.duration_since(modified).is_ok_and(|age| age > RECENT_WINDOW) {
            continue;
        }
        let rel = entry.path().strip_prefix(root).unwrap_or(entry.path()).to_string_lossy().replace('\\', "/");
        files.push((modified, rel));
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files
        .into_iter()
        .take(RECENT_FILES)
        .map(|(t, path)| RecentFile {
            path,
            modified_at: t
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
                .unwrap_or(0),
        })
        .collect()
}

fn ago(ms: i64, now_ms: i64) -> String {
    let mins = (now_ms - ms).max(0) / 60_000;
    match mins {
        0 => crate::tr!("à l'instant", "just now"),
        1..=59 => crate::tr!("il y a {mins} min", "{mins} min ago"),
        60..=1439 => {
            let h = mins / 60;
            crate::tr!("il y a {h} h", "{h} h ago")
        }
        _ => {
            let d = mins / 1440;
            crate::tr!("il y a {d} j", "{d} d ago")
        }
    }
}

/// Assemble the context injected into a new chat of the project at `root`, returning the intermediate git and
/// recent-file snapshots so callers like `project_overview` don't run them twice.
pub fn build_with_parts(
    root: &Path,
    project_name: &str,
    now_ms: i64,
    opts: &crate::app_settings::ContextSettings,
) -> AppResult<(ContextBundle, Option<GitSnapshot>, Vec<RecentFile>)> {
    let dir = root.display();
    let mut md = crate::tr!(
        "# Contexte Neuron — projet « {project_name} »\n\
         Dossier du projet : {dir}\n\
         (Contexte fourni automatiquement par Neuron au démarrage de ce chat.)\n",
        "# Neuron context — project “{project_name}”\n\
         Project folder: {dir}\n\
         (Context given automatically by Neuron when this chat started.)\n"
    );
    let mut sources = Vec::new();

    if let Some(content) = read_context(root)?.filter(|c| !c.trim().is_empty()) {
        let mut text: String = content.chars().take(MAX_CONTEXT_CHARS).collect();
        if content.chars().count() > MAX_CONTEXT_CHARS {
            text.push_str(&crate::tr!("\n\n[… tronqué]", "\n\n[… truncated]"));
        }
        md.push_str(&crate::tr!(
            "\n## Contexte du projet (.neuron/context.md)\n\n",
            "\n## Project context (.neuron/context.md)\n\n"
        ));
        md.push_str(text.trim());
        md.push('\n');
        sources.push(ContextSource {
            kind: ContextSourceKind::File,
            label: CONTEXT_REL.into(),
            detail: Some(crate::tr!("{} lignes", "{} lines", content.lines().count())),
        });
    }

    let git = if opts.git_snapshot { git_snapshot(root) } else { None };
    if let Some(ref snapshot) = git {
        md.push_str("\n## Git\n\n");
        if let Some(branch) = &snapshot.branch {
            md.push_str(&crate::tr!("Branche courante : `{branch}`\n", "Current branch: `{branch}`\n"));
        }
        if snapshot.changed.is_empty() {
            md.push_str(&crate::tr!("Arbre de travail propre.\n", "Clean working tree.\n"));
        } else {
            md.push_str(&crate::tr!("Modifications non commitées :\n", "Uncommitted changes:\n"));
            for line in &snapshot.changed {
                md.push_str(&format!("- `{line}`\n"));
            }
        }
        if !snapshot.recent_commits.is_empty() {
            md.push_str(&crate::tr!("Derniers commits :\n", "Latest commits:\n"));
            for line in &snapshot.recent_commits {
                md.push_str(&format!("- {line}\n"));
            }
        }
        sources.push(ContextSource {
            kind: ContextSourceKind::Git,
            label: snapshot.branch.clone().map_or_else(|| "Git".into(), |b| crate::tr!("branche {b}", "branch {b}")),
            detail: Some(crate::tr!("{} fichier(s) modifié(s)", "{} changed file(s)", snapshot.changed.len())),
        });
    }

    let recent = if opts.recent_files { recent_files(root) } else { Vec::new() };
    if !recent.is_empty() {
        md.push_str(&crate::tr!("\n## Fichiers modifiés récemment\n\n", "\n## Recently changed files\n\n"));
        for f in &recent {
            md.push_str(&format!("- `{}` ({})\n", f.path, ago(f.modified_at, now_ms)));
        }
        sources.push(ContextSource {
            kind: ContextSourceKind::Recent,
            label: crate::tr!("Fichiers récents", "Recent files"),
            detail: Some(crate::tr!("{} fichier(s)", "{} file(s)", recent.len())),
        });
    }

    Ok((ContextBundle { markdown: md, sources }, git, recent))
}

/// Build the project context bundle (without returning the intermediate git/recent snapshots).
pub fn build(
    root: &Path,
    project_name: &str,
    now_ms: i64,
    opts: &crate::app_settings::ContextSettings,
) -> AppResult<ContextBundle> {
    build_with_parts(root, project_name, now_ms, opts).map(|(bundle, _, _)| bundle)
}

/// Add the global memory to a (possibly absent) project bundle. Chats outside a project get a bundle
/// with only the memory; None when there is nothing to inject.
pub fn with_memory(bundle: Option<ContextBundle>, memory: Option<(String, ContextSource)>) -> Option<ContextBundle> {
    match (bundle, memory) {
        (bundle, None) => bundle,
        (Some(mut b), Some((md, source))) => {
            b.markdown.push_str(&md);
            b.sources.push(source);
            Some(b)
        }
        (None, Some((md, source))) => Some(ContextBundle {
            markdown: crate::tr!(
                "# Contexte Neuron\n(Contexte fourni automatiquement par Neuron au démarrage de ce chat.)\n{md}",
                "# Neuron context\n(Context given automatically by Neuron when this chat started.)\n{md}"
            ),
            sources: vec![source],
        }),
    }
}

/// What every agent is told about Neuron: where it runs, the global memory it can read and edit, and the
/// project context file it can maintain. Given at each session start (not frozen with the chat).
/// Appended to later messages of agents without a system prompt (they saw the intro only once).
/// The status words `ok|partiel|échec` are the protocol read by `agents/summary.rs`: same in both languages.
pub fn summary_reminder() -> &'static str {
    crate::i18n::pick(
        "(Neuron : termine ta réponse par la ligne `<!-- neuron: ok|partiel|échec | résumé en une phrase -->`.)",
        "(Neuron: end your answer with the line `<!-- neuron: ok|partiel|échec | one-sentence summary -->`.)",
    )
}

pub fn neuron_intro(
    memory_file: Option<&Path>,
    project: Option<&Path>,
    remote_workspace: Option<&crate::db::threads::WorkspaceTarget>,
    inter_chat: crate::app_settings::InterChatMode,
    allows_chats_send: bool,
) -> String {
    let mut md = crate::tr!(
        "# Neuron\n\
         Tu es lancé par **Neuron**, l'application de bureau de l'utilisateur qui pilote ses agents IA (Claude Code, \
         Codex, Antigravity…) dans une interface graphique. Il lit tes réponses dans le chat de Neuron : Markdown \
         rendu, et les fichiers que tu modifies y apparaissent automatiquement sous forme de diff. Pour montrer \
         une image (png, jpg, webp, gif, svg…) que tu as créée ou trouvée, cite son chemin dans ta réponse \
         (absolu, ou relatif au dossier du chat) : Neuron l'affiche sous ton message.\n\n\
         ## Résumé de fin de réponse\n\
         Termine **chaque** réponse par une dernière ligne seule, invisible dans le chat : \
         `<!-- neuron: ok | résumé -->`. Statut : `ok` (demande accomplie), `partiel` (en partie) ou `échec` \
         (pas faite, bloquée, erreur) ; résumé : une phrase de moins de 120 caractères, en français, qui dit ce \
         que tu as fait ou pourquoi ça a échoué. Neuron s'en sert pour la notification envoyée à l'utilisateur. \
         À ta **première** réponse dans un chat seulement, ajoute un titre court au chat : \
         `<!-- neuron: ok | résumé | titre: 3 à 6 mots -->` (Neuron renomme le chat avec).\n\n\
         ## Mémoire globale\n\
         Neuron tient une mémoire partagée par tous les agents de l'utilisateur — profil, préférences techniques, \
         style de code, règles strictes —, comme la mémoire d'un assistant web. Elle t'est donnée au démarrage du \
         chat quand elle n'est pas vide, et tu y accèdes avec l'outil MCP `neuron_memory` (actions read, search, \
         save, update, delete).\n\
         Quand l'utilisateur te demande de retenir, corriger ou oublier quelque chose, fais-le avec cet outil et \
         dis-le-lui en une phrase. Enregistre aussi de toi-même une préférence ou une règle permanente qu'il exprime \
         clairement ; jamais d'information passagère ni de secret.\n",
        "# Neuron\n\
         You are run by **Neuron**, the user's desktop app that drives their AI agents (Claude Code, Codex, \
         Antigravity…) in a graphical interface. They read your answers in Neuron's chat: Markdown is rendered, \
         and the files you change show up there automatically as diffs. To show an image (png, jpg, webp, gif, \
         svg…) you created or found, mention its path in your answer (absolute, or relative to the chat's folder): \
         Neuron displays it under your message.\n\n\
         ## End-of-answer summary\n\
         End **every** answer with one last line on its own, invisible in the chat: \
         `<!-- neuron: ok | summary -->`. Status (keep these exact words): `ok` (request done), `partiel` \
         (partly done) or `échec` (not done, blocked, error); summary: one sentence under 120 characters, in \
         English, saying what you did or why it failed. Neuron uses it for the notification sent to the user. \
         In your **first** answer in a chat only, also give the chat a short title: \
         `<!-- neuron: ok | summary | title: 3 to 6 words -->` (Neuron renames the chat with it).\n\n\
         ## Global memory\n\
         Neuron keeps a memory shared by all the user's agents — profile, tech preferences, code style, strict \
         rules —, like a web assistant's memory. It is given to you when the chat starts if it isn't empty, and \
         you reach it with the MCP tool `neuron_memory` (actions read, search, save, update, delete).\n\
         When the user asks you to remember, correct or forget something, do it with this tool and tell them in \
         one sentence. Also save on your own a lasting preference or rule they state clearly; never passing \
         information nor secrets.\n"
    );
    if let Some(file) = memory_file {
        let file = file.display();
        md.push_str(&crate::tr!(
            "Si ces outils ne sont pas disponibles, modifie directement le fichier `{file}` (une puce par souvenir sous \
             la bonne section) : Neuron reprend ses modifications.\n",
            "If these tools are not available, edit the file `{file}` directly (one bullet per memory under the \
             right section): Neuron picks up the changes.\n"
        ));
    }
    if inter_chat != crate::app_settings::InterChatMode::Off {
        md.push_str(&crate::tr!(
            "\n## Autres chats\n\
             Tu peux consulter les autres chats de l'utilisateur (tous agents, tous projets) avec l'outil MCP \
             `neuron_chats` (actions list, read, search) : utile pour reprendre un travail fait ailleurs. Avec \
             `device` (action devices pour la liste), il agit sur les chats d'un appareil appairé (autre PC, serveur).",
            "\n## Other chats\n\
             You can look up the user's other chats (all agents, all projects) with the MCP tool `neuron_chats` \
             (actions list, read, search): useful to pick up work done elsewhere. With `device` (action devices \
             for the list), it acts on the chats of a paired device (another PC, a server)."
        ));
        if allows_chats_send {
            md.push_str(&crate::tr!(
                " Avec `neuron_chats_send` (actions send, start, wait, stop), tu peux envoyer un message à un autre chat, \
                 en démarrer un, attendre sa réponse ou l'arrêter ; ne l'utilise que quand l'utilisateur demande de \
                 déléguer ou que cela aide clairement.\n",
                " With `neuron_chats_send` (actions send, start, wait, stop), you can message another chat, start one, \
                 wait for its answer or stop it; use it only when the user asks for delegation or it clearly helps.\n"
            ));
        } else {
            md.push_str(&crate::tr!(" Lecture seule.\n", " Read only.\n"));
        }
    }
    if let Some(root) = project {
        let root = root.display();
        md.push_str(&crate::tr!(
            "\n## Contexte du projet\n\
             Ce chat appartient à un projet Neuron. Son fichier de contexte `{CONTEXT_REL}` (dans `{root}`) est injecté \
             dans chaque nouveau chat du projet. Tiens-le à jour quand tu apprends ou décides quelque chose de durable : \
             objectif, architecture, décisions, conventions, commandes utiles. Utilise \
             l'outil `neuron_project_context` (ou tes outils de fichiers). Lis-le \
             avant de le modifier, garde ce qui reste vrai et reste concis.\n",
            "\n## Project context\n\
             This chat belongs to a Neuron project. Its context file `{CONTEXT_REL}` (in `{root}`) is injected into \
             every new chat of the project. Keep it up to date when you learn or decide something lasting: goal, \
             architecture, decisions, conventions, useful commands. Use the \
             `neuron_project_context` tool (or your file tools). Read it before changing it, keep what is still \
             true and stay concise.\n"
        ));
    }
    if let Some(ws) = remote_workspace {
        let device = if ws.device_name.is_empty() { ws.device_id.as_str() } else { ws.device_name.as_str() };
        let os_note = match ws.os.as_deref() {
            Some("windows") => crate::tr!("Windows (PowerShell)", "Windows (PowerShell)"),
            Some("macos") => crate::tr!("macOS (sh)", "macOS (sh)"),
            Some("linux") => crate::tr!("Linux (sh)", "Linux (sh)"),
            _ => crate::tr!("système distant", "remote OS"),
        };
        let cwd = &ws.cwd;
        md.push_str(&crate::tr!(
            "\n## Espace de travail distant (appareil cible : {device})\n\
             Ce chat utilise l'IA sur cet appareil pour travailler sur **un autre appareil** : **{device}** \
             ({os_note}), dans le dossier `{cwd}`.\n\
             Utilise **exclusivement** les outils MCP `remote_read`, `remote_write`, `remote_edit`, `remote_search`, \
             `remote_git` et `remote_run` pour lire/modifier des fichiers, consulter git et lancer des commandes sur \
             **{device}**. N'utilise **jamais** d'outils locaux de fichiers ou de terminal : le dossier local de ce \
             processus est vide.\n\
             Les chemins relatifs sont résolus depuis `{cwd}` sur **{device}**. Pour mettre à jour `{CONTEXT_REL}` \
             sur le projet distant, utilise `remote_read` / `remote_edit` / `remote_write`.\n",
            "\n## Remote workspace (target device: {device})\n\
             This chat uses the AI on this device to work on **another device**: **{device}** \
             ({os_note}), in folder `{cwd}`.\n\
             Use **exclusively** the MCP tools `remote_read`, `remote_write`, `remote_edit`, `remote_search`, \
             `remote_git` and `remote_run` to read/edit files, inspect git and run commands on **{device}**. \
             **Never** use local file or shell tools: this process's local directory is an empty scratch folder.\n\
             Relative paths resolve from `{cwd}` on **{device}**. To update `{CONTEXT_REL}` on the remote project, \
             use `remote_read` / `remote_edit` / `remote_write`.\n"
        ));
    }
    md
}

/// System prompt / preamble of a session: Neuron intro + the context frozen with the chat.
pub fn session_instructions(intro: &str, frozen: Option<&str>) -> String {
    match frozen.filter(|c| !c.trim().is_empty()) {
        Some(ctx) => format!("{intro}\n{ctx}"),
        None => intro.to_string(),
    }
}

/// Preamble for agents without a system-prompt option (Codex, Antigravity): sent before the first message.
pub fn as_preamble(context: &str, prompt: &str) -> String {
    crate::tr!(
        "<contexte_neuron>\n{context}\n</contexte_neuron>\n\n{prompt}",
        "<neuron_context>\n{context}\n</neuron_context>\n\n{prompt}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("neuron-ctx-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn creates_template_once_and_builds_bundle() {
        let root = tmp();
        let (path, created) = ensure_context_file(&root, "demo").unwrap();
        assert!(created && path.ends_with("context.md"));
        assert!(!ensure_context_file(&root, "demo").unwrap().1, "never overwritten");

        write_context(&root, "# Règles\nToujours écrire des tests.").unwrap();
        std::fs::write(root.join("main.rs"), "fn main() {}").unwrap();

        let bundle = build(&root, "demo", crate::util::now_ms(), &Default::default()).unwrap();
        assert!(bundle.markdown.contains("Toujours écrire des tests."));
        assert!(bundle.markdown.contains("`main.rs`"), "recent files listed");
        assert!(!bundle.markdown.contains("context.md` ("), ".neuron/ is not listed as a recent file");
        assert!(bundle.sources.iter().any(|s| s.kind == ContextSourceKind::File));
        assert!(bundle.sources.iter().any(|s| s.kind == ContextSourceKind::Recent));

        assert!(as_preamble("CTX", "salut").ends_with("salut"));
        assert!(ensure_context_file(&root.join("absent"), "x").is_err(), "no .neuron in a missing folder");
        assert!(!root.join("absent").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn git_snapshot_on_this_repo() {
        // The test runs inside the Neuron repo (src-tauri): a branch must be found.
        let snapshot = git_snapshot(Path::new(env!("CARGO_MANIFEST_DIR"))).expect("git available");
        assert!(snapshot.branch.is_some());
    }

    #[test]
    fn neuron_intro_mentions_chats_per_mode() {
        use crate::app_settings::InterChatMode;
        let read = neuron_intro(None, None, None, InterChatMode::Read, false);
        assert!(read.contains("neuron_chats"));
        assert!(read.contains("Lecture seule"));
        assert!(!read.contains("neuron_chats_send"));

        // Send mode without agent permission (e.g. Codex/Antigravity when auto_send_cli is false).
        let send_gated = neuron_intro(None, None, None, InterChatMode::Send, false);
        assert!(send_gated.contains("neuron_chats"));
        assert!(send_gated.contains("Lecture seule"));
        assert!(!send_gated.contains("neuron_chats_send"));

        let send = neuron_intro(None, None, None, InterChatMode::Send, true);
        assert!(send.contains("neuron_chats"));
        assert!(send.contains("neuron_chats_send"));
        assert!(!send.contains("Lecture seule"));

        let off = neuron_intro(None, None, None, InterChatMode::Off, false);
        assert!(!off.contains("neuron_chats"));
    }

    #[test]
    fn write_context_rejects_oversized_payload() {
        let root = std::env::temp_dir().join(format!("neuron-ctx-cap-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let big = "a".repeat(MAX_CONTEXT_BYTES + 1);
        assert!(write_context(&root, &big).is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}
