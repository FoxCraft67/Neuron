//! Remote workspace operations executed on the target device (read, write, edit, search, run, context).
//!
//! Security model (defense in depth):
//! - Host mode (paired client → this device): requires `AccessLevel::Full`, explicit opt-in
//!   `RemoteSettings::allow_remote_tools`, and when `remote_tools_scope == ProjectOnly`, `root_cwd` must be inside a
//!   registered Neuron project.
//! - Grant mode (AI host → this device, over reverse bi-stream or mutual pairing): requires an active, non-revoked
//!   `workspace_grants` row issued by this device for that exact `peer_node_id`, bound to `grant.root_cwd`.
//! - Every path is canonicalized and confined to `root_cwd` unless `scope == Full`.
//! - `read_only` (chat in `plan` mode) blocks `Write`, `Edit` and `Run` on the target device itself.
//! - `Run` attaches a drop guard that kills the full process tree on timeout or iroh stream cancellation.

use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use ts_rs::TS;

use crate::agents::file_changes::{FileChange, compute as compute_diff};
use crate::agents::kill_process_tree;
use crate::context::ContextBundle;
use crate::db::projects;
use crate::db::remote::{self as store, WorkspaceScope};
use crate::error::{AppError, AppResult};
use crate::remote::{RemoteSettings, load_settings};
use crate::state::Shared;
use crate::util::now_ms;

/// Max file size accepted by `Write` (1 MiB) and `Read` without slicing.
const MAX_WRITE_BYTES: usize = 1024 * 1024;
const MAX_READ_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_STREAM_COUNT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_READ_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_BATCH_READ_FILES: usize = 20;
const MAX_DIR_ENTRIES: usize = 500;
const MAX_SEARCH_WALK: usize = 25_000;
const MAX_SEARCH_RESULTS: usize = 200;
const MAX_SEARCH_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_CMD_STREAM_BYTES: usize = 128 * 1024;
const MAX_CMD_OUTPUT_BYTES: usize = 64 * 1024;
const DEFAULT_RUN_TIMEOUT_SECS: u64 = 60;
const MAX_RUN_TIMEOUT_SECS: u64 = 300;
const GIT_OP_TIMEOUT_SECS: u64 = 15;
const MAX_MARKDOWN_CONTENT_BYTES: usize = 200 * 1024;

/// Capabilities advertised by a Neuron device over `remote_capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteCapabilities {
    /// Whether paired `Full` clients may execute workspace tools on this device.
    pub workspace_tools: bool,
    pub workspace_scope: WorkspaceScope,
    /// Whether remote shell execution (`WorkspaceOp::Run`) is explicitly opted in on this device.
    #[serde(default)]
    pub workspace_shell: bool,
    /// Target OS: `"windows"`, `"linux"`, `"macos"`.
    pub os: String,
    pub version: String,
    /// Whether this host supports the `subscribe_events` per-connection event filter RPC.
    #[serde(default)]
    pub event_filter: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    Glob,
    Grep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitOp {
    Status,
    Diff,
    Log,
    Branch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkspaceOp {
    Read {
        #[serde(default)]
        path: String,
        #[serde(default)]
        paths: Option<Vec<String>>,
        offset: Option<usize>,
        limit: Option<usize>,
    },
    Write {
        path: String,
        content: String,
    },
    Edit {
        path: String,
        old_text: String,
        new_text: String,
        replace_all: Option<bool>,
    },
    Search {
        mode: SearchMode,
        pattern: String,
        path: Option<String>,
        case_insensitive: Option<bool>,
        max_results: Option<usize>,
        #[serde(default)]
        regex: Option<bool>,
        #[serde(default)]
        include_hidden: Option<bool>,
        #[serde(default)]
        file_glob: Option<String>,
    },
    Git {
        git_op: GitOp,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        staged: Option<bool>,
        #[serde(default)]
        limit: Option<usize>,
    },
    Run {
        command: String,
        cwd: Option<String>,
        timeout_secs: Option<u64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceOpResult {
    pub text: String,
    pub is_error: bool,
    /// Unified diff computed on the target device for `Write` / `Edit`.
    pub change: Option<FileChange>,
}

pub fn current_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

pub fn capabilities(settings: &RemoteSettings) -> RemoteCapabilities {
    RemoteCapabilities {
        workspace_tools: settings.allow_remote_tools,
        workspace_scope: settings.remote_tools_scope,
        workspace_shell: settings.allow_remote_shell,
        os: current_os().into(),
        version: env!("CARGO_PKG_VERSION").into(),
        event_filter: true,
    }
}

/// Resolves `raw` relative to `root` and enforces `ProjectOnly` confinement (blocks `..` and escaping symlinks).
pub fn resolve_confined(root: &Path, raw: &str, scope: WorkspaceScope, allow_missing_leaf: bool) -> AppResult<PathBuf> {
    let root_canon = std::fs::canonicalize(root).map_err(|_| {
        AppError::NotFound(crate::tr!(
            "dossier de travail introuvable : {}",
            "working folder not found: {}",
            root.display()
        ))
    })?;
    if !root_canon.is_dir() {
        return Err(AppError::Invalid(crate::tr!(
            "le dossier de travail n'est pas un répertoire",
            "working folder is not a directory"
        )));
    }
    let trimmed = raw.trim();
    let candidate = if trimmed.is_empty() || trimmed == "." {
        root_canon.clone()
    } else {
        let p = Path::new(trimmed);
        #[cfg(windows)]
        if p.components().any(|c| matches!(c, Component::Normal(s) if s.to_string_lossy().contains(':'))) {
            return Err(AppError::Invalid(crate::tr!(
                "chemin invalide (flux NTFS refusé) : {trimmed}",
                "invalid path (NTFS stream refused): {trimmed}"
            )));
        }
        if p.is_absolute() { p.to_path_buf() } else { root_canon.join(p) }
    };

    let resolved = if candidate.exists() {
        std::fs::canonicalize(&candidate)?
    } else if allow_missing_leaf {
        // Canonicalize the deepest existing ancestor, rejecting any dangling symlink along the missing tail
        // (a broken symlink inside `root` pointing outside would otherwise pass `starts_with(&root_canon)`).
        let mut ancestor = candidate.as_path();
        let mut tail = Vec::new();
        while !ancestor.exists() {
            if let Ok(meta) = std::fs::symlink_metadata(ancestor) {
                #[cfg(windows)]
                let is_reparse = {
                    use std::os::windows::fs::MetadataExt;
                    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
                    (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                };
                #[cfg(not(windows))]
                let is_reparse = false;
                if meta.file_type().is_symlink() || is_reparse {
                    return Err(AppError::Invalid(crate::tr!(
                        "lien symbolique cassé refusé : {trimmed}",
                        "dangling symlink refused: {trimmed}"
                    )));
                }
            }
            let Some(name) = ancestor.file_name() else {
                return Err(AppError::Invalid(crate::tr!("chemin invalide : {trimmed}", "invalid path: {trimmed}")));
            };
            tail.push(name.to_os_string());
            ancestor = ancestor.parent().ok_or_else(|| {
                AppError::Invalid(crate::tr!("chemin invalide : {trimmed}", "invalid path: {trimmed}"))
            })?;
        }
        let mut base = std::fs::canonicalize(ancestor)?;
        for part in tail.into_iter().rev() {
            let p = Path::new(&part);
            if p.components().any(|c| !matches!(c, Component::Normal(_))) {
                return Err(AppError::Invalid(crate::tr!("chemin invalide : {trimmed}", "invalid path: {trimmed}")));
            }
            base.push(part);
        }
        base
    } else {
        return Err(AppError::NotFound(crate::tr!("introuvable : {trimmed}", "not found: {trimmed}")));
    };

    if scope == WorkspaceScope::ProjectOnly && !resolved.starts_with(&root_canon) {
        return Err(AppError::Invalid(crate::tr!(
            "accès refusé hors du dossier autorisé : {trimmed}",
            "access denied outside the allowed folder: {trimmed}"
        )));
    }
    Ok(resolved)
}

fn display_rel(path: &Path, root_canon: &Path) -> String {
    let shown = path.strip_prefix(root_canon).unwrap_or(path);
    shown.to_string_lossy().replace('\\', "/")
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdx"))
}

const MAX_GLOB_PATTERN_CHARS: usize = 512;

#[derive(Debug, Clone, Copy)]
enum GlobTok {
    /// `**/` — zero or more directory segments (so `src/**/*.rs` also matches `src/main.rs`).
    DoubleStarSlash,
    /// `**` — any sequence of characters including `/`.
    DoubleStar,
    /// `*` — any sequence of characters except `/`.
    Star,
    /// `?` — any single character except `/`.
    AnyChar,
    Literal(char),
}

fn tokenize_glob(pattern: &str) -> Option<Vec<GlobTok>> {
    let chars: Vec<char> = pattern.replace('\\', "/").chars().collect();
    if chars.len() > MAX_GLOB_PATTERN_CHARS {
        return None;
    }
    let mut toks = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            while i < chars.len() && chars[i] == '*' {
                i += 1;
            }
            if i < chars.len() && chars[i] == '/' {
                i += 1;
                if !matches!(toks.last(), Some(GlobTok::DoubleStarSlash)) {
                    toks.push(GlobTok::DoubleStarSlash);
                }
            } else if !matches!(toks.last(), Some(GlobTok::DoubleStar)) {
                toks.push(GlobTok::DoubleStar);
            }
        } else {
            match chars[i] {
                '*' => {
                    if !matches!(toks.last(), Some(GlobTok::Star)) {
                        toks.push(GlobTok::Star);
                    }
                }
                '?' => toks.push(GlobTok::AnyChar),
                c => toks.push(GlobTok::Literal(c)),
            }
            i += 1;
        }
    }
    Some(toks)
}

/// Simple glob matcher supporting `*`, `?`, `**` and `**/` (including root-level `src/**/*.rs`), using two 1D DP rows.
fn glob_match(pattern: &str, text: &str, case_insensitive: bool) -> bool {
    let (p, t) = if case_insensitive {
        (pattern.to_ascii_lowercase(), text.to_ascii_lowercase())
    } else {
        (pattern.to_string(), text.to_string())
    };
    let Some(toks) = tokenize_glob(&p) else {
        return false;
    };
    let t: Vec<char> = t.replace('\\', "/").chars().collect();
    let n = t.len();
    let mut prev = vec![false; n + 1];
    let mut curr = vec![false; n + 1];
    prev[0] = true;
    for tok in toks {
        curr.fill(false);
        match tok {
            GlobTok::DoubleStarSlash => {
                curr[0] = prev[0];
                let mut seen_prev = prev[0];
                for j in 1..=n {
                    curr[j] = prev[j] || (t[j - 1] == '/' && seen_prev);
                    seen_prev |= prev[j];
                }
            }
            GlobTok::DoubleStar => {
                curr[0] = prev[0];
                for j in 1..=n {
                    curr[j] = prev[j] || curr[j - 1];
                }
            }
            GlobTok::Star => {
                curr[0] = prev[0];
                for j in 1..=n {
                    curr[j] = prev[j] || (t[j - 1] != '/' && curr[j - 1]);
                }
            }
            GlobTok::AnyChar => {
                for j in 1..=n {
                    curr[j] = t[j - 1] != '/' && prev[j - 1];
                }
            }
            GlobTok::Literal(c) => {
                for j in 1..=n {
                    curr[j] = c == t[j - 1] && prev[j - 1];
                }
            }
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

fn truncate_head_tail(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let head_budget = max_bytes / 3;
    let tail_budget = max_bytes.saturating_sub(head_budget + 96);
    let mut head_end = head_budget.min(text.len());
    while head_end > 0 && !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = text.len().saturating_sub(tail_budget);
    while tail_start < text.len() && !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    let omitted = tail_start.saturating_sub(head_end);
    format!(
        "{}\n\n{}\n\n{}",
        &text[..head_end],
        crate::tr!("[… {omitted} octets tronqués …]", "[… {omitted} bytes truncated …]"),
        &text[tail_start..]
    )
}

/// Kills the spawned shell process tree if the async task is dropped (timeout or cancellation).
struct KillOnDrop {
    pid: Option<u32>,
}

impl KillOnDrop {
    fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.take() {
            kill_process_tree(pid);
        }
    }
}

async fn read_capped_into<R: tokio::io::AsyncRead + Unpin>(mut reader: R, dest: Arc<Mutex<Vec<u8>>>, limit: usize) {
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let mut buf = dest.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if buf.len() < limit {
                    let take = n.min(limit - buf.len());
                    buf.extend_from_slice(&chunk[..take]);
                }
            }
        }
    }
}

fn read_single_target(
    root: &Path,
    scope: WorkspaceScope,
    path: &str,
    offset: Option<usize>,
    limit: Option<usize>,
    output_budget: usize,
) -> AppResult<String> {
    let target = resolve_confined(root, path, scope, false)?;
    if target.is_dir() {
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&target)?.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let meta = entry.metadata().ok();
            if meta.as_ref().is_some_and(|m| m.is_dir()) {
                dirs.push(format!("{name}/"));
            } else {
                let size = meta.map_or(0, |m| m.len());
                files.push(format!("{name} ({size} B)"));
            }
        }
        dirs.sort();
        files.sort();
        let total = dirs.len() + files.len();
        let mut lines: Vec<String> = dirs.into_iter().chain(files).take(MAX_DIR_ENTRIES).collect();
        if total > MAX_DIR_ENTRIES {
            lines.push(format!("[… {} more entries]", total - MAX_DIR_ENTRIES));
        }
        return Ok(if lines.is_empty() { "(empty directory)".into() } else { lines.join("\n") });
    }

    let meta = std::fs::metadata(&target)?;
    if !meta.file_type().is_file() {
        return Err(AppError::Invalid(crate::tr!(
            "ce chemin n'est pas un fichier standard",
            "path is not a regular file"
        )));
    }
    let sliced = offset.is_some() || limit.is_some();
    if !sliced && meta.len() > MAX_READ_FILE_BYTES {
        return Err(AppError::Invalid(crate::tr!(
            "fichier trop volumineux ({} octets, max {} Mo sans offset/limit — passe offset et limit pour lire par tranches)",
            "file too large ({} bytes, max {} MB without offset/limit — pass offset and limit to read slices)",
            meta.len(),
            MAX_READ_FILE_BYTES / (1024 * 1024)
        )));
    }

    let start_line = offset.unwrap_or(1).max(1);
    let max_lines = limit.unwrap_or(400).clamp(1, 2000);
    let file = std::fs::File::open(&target)?;
    let mut reader = BufReader::new(file);
    let mut raw_line = Vec::new();
    let mut out = String::new();
    let mut line_no = 0usize;
    let mut first_shown = 0usize;
    let mut last_shown = 0usize;
    let mut truncated_bytes = false;
    let mut more_lines = false;
    let count_total = meta.len() <= MAX_STREAM_COUNT_BYTES;

    const MAX_READ_LINE_BYTES: u64 = 512 * 1024;
    loop {
        raw_line.clear();
        let n = std::io::Read::take(&mut reader, MAX_READ_LINE_BYTES).read_until(b'\n', &mut raw_line)?;
        if n == 0 {
            break;
        }
        line_no += 1;
        if line_no < start_line {
            if line_no == 1 && raw_line.contains(&0) {
                return Err(AppError::Invalid(crate::tr!(
                    "fichier binaire non lisible en UTF-8",
                    "binary file (not UTF-8)"
                )));
            }
            continue;
        }
        if last_shown - first_shown.saturating_sub(1) >= max_lines && first_shown > 0 || truncated_bytes {
            more_lines = true;
            if !count_total {
                break;
            }
            continue;
        }
        if raw_line.contains(&0) {
            return Err(AppError::Invalid(crate::tr!(
                "fichier binaire non lisible en UTF-8",
                "binary file (not UTF-8)"
            )));
        }
        let line_str = std::str::from_utf8(&raw_line).map_err(|_| {
            AppError::Invalid(crate::tr!("fichier binaire non lisible en UTF-8", "binary file (not UTF-8)"))
        })?;
        let trimmed = line_str.trim_end_matches(['\r', '\n']);
        let formatted = format!("{line_no}: {trimmed}\n");
        if out.len() + formatted.len() > output_budget {
            truncated_bytes = true;
            more_lines = true;
            if !count_total {
                break;
            }
            continue;
        }
        if first_shown == 0 {
            first_shown = line_no;
        }
        last_shown = line_no;
        out.push_str(&formatted);
    }

    if truncated_bytes {
        out.push_str("[… output truncated]\n");
    }
    if more_lines && first_shown > 0 {
        if count_total {
            out.push_str(&format!("[showing lines {first_shown}-{last_shown} of {line_no}]"));
        } else {
            out.push_str(&format!("[showing lines {first_shown}-{last_shown}, more lines follow]"));
        }
    }
    Ok(out)
}

fn exec_read(
    root: &Path,
    scope: WorkspaceScope,
    path: &str,
    paths: Option<&[String]>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> AppResult<WorkspaceOpResult> {
    let Some(batch) = paths.filter(|list| !list.is_empty()) else {
        let text = read_single_target(root, scope, path, offset, limit, MAX_READ_OUTPUT_BYTES)?;
        return Ok(WorkspaceOpResult { text, is_error: false, change: None });
    };
    if batch.len() > MAX_BATCH_READ_FILES {
        return Err(AppError::Invalid(crate::tr!(
            "trop de fichiers demandés (max {MAX_BATCH_READ_FILES})",
            "too many files requested (max {MAX_BATCH_READ_FILES})"
        )));
    }
    let mut out = String::new();
    let mut remaining = MAX_READ_OUTPUT_BYTES;
    for (idx, p) in batch.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let header = format!("=== {p} ===\n");
        if remaining <= header.len() + 64 {
            out.push_str("[… batch output truncated]\n");
            break;
        }
        out.push_str(&header);
        remaining = remaining.saturating_sub(header.len());
        match read_single_target(root, scope, p, offset, limit, remaining) {
            Ok(body) => {
                remaining = remaining.saturating_sub(body.len());
                out.push_str(&body);
                if !body.ends_with('\n') {
                    out.push('\n');
                }
            }
            Err(err) => {
                let msg = format!("[error: {err}]\n");
                remaining = remaining.saturating_sub(msg.len());
                out.push_str(&msg);
            }
        }
    }
    Ok(WorkspaceOpResult { text: out, is_error: false, change: None })
}

/// Returns true when `path` targets or traverses a `.git` metadata directory (case-insensitive).
/// Prevents remote writes to `.git/config` or hooks from turning read-only `git` commands into RCE
/// when `allow_remote_shell` is disabled.
fn touches_git_dir(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::Normal(s) if s.to_str().is_some_and(|n| n.eq_ignore_ascii_case(".git"))))
}

fn reject_git_write(target: &Path, raw: &str) -> AppResult<()> {
    if touches_git_dir(target) {
        return Err(AppError::Invalid(crate::tr!(
            "modification interdite dans .git : {raw}",
            "writing inside .git is not allowed: {raw}"
        )));
    }
    Ok(())
}

fn exec_write(root: &Path, scope: WorkspaceScope, path: &str, content: &str) -> AppResult<WorkspaceOpResult> {
    if content.len() > MAX_WRITE_BYTES {
        return Err(AppError::Invalid(crate::tr!(
            "contenu trop volumineux (max {} Ko)",
            "content too large (max {} KB)",
            MAX_WRITE_BYTES / 1024
        )));
    }
    let root_canon = std::fs::canonicalize(root)?;
    let target = resolve_confined(root, path, scope, true)?;
    reject_git_write(&target, path)?;
    let before = if target.is_file() { std::fs::read_to_string(&target).ok() } else { None };
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&target, content)?;
    let rel = display_rel(&target, &root_canon);
    let mut change = compute_diff(&rel, before.as_deref(), Some(content));
    if let Some(ref mut c) = change {
        if is_markdown(&target) && content.len() <= MAX_MARKDOWN_CONTENT_BYTES {
            c.content = Some(content.to_string());
        }
    }
    let lines = content.lines().count();
    Ok(WorkspaceOpResult {
        text: format!("Wrote {rel} ({lines} lines, {} bytes)", content.len()),
        is_error: false,
        change,
    })
}

fn exec_edit(
    root: &Path,
    scope: WorkspaceScope,
    path: &str,
    old_text: &str,
    new_text: &str,
    replace_all: bool,
) -> AppResult<WorkspaceOpResult> {
    if old_text.is_empty() {
        return Err(AppError::Invalid(crate::tr!("old_text ne peut pas être vide", "old_text cannot be empty")));
    }
    let root_canon = std::fs::canonicalize(root)?;
    let target = resolve_confined(root, path, scope, false)?;
    reject_git_write(&target, path)?;
    let before = std::fs::read_to_string(&target).map_err(|_| {
        AppError::Invalid(crate::tr!("impossible de lire le fichier texte", "unable to read text file"))
    })?;
    let matches = before.matches(old_text).count();
    if matches == 0 {
        return Err(AppError::Invalid(crate::tr!(
            "bloc old_text introuvable dans le fichier",
            "old_text not found in file"
        )));
    }
    if matches > 1 && !replace_all {
        return Err(AppError::Invalid(crate::tr!(
            "{matches} occurrences trouvées : fournis plus de contexte ou passe replace_all: true",
            "{matches} matches found: provide more context or set replace_all: true"
        )));
    }
    let after = if replace_all { before.replace(old_text, new_text) } else { before.replacen(old_text, new_text, 1) };
    if after.len() > MAX_WRITE_BYTES {
        return Err(AppError::Invalid(crate::tr!("fichier résultant trop volumineux", "resulting file too large")));
    }
    std::fs::write(&target, &after)?;
    let rel = display_rel(&target, &root_canon);
    let mut change = compute_diff(&rel, Some(&before), Some(&after));
    if let Some(ref mut c) = change {
        if is_markdown(&target) && after.len() <= MAX_MARKDOWN_CONTENT_BYTES {
            c.content = Some(after.clone());
        }
    }
    Ok(WorkspaceOpResult {
        text: format!(
            "Edited {rel} ({} replacement{})",
            if replace_all { matches } else { 1 },
            if replace_all && matches > 1 { "s" } else { "" }
        ),
        is_error: false,
        change,
    })
}

struct SearchOptions<'a> {
    mode: SearchMode,
    pattern: &'a str,
    subpath: Option<&'a str>,
    case_insensitive: bool,
    max_results: Option<usize>,
    use_regex: bool,
    include_hidden: bool,
    file_glob: Option<&'a str>,
}

fn exec_search(root: &Path, scope: WorkspaceScope, opts: SearchOptions<'_>) -> AppResult<WorkspaceOpResult> {
    if opts.pattern.trim().is_empty() {
        return Err(AppError::Invalid(crate::tr!("motif de recherche vide", "empty search pattern")));
    }
    if opts.mode == SearchMode::Glob && opts.pattern.chars().count() > MAX_GLOB_PATTERN_CHARS {
        return Err(AppError::Invalid(crate::tr!(
            "motif glob trop long (max {MAX_GLOB_PATTERN_CHARS} caractères)",
            "glob pattern too long (max {MAX_GLOB_PATTERN_CHARS} chars)"
        )));
    }
    let compiled_re = if opts.mode == SearchMode::Grep && opts.use_regex {
        Some(
            regex::RegexBuilder::new(opts.pattern)
                .case_insensitive(opts.case_insensitive)
                .size_limit(256 * 1024)
                .build()
                .map_err(|e| {
                    AppError::Invalid(crate::tr!("expression régulière invalide : {e}", "invalid regex: {e}"))
                })?,
        )
    } else {
        None
    };
    let file_glob = opts.file_glob.map(str::trim).filter(|s| !s.is_empty());
    if let Some(fg) = file_glob {
        if fg.chars().count() > MAX_GLOB_PATTERN_CHARS {
            return Err(AppError::Invalid(crate::tr!(
                "file_glob trop long (max {MAX_GLOB_PATTERN_CHARS} caractères)",
                "file_glob too long (max {MAX_GLOB_PATTERN_CHARS} chars)"
            )));
        }
    }

    let root_canon = std::fs::canonicalize(root)?;
    let base = resolve_confined(root, opts.subpath.unwrap_or("."), scope, false)?;
    let limit = opts.max_results.unwrap_or(100).clamp(1, MAX_SEARCH_RESULTS);
    let walker = ignore::WalkBuilder::new(&base)
        .hidden(!opts.include_hidden)
        .git_ignore(true)
        .git_global(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();

    let mut out = String::new();
    let mut found = 0usize;
    let needle_lower = (!opts.use_regex && opts.case_insensitive).then(|| opts.pattern.to_ascii_lowercase());
    let effective_ci = opts.case_insensitive || cfg!(windows);

    for entry in walker.flatten().take(MAX_SEARCH_WALK) {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.path();
        let rel = display_rel(path, &root_canon);
        let file_name = path.file_name().and_then(|n| n.to_str());
        match opts.mode {
            SearchMode::Glob => {
                let matched = glob_match(opts.pattern, &rel, effective_ci)
                    || file_name.is_some_and(|name| glob_match(opts.pattern, name, effective_ci));
                if matched {
                    out.push_str(&rel);
                    out.push('\n');
                    found += 1;
                }
            }
            SearchMode::Grep => {
                if let Some(fg) = file_glob {
                    let ok = glob_match(fg, &rel, effective_ci)
                        || file_name.is_some_and(|name| glob_match(fg, name, effective_ci));
                    if !ok {
                        continue;
                    }
                }
                let Ok(meta) = entry.metadata() else { continue };
                if meta.len() > MAX_WRITE_BYTES as u64 {
                    continue;
                }
                let Ok(content) = std::fs::read_to_string(path) else { continue };
                for (idx, line) in content.lines().enumerate() {
                    let hit = if let Some(re) = compiled_re.as_ref() {
                        re.is_match(line)
                    } else if let Some(lower) = needle_lower.as_ref() {
                        line.to_ascii_lowercase().contains(lower)
                    } else {
                        line.contains(opts.pattern)
                    };
                    if hit {
                        let snippet: String = line.chars().take(240).collect();
                        out.push_str(&format!("{rel}:{}: {snippet}\n", idx + 1));
                        found += 1;
                        if found >= limit || out.len() >= MAX_SEARCH_OUTPUT_BYTES {
                            break;
                        }
                    }
                }
            }
        }
        if found >= limit || out.len() >= MAX_SEARCH_OUTPUT_BYTES {
            out.push_str("[… results truncated]\n");
            break;
        }
    }
    if found == 0 {
        out = "No matches found.".into();
    }
    Ok(WorkspaceOpResult { text: out, is_error: false, change: None })
}

async fn exec_git(
    root: &Path,
    scope: WorkspaceScope,
    git_op: GitOp,
    subpath: Option<&str>,
    staged: bool,
    limit: Option<usize>,
) -> AppResult<WorkspaceOpResult> {
    let root_canon = std::fs::canonicalize(root).map_err(|_| {
        AppError::NotFound(crate::tr!(
            "dossier de travail introuvable : {}",
            "working folder not found: {}",
            root.display()
        ))
    })?;
    let confined_rel = match subpath.map(str::trim).filter(|s| !s.is_empty() && *s != ".") {
        Some(raw) => {
            let resolved = resolve_confined(root, raw, scope, false)?;
            Some(display_rel(&resolved, &root_canon))
        }
        None => None,
    };
    let mut args: Vec<String> = match git_op {
        GitOp::Status => vec!["status".into(), "--short".into(), "--branch".into()],
        GitOp::Diff => {
            let mut a = vec!["diff".into(), "--no-ext-diff".into(), "--no-textconv".into()];
            if staged {
                a.push("--staged".into());
            }
            a
        }
        GitOp::Log => {
            let n = limit.unwrap_or(20).clamp(1, 50);
            vec![
                "log".into(),
                "--no-ext-diff".into(),
                "--no-textconv".into(),
                "--oneline".into(),
                "-n".into(),
                n.to_string(),
            ]
        }
        GitOp::Branch => vec!["branch".into(), "--list".into(), "--verbose".into()],
    };
    if let Some(rel) = confined_rel {
        if matches!(git_op, GitOp::Diff | GitOp::Log | GitOp::Status) {
            args.push("--".into());
            args.push(rel);
        }
    }

    let hooks_null = if cfg!(windows) { "core.hooksPath=NUL" } else { "core.hooksPath=/dev/null" };
    let mut cmd = tokio::process::Command::new("git");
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
    .args(&args)
    .current_dir(&root_canon)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    if let Some(path) = crate::env_path::path() {
        cmd.env("PATH", path);
    }

    let mut child = cmd.spawn().map_err(|e| AppError::Other(format!("git spawn failed: {e}")))?;
    let mut guard = KillOnDrop { pid: child.id() };
    let out_buf = Arc::new(Mutex::new(Vec::new()));
    let err_buf = Arc::new(Mutex::new(Vec::new()));
    let out_task =
        child.stdout.take().map(|r| tokio::spawn(read_capped_into(r, Arc::clone(&out_buf), MAX_CMD_STREAM_BYTES)));
    let err_task =
        child.stderr.take().map(|r| tokio::spawn(read_capped_into(r, Arc::clone(&err_buf), MAX_CMD_STREAM_BYTES)));

    let timeout = Duration::from_secs(GIT_OP_TIMEOUT_SECS);
    let wait_res = tokio::time::timeout(timeout, async {
        let status = child.wait().await;
        if let Some(t) = out_task {
            let _ = t.await;
        }
        if let Some(t) = err_task {
            let _ = t.await;
        }
        status
    })
    .await;

    match wait_res {
        Ok(status) => {
            guard.disarm();
            let status = status.map_err(|e| AppError::Other(format!("git wait failed: {e}")))?;
            let out_str = String::from_utf8_lossy(&out_buf.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
                .into_owned();
            let err_str = String::from_utf8_lossy(&err_buf.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
                .into_owned();
            let mut combined = String::new();
            if !out_str.is_empty() {
                combined.push_str(&out_str);
            }
            if !err_str.is_empty() {
                if !combined.is_empty() && !combined.ends_with('\n') {
                    combined.push('\n');
                }
                combined.push_str("[stderr]\n");
                combined.push_str(&err_str);
            }
            let text = if combined.trim().is_empty() {
                "(no output)".into()
            } else {
                truncate_head_tail(combined.trim_end(), MAX_CMD_OUTPUT_BYTES)
            };
            Ok(WorkspaceOpResult { text, is_error: !status.success(), change: None })
        }
        Err(_) => {
            drop(guard);
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            Ok(WorkspaceOpResult {
                text: format!("git timed out after {} s", timeout.as_secs()),
                is_error: true,
                change: None,
            })
        }
    }
}

async fn exec_run(
    root: &Path,
    scope: WorkspaceScope,
    command: &str,
    sub_cwd: Option<&str>,
    timeout_secs: Option<u64>,
) -> AppResult<WorkspaceOpResult> {
    if command.trim().is_empty() {
        return Err(AppError::Invalid(crate::tr!("commande vide", "empty command")));
    }
    let workdir = resolve_confined(root, sub_cwd.unwrap_or("."), scope, false)?;
    if !workdir.is_dir() {
        return Err(AppError::Invalid(crate::tr!(
            "le dossier d'exécution n'est pas un répertoire",
            "command working directory is not a folder"
        )));
    }
    let timeout = Duration::from_secs(timeout_secs.unwrap_or(DEFAULT_RUN_TIMEOUT_SECS).clamp(1, MAX_RUN_TIMEOUT_SECS));

    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-Command", command]);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            c.creation_flags(CREATE_NO_WINDOW);
        }
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", command]);
        #[cfg(unix)]
        c.process_group(0);
        c
    };
    cmd.current_dir(&workdir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(path) = crate::env_path::path() {
        cmd.env("PATH", path);
    }

    let mut child = cmd.spawn().map_err(|e| AppError::Other(format!("spawn failed: {e}")))?;
    let mut guard = KillOnDrop { pid: child.id() };
    let out_buf = Arc::new(Mutex::new(Vec::new()));
    let err_buf = Arc::new(Mutex::new(Vec::new()));
    let mut out_task =
        child.stdout.take().map(|r| tokio::spawn(read_capped_into(r, Arc::clone(&out_buf), MAX_CMD_STREAM_BYTES)));
    let mut err_task =
        child.stderr.take().map(|r| tokio::spawn(read_capped_into(r, Arc::clone(&err_buf), MAX_CMD_STREAM_BYTES)));

    let wait_all = async {
        let status = child.wait().await;
        if let Some(t) = out_task.take() {
            let _ = t.await;
        }
        if let Some(t) = err_task.take() {
            let _ = t.await;
        }
        status
    };

    let status = match tokio::time::timeout(timeout, wait_all).await {
        Ok(res) => {
            guard.disarm();
            res
        }
        Err(_) => {
            drop(guard);
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            if let Some(t) = out_task.take() {
                let _ = tokio::time::timeout(Duration::from_millis(500), t).await;
            }
            if let Some(t) = err_task.take() {
                let _ = tokio::time::timeout(Duration::from_millis(500), t).await;
            }
            let out_str = String::from_utf8_lossy(&out_buf.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
                .into_owned();
            let err_str = String::from_utf8_lossy(&err_buf.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
                .into_owned();
            let mut combined = format!("Command timed out after {} s", timeout.as_secs());
            if !out_str.is_empty() {
                combined.push('\n');
                combined.push_str(&out_str);
            }
            if !err_str.is_empty() {
                if !combined.ends_with('\n') {
                    combined.push('\n');
                }
                combined.push_str("[stderr]\n");
                combined.push_str(&err_str);
            }
            return Ok(WorkspaceOpResult {
                text: truncate_head_tail(combined.trim_end(), MAX_CMD_OUTPUT_BYTES),
                is_error: true,
                change: None,
            });
        }
    };

    let status = status.map_err(|e| AppError::Other(format!("wait failed: {e}")))?;
    let code = status.code().unwrap_or(-1);
    let out_str =
        String::from_utf8_lossy(&out_buf.lock().unwrap_or_else(std::sync::PoisonError::into_inner)).into_owned();
    let err_str =
        String::from_utf8_lossy(&err_buf.lock().unwrap_or_else(std::sync::PoisonError::into_inner)).into_owned();
    let mut combined = format!("exit code: {code}\n");
    if !out_str.is_empty() {
        combined.push_str(&out_str);
        if !combined.ends_with('\n') {
            combined.push('\n');
        }
    }
    if !err_str.is_empty() {
        combined.push_str("[stderr]\n");
        combined.push_str(&err_str);
    }
    Ok(WorkspaceOpResult {
        text: truncate_head_tail(combined.trim_end(), MAX_CMD_OUTPUT_BYTES),
        is_error: !status.success(),
        change: None,
    })
}

/// Executes a single workspace operation inside `root_cwd` with `scope`, `read_only`, and `allow_shell` enforcement.
pub async fn execute(
    root_cwd: &Path,
    scope: WorkspaceScope,
    read_only: bool,
    allow_shell: bool,
    op: WorkspaceOp,
) -> AppResult<WorkspaceOpResult> {
    if read_only && matches!(op, WorkspaceOp::Write { .. } | WorkspaceOp::Edit { .. } | WorkspaceOp::Run { .. }) {
        return Err(AppError::Invalid(crate::tr!(
            "action refusée en mode lecture seule (Plan)",
            "action refused in read-only (Plan) mode"
        )));
    }
    if !allow_shell && matches!(op, WorkspaceOp::Run { .. }) {
        return Err(AppError::Invalid(crate::tr!(
            "l'exécution de commandes shell à distance est désactivée sur cet appareil (Paramètres › Appareils)",
            "remote shell command execution is disabled on this device (Settings › Devices)"
        )));
    }
    let root = root_cwd.to_path_buf();
    match op {
        WorkspaceOp::Read { path, paths, offset, limit } => {
            tokio::task::spawn_blocking(move || exec_read(&root, scope, &path, paths.as_deref(), offset, limit)).await?
        }
        WorkspaceOp::Write { path, content } => {
            tokio::task::spawn_blocking(move || exec_write(&root, scope, &path, &content)).await?
        }
        WorkspaceOp::Edit { path, old_text, new_text, replace_all } => {
            tokio::task::spawn_blocking(move || {
                exec_edit(&root, scope, &path, &old_text, &new_text, replace_all.unwrap_or(false))
            })
            .await?
        }
        WorkspaceOp::Search {
            mode,
            pattern,
            path,
            case_insensitive,
            max_results,
            regex,
            include_hidden,
            file_glob,
        } => {
            tokio::task::spawn_blocking(move || {
                exec_search(
                    &root,
                    scope,
                    SearchOptions {
                        mode,
                        pattern: &pattern,
                        subpath: path.as_deref(),
                        case_insensitive: case_insensitive.unwrap_or(false),
                        max_results,
                        use_regex: regex.unwrap_or(false),
                        include_hidden: include_hidden.unwrap_or(false),
                        file_glob: file_glob.as_deref(),
                    },
                )
            })
            .await?
        }
        WorkspaceOp::Git { git_op, path, staged, limit } => {
            exec_git(&root, scope, git_op, path.as_deref(), staged.unwrap_or(false), limit).await
        }
        WorkspaceOp::Run { command, cwd, timeout_secs } => {
            exec_run(&root, scope, &command, cwd.as_deref(), timeout_secs).await
        }
    }
}

/// Checks whether `root_cwd` is inside (or equal to) at least one registered Neuron project on this device.
async fn verify_registered_project(state: &Shared, root_cwd: &str) -> AppResult<()> {
    let projects = state.db.call(|c| projects::list(c)).await?;
    let root_owned = root_cwd.to_string();
    let inside = tokio::task::spawn_blocking(move || -> AppResult<bool> {
        let target = std::fs::canonicalize(&root_owned).map_err(|_| {
            AppError::NotFound(crate::tr!(
                "dossier de travail introuvable : {root_owned}",
                "working folder not found: {root_owned}"
            ))
        })?;
        Ok(projects.iter().filter_map(|p| std::fs::canonicalize(&p.path).ok()).any(|p| target.starts_with(&p)))
    })
    .await??;
    if !inside {
        return Err(AppError::Invalid(crate::tr!(
            "dossier refusé : seuls les projets enregistrés dans Neuron sont autorisés sur cet appareil",
            "folder refused: only registered Neuron projects are allowed on this device"
        )));
    }
    Ok(())
}

/// Authorizes and executes a workspace op received from a paired client (Direction 1: host mode).
pub async fn execute_as_host(
    state: &Shared,
    root_cwd: &str,
    read_only: bool,
    op: WorkspaceOp,
) -> AppResult<WorkspaceOpResult> {
    let settings = state.db.call(|c| load_settings(c)).await?;
    if !settings.allow_remote_tools {
        return Err(AppError::Invalid(crate::tr!(
            "l'exécution d'outils distants est désactivée sur cet appareil (Paramètres › Appareils)",
            "remote tool execution is disabled on this device (Settings › Devices)"
        )));
    }
    if settings.remote_tools_scope == WorkspaceScope::ProjectOnly {
        verify_registered_project(state, root_cwd).await?;
    }
    execute(Path::new(root_cwd), settings.remote_tools_scope, read_only, settings.allow_remote_shell, op).await
}

/// Authorizes and executes a workspace op using an explicit grant issued by this device (Direction 2).
pub async fn execute_with_grant(
    state: &Shared,
    peer_node_id: &str,
    grant_id: &str,
    read_only: bool,
    op: WorkspaceOp,
) -> AppResult<WorkspaceOpResult> {
    let (gid, peer) = (grant_id.to_string(), peer_node_id.to_string());
    let (grant, settings) =
        state.db.call(move |c| Ok((store::get_active_grant(c, &gid, &peer, now_ms())?, load_settings(c)?))).await?;
    let grant = grant.ok_or_else(|| {
        AppError::Invalid(crate::tr!(
            "autorisation d'accès au dossier révoquée ou invalide",
            "workspace access grant revoked or invalid"
        ))
    })?;
    let effective_read_only = grant.read_only || read_only;
    // Shell execution is never sandboxed by `ProjectOnly`, so it always requires the explicit shell opt-in.
    let allow_shell = settings.allow_remote_shell;
    execute(Path::new(&grant.root_cwd), grant.scope, effective_read_only, allow_shell, op).await
}

/// Builds a project `ContextBundle` on this device for a remote AI host.
pub async fn build_context(
    state: &Shared,
    root_cwd: &str,
    project_name: Option<String>,
) -> AppResult<Option<ContextBundle>> {
    let root = PathBuf::from(root_cwd);
    if !root.is_dir() {
        return Ok(None);
    }
    let opts = state.db.call(|c| crate::app_settings::load(c)).await?.context;
    let name = project_name.unwrap_or_else(|| {
        root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "project".into())
    });
    let bundle = tokio::task::spawn_blocking(move || crate::context::build(&root, &name, now_ms(), &opts)).await??;
    Ok(Some(bundle))
}

/// Context builder authorized in host mode (Direction 1).
pub async fn build_context_as_host(
    state: &Shared,
    root_cwd: &str,
    project_name: Option<String>,
) -> AppResult<Option<ContextBundle>> {
    let settings = state.db.call(|c| load_settings(c)).await?;
    if !settings.allow_remote_tools {
        return Err(AppError::Invalid(crate::tr!(
            "l'exécution d'outils distants est désactivée sur cet appareil",
            "remote tool execution is disabled on this device"
        )));
    }
    if settings.remote_tools_scope == WorkspaceScope::ProjectOnly {
        verify_registered_project(state, root_cwd).await?;
    }
    build_context(state, root_cwd, project_name).await
}

/// Context builder authorized via an explicit grant (Direction 2).
pub async fn build_context_with_grant(
    state: &Shared,
    peer_node_id: &str,
    grant_id: &str,
    project_name: Option<String>,
) -> AppResult<Option<ContextBundle>> {
    let (gid, peer) = (grant_id.to_string(), peer_node_id.to_string());
    let grant = state.db.call(move |c| store::get_active_grant(c, &gid, &peer, now_ms())).await?.ok_or_else(|| {
        AppError::Invalid(crate::tr!(
            "autorisation d'accès au dossier révoquée ou invalide",
            "workspace access grant revoked or invalid"
        ))
    })?;
    build_context(state, &grant.root_cwd, project_name).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("neuron-ws-{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn confinement_blocks_parent_traversal() {
        let root = temp_dir("confine");
        let outside = temp_dir("outside");
        std::fs::write(root.join("ok.txt"), "hello").unwrap();
        std::fs::write(outside.join("secret.txt"), "nope").unwrap();

        assert!(resolve_confined(&root, "ok.txt", WorkspaceScope::ProjectOnly, false).is_ok());
        assert!(resolve_confined(&root, "sub/new.txt", WorkspaceScope::ProjectOnly, true).is_ok());
        assert!(resolve_confined(&root, "../secret.txt", WorkspaceScope::ProjectOnly, true).is_err());
        assert!(
            resolve_confined(
                &root,
                &outside.join("secret.txt").display().to_string(),
                WorkspaceScope::ProjectOnly,
                false
            )
            .is_err()
        );
        // Full scope permits paths outside root.
        assert!(
            resolve_confined(&root, &outside.join("secret.txt").display().to_string(), WorkspaceScope::Full, false)
                .is_ok()
        );

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[tokio::test]
    async fn read_write_edit_search_and_read_only() {
        let root = temp_dir("ops");
        // Write computes a FileChange diff.
        let res = execute(
            &root,
            WorkspaceScope::ProjectOnly,
            false,
            false,
            WorkspaceOp::Write {
                path: "src/hello.rs".into(),
                content: "fn main() {\n    println!(\"hi\");\n}\n".into(),
            },
        )
        .await
        .unwrap();
        assert!(!res.is_error);
        let change = res.change.expect("write returns FileChange");
        assert_eq!((change.path.as_str(), change.kind.as_str(), change.added), ("src/hello.rs", "add", 3));

        // Edit updates file and produces unified diff.
        let res = execute(
            &root,
            WorkspaceScope::ProjectOnly,
            false,
            false,
            WorkspaceOp::Edit {
                path: "src/hello.rs".into(),
                old_text: "println!(\"hi\");".into(),
                new_text: "println!(\"bonjour\");".into(),
                replace_all: None,
            },
        )
        .await
        .unwrap();
        let change = res.change.expect("edit returns FileChange");
        assert_eq!((change.kind.as_str(), change.added, change.removed), ("update", 1, 1));
        assert!(change.diff.contains("+    println!(\"bonjour\");"));

        // Read returns numbered lines.
        let read = execute(
            &root,
            WorkspaceScope::ProjectOnly,
            true,
            false,
            WorkspaceOp::Read { path: "src/hello.rs".into(), paths: None, offset: Some(1), limit: Some(10) },
        )
        .await
        .unwrap();
        assert!(read.text.contains("2:     println!(\"bonjour\");"));

        // Batch read reads multiple files with inline error reporting for missing ones.
        let batch = execute(
            &root,
            WorkspaceScope::ProjectOnly,
            true,
            false,
            WorkspaceOp::Read {
                path: String::new(),
                paths: Some(vec!["src/hello.rs".into(), "missing.rs".into()]),
                offset: None,
                limit: None,
            },
        )
        .await
        .unwrap();
        assert!(batch.text.contains("=== src/hello.rs ==="));
        assert!(batch.text.contains("=== missing.rs ===") && batch.text.contains("[error:"));

        // Search (glob including root-level `src/**/*.rs` + grep with regex & file_glob).
        assert!(glob_match("src/**/*.rs", "src/main.rs", false));
        assert!(glob_match("src/**/*.rs", "src/a/b/main.rs", false));
        assert!(!glob_match("src/**/main.rs", "src/not_main.rs", false));
        assert!(glob_match("**/*.rs", "main.rs", false));

        let glob = execute(
            &root,
            WorkspaceScope::ProjectOnly,
            true,
            false,
            WorkspaceOp::Search {
                mode: SearchMode::Glob,
                pattern: "src/**/*.rs".into(),
                path: None,
                case_insensitive: None,
                max_results: None,
                regex: None,
                include_hidden: None,
                file_glob: None,
            },
        )
        .await
        .unwrap();
        assert!(glob.text.contains("src/hello.rs"));

        let grep = execute(
            &root,
            WorkspaceScope::ProjectOnly,
            true,
            false,
            WorkspaceOp::Search {
                mode: SearchMode::Grep,
                pattern: "bon(jour|soir)".into(),
                path: None,
                case_insensitive: None,
                max_results: None,
                regex: Some(true),
                include_hidden: None,
                file_glob: Some("*.rs".into()),
            },
        )
        .await
        .unwrap();
        assert!(grep.text.contains("src/hello.rs:2:"));

        // Read-only git works even in plan mode and with shell disabled (tested on the repo root).
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let git_res = execute(
            repo_root,
            WorkspaceScope::ProjectOnly,
            true,
            false,
            WorkspaceOp::Git { git_op: GitOp::Status, path: None, staged: None, limit: None },
        )
        .await
        .unwrap();
        assert!(!git_res.is_error, "{}", git_res.text);
        assert!(git_res.text.contains("##"));

        // Read-only (plan mode) refuses mutations and shell.
        for op in [
            WorkspaceOp::Write { path: "a.txt".into(), content: "x".into() },
            WorkspaceOp::Edit {
                path: "src/hello.rs".into(),
                old_text: "a".into(),
                new_text: "b".into(),
                replace_all: None,
            },
            WorkspaceOp::Run { command: "echo hi".into(), cwd: None, timeout_secs: Some(5) },
        ] {
            assert!(execute(&root, WorkspaceScope::ProjectOnly, true, true, op).await.is_err());
        }

        // Run is refused when shell opt-in is disabled, even outside read-only mode.
        assert!(
            execute(
                &root,
                WorkspaceScope::ProjectOnly,
                false,
                false,
                WorkspaceOp::Run { command: "echo blocked".into(), cwd: None, timeout_secs: Some(5) },
            )
            .await
            .is_err()
        );

        // Run executes a simple command when explicitly opted in.
        let run = execute(
            &root,
            WorkspaceScope::ProjectOnly,
            false,
            true,
            WorkspaceOp::Run { command: "echo neuron-ok".into(), cwd: None, timeout_secs: Some(10) },
        )
        .await
        .unwrap();
        assert!(!run.is_error, "{}", run.text);
        assert!(run.text.contains("neuron-ok"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn confinement_blocks_dangling_symlink_escape() {
        let root = temp_dir("symlink-root");
        let outside = temp_dir("symlink-out");
        let target = outside.join("escaped.txt");
        let link = root.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(resolve_confined(&root, "link.txt", WorkspaceScope::ProjectOnly, true).is_err());
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[test]
    fn write_and_edit_reject_git_directory() {
        let root = temp_dir("git-block");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/config"), "[core]\n").unwrap();
        assert!(exec_write(&root, WorkspaceScope::ProjectOnly, ".git/config", "evil").is_err());
        assert!(exec_write(&root, WorkspaceScope::ProjectOnly, ".GIT/hooks/pre-commit", "evil").is_err());
        assert!(exec_edit(&root, WorkspaceScope::ProjectOnly, ".git/config", "[core]", "[evil]", false).is_err());
        assert!(exec_write(&root, WorkspaceScope::ProjectOnly, ".gitignore", "target/\n").is_ok());
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn confinement_rejects_windows_ads() {
        let root = temp_dir("ads-block");
        assert!(resolve_confined(&root, "note.txt:hidden", WorkspaceScope::ProjectOnly, true).is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}
