//! Agents launched by an agent — not the CLI's own sub-agents (Claude `Task`), but other agent CLIs it starts:
//! `agy` through `scripts/neon-bridge.sh`, `codex exec`, `gemini -p`… Recognised two ways, merged here:
//! - in the shell commands of every agent's tool calls ([`detect_cli`]);
//! - in the chat's process tree ([`crate::agents::proc_watch`]), which also catches agents started by a script.
//!
//! [`SubagentTracker`] (one per session) turns both into one sub-agent each, identified by the shell tool call that
//! launched it, or `proc:<pid>` when no command announced it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::agents::events::{SubagentSource, SubagentStatus};

/// Agent CLIs by program name → key shown by the UI (`claude`, `codex`, `antigravity`, `gemini`, or the name).
const PROGRAMS: &[(&str, &str)] = &[
    ("claude", "claude"),
    ("codex", "codex"),
    ("agy", "antigravity"),
    ("antigravity", "antigravity"),
    ("neon-bridge", "antigravity"),
    ("gemini", "gemini"),
    ("cursor-agent", "cursor"),
    ("opencode", "opencode"),
    ("aider", "aider"),
    ("qwen", "qwen"),
    ("goose", "goose"),
    ("amp", "amp"),
    ("crush", "crush"),
    ("copilot", "copilot"),
];

/// npm packages of agent CLIs (run as `node …/<package>/…` or `npx <package>`).
const PACKAGES: &[(&str, &str)] = &[
    ("@anthropic-ai/claude-code", "claude"),
    ("@openai/codex", "codex"),
    ("@google/gemini-cli", "gemini"),
    ("@qwen-code/qwen-code", "qwen"),
    ("opencode-ai", "opencode"),
    ("@sourcegraph/amp", "amp"),
    ("@github/copilot", "copilot"),
];

/// First arguments (or slash commands passed to `--print` / `-p`) that make a CLI call a quick utility,
/// not an agent at work.
const UTILITY_ARGS: &[&str] = &[
    "--version",
    "-v",
    "-V",
    "version",
    "--help",
    "-h",
    "help",
    "mcp",
    "auth",
    "login",
    "logout",
    "config",
    "model",
    "models",
    "context",
    "quota",
    "usage",
    "cost",
    "credits",
    "effort",
    "permissions",
    "skills",
    "hooks",
    "update",
    "upgrade",
    "doctor",
    "install",
    "completion",
    "features",
    "debug",
    "status",
    "setup-token",
    "changelog",
    "conversations",
    "agents",
    "plugin",
    "plugins",
    "stats",
    "memory",
    "clear",
    "compact",
];

/// Agent CLI option flags that consume the next argument as a value (not the subcommand or prompt).
const CLI_VALUE_FLAGS: &[&str] = &[
    "-m",
    "--model",
    "--effort",
    "--conversation",
    "--resume",
    "-r",
    "--session-id",
    "--output-format",
    "--input-format",
    "--mode",
    "--permission-mode",
    "--approval-mode",
    "--settings",
    "--cwd",
    "-C",
    "--cd",
    "-d",
    "--add-dir",
    "--profile",
    "--sandbox",
    "-s",
    "-a",
    "--ask-for-approval",
    "-c",
    "--config",
    "-f",
    "--file",
    "-i",
    "--image",
    "-o",
    "--output-last-message",
    "--color",
    "--max-turns",
    "--max-budget-usd",
    "--mcp-config",
    "--system-prompt",
    "--append-system-prompt",
    "--allowedTools",
    "--allowed-tools",
    "--disallowedTools",
    "--disallowed-tools",
    "--agents",
    "--fallback-model",
    "--betas",
];

/// Returns `true` when `token` is a CLI slash command (e.g. `/help`, `/model`, `/context`, `/plugin list`)
/// rather than a natural-language task prompt or a filesystem path (`/tmp/prompt.txt`).
fn is_slash_utility(token: &str) -> bool {
    let trimmed = token.trim();
    let Some(rest) = trimmed.strip_prefix('/') else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    let first = rest.split_whitespace().next().unwrap_or("");
    if first.is_empty() || first.contains('/') {
        return false;
    }
    let lower = first.to_ascii_lowercase();
    UTILITY_ARGS.contains(&lower.as_str()) || first.len() == rest.len()
}

/// Whether `args` (after the program) make an agent CLI call a quick utility (`--version`, `mcp list`,
/// `agy --print /model`…), not an agent at work.
pub fn is_utility_call<S: AsRef<str>>(args: &[S]) -> bool {
    let mut first_positional: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_ref();
        if a == "--" {
            if first_positional.is_none()
                && let Some(next) = args.get(i + 1)
            {
                first_positional = Some(next.as_ref());
            }
            break;
        }
        if matches!(a, "--help" | "-h" | "--version" | "-V") {
            return true;
        }
        if a == "-v" && first_positional.is_none() {
            return true;
        }
        if let Some(val) =
            a.strip_prefix("--print=").or_else(|| a.strip_prefix("-p=")).or_else(|| a.strip_prefix("--prompt="))
        {
            if is_slash_utility(val) {
                return true;
            }
            if first_positional.is_none() {
                first_positional = Some(val);
            }
            i += 1;
            continue;
        }
        if matches!(a, "-p" | "--print" | "--prompt") {
            if args.get(i + 1).is_some_and(|next| is_slash_utility(next.as_ref())) {
                return true;
            }
            i += 1;
            continue;
        }
        if CLI_VALUE_FLAGS.contains(&a) {
            i += 1;
            if args.get(i).is_some_and(|v| !v.as_ref().starts_with('-')) {
                i += 1;
            }
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        if first_positional.is_none() {
            first_positional = Some(a);
        }
        i += 1;
    }
    first_positional.is_some_and(|a| {
        let lower = a.to_ascii_lowercase();
        UTILITY_ARGS.contains(&lower.as_str()) || is_slash_utility(a)
    })
}

/// Whether `args` start an agent CLI that receives its work on stdin through a protocol (`claude --input-format
/// stream-json`, `agy acp`). Its command line does not tell an agent at work from a probe that only reads the
/// CLI's capabilities (`initialize`, then exit). No arguments at all (not readable yet) is just as undecided.
pub fn is_protocol_driven<S: AsRef<str>>(args: &[S]) -> bool {
    let arg = |i: usize| args.get(i).map(|a| a.as_ref());
    arg(0).is_none_or(|a| a == "acp")
        || (0..args.len()).any(|i| match arg(i) {
            Some("--input-format") => arg(i + 1) == Some("stream-json"),
            Some(a) => matches!(a, "--input-format=stream-json" | "--acp" | "--experimental-acp"),
            None => false,
        })
}

/// Whether a command writes out a stream-json user message (`{"type":"user",…}`): real work for the agent it feeds.
fn has_user_message(command: &str) -> bool {
    let compact: String = command.chars().filter(|c| !c.is_whitespace() && *c != '\\').collect();
    compact.contains(r#""type":"user""#)
}

/// Commands that run the next word as the program.
const WRAPPERS: &[&str] = &["env", "sudo", "nohup", "time", "exec", "command", "stdbuf", "timeout", "nice", "xargs"];
const RUNNERS: &[&str] = &["npx", "bunx", "pnpx", "uvx", "dlx"];
const SHELLS: &[&str] = &["bash", "sh", "zsh", "fish", "dash"];

/// Program name without folders nor Windows extension, lowercase (`C:\…\agy.exe` → `agy`).
fn base_name(program: &str) -> String {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program).to_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".ps1", ".sh", ".js", ".mjs"] {
        if let Some(stem) = name.strip_suffix(ext) {
            return stem.to_string();
        }
    }
    name
}

/// Key of an agent CLI from a program name, or of a package path (`…/node_modules/@google/gemini-cli/…`).
pub fn program_key(program: &str) -> Option<&'static str> {
    let base = base_name(program);
    if let Some((_, key)) = PROGRAMS.iter().find(|(name, _)| *name == base) {
        return Some(key);
    }
    let path = program.replace('\\', "/").to_lowercase();
    PACKAGES
        .iter()
        .find(|(pkg, _)| path == *pkg || path.contains(&format!("{pkg}/")) || path.starts_with(&format!("{pkg}@")))
        .map(|(_, key)| *key)
}

/// An agent CLI recognised in a command line.
#[derive(Debug, Clone, PartialEq)]
pub struct Detected {
    pub key: &'static str,
    /// Program as written (`agy`, `scripts/neon-bridge.sh`).
    pub program: String,
    /// The prompt, when one is visible (longest argument with spaces).
    pub prompt: Option<String>,
    /// Model flag (`-m <id>` / `--model <id>` / `--model=<id>`), when present.
    pub model: Option<String>,
}

/// Maximum nesting depth when recursively inspecting `bash -c` / `sh -c` inline scripts.
const MAX_SCRIPT_DEPTH: u8 = 4;

/// Shell keywords that introduce a command in command position.
const COMMAND_PREFIX_KEYWORDS: &[&str] = &["!", "then", "else", "elif", "do", "{"];

#[derive(Debug)]
struct HeredocSpec {
    delimiter: String,
    strip_tabs: bool,
}

#[derive(Debug, PartialEq)]
enum ShellToken {
    Word(String),
    Sep,
}

/// True when `word` is a shell environment assignment (`NAME=value`) with a valid identifier name.
fn is_env_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_shell_meta(c: char) -> bool {
    matches!(c, '&' | '|' | ';' | '<' | '>' | '(' | ')' | '\n' | '\r')
}

/// Consumes a single shell word (respecting single/double quotes and `\\\n` line continuation) for
/// redirection targets or heredoc delimiters.
fn consume_word(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, strip_escapes: bool) -> String {
    while chars.peek().is_some_and(|c| *c == ' ' || *c == '\t') {
        chars.next();
    }
    let mut out = String::new();
    while let Some(&c) = chars.peek() {
        if c == ' ' || c == '\t' || is_shell_meta(c) {
            break;
        }
        chars.next();
        match c {
            '\'' => {
                for q in chars.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    out.push(q);
                }
            }
            '"' => {
                while let Some(q) = chars.next() {
                    match q {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => {
                            if let Some(n) = chars.next() {
                                out.push(n);
                            }
                        }
                        _ => out.push(q),
                    }
                }
            }
            '\\' if matches!(chars.peek(), Some('\n' | '\r')) => {
                if chars.next() == Some('\r') && chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            '\\' if strip_escapes => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Skips lines of a heredoc body until the matching terminator line (or EOF).
fn skip_heredoc_body(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, spec: &HeredocSpec) {
    loop {
        let mut line = String::new();
        let mut saw_any = false;
        for c in chars.by_ref() {
            saw_any = true;
            if c == '\n' {
                break;
            }
            line.push(c);
        }
        if !saw_any {
            break;
        }
        let trimmed = line.strip_suffix('\r').unwrap_or(&line);
        let candidate = if spec.strip_tabs { trimmed.trim_start_matches('\t') } else { trimmed };
        if candidate == spec.delimiter {
            break;
        }
    }
}

/// Tokenizes a shell command into words and command separators (`&&`, `||`, `|`, `|&`, `;`, `&`, `\n`),
/// stripping heredoc bodies, comments, and redirection operators/targets.
fn tokenize(command: &str) -> Vec<ShellToken> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut word_has_quotes = false;
    let mut pending_heredocs: Vec<HeredocSpec> = Vec::new();
    let mut chars = command.chars().peekable();

    let flush = |word: &mut String, in_word: &mut bool, word_has_quotes: &mut bool, out: &mut Vec<ShellToken>| {
        if *in_word {
            out.push(ShellToken::Word(std::mem::take(word)));
            *in_word = false;
            *word_has_quotes = false;
        }
    };

    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                word_has_quotes = true;
                for q in chars.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    word.push(q);
                }
            }
            '"' => {
                in_word = true;
                word_has_quotes = true;
                while let Some(q) = chars.next() {
                    match q {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => {
                            if let Some(n) = chars.next() {
                                word.push(n);
                            }
                        }
                        _ => word.push(q),
                    }
                }
            }
            '\\' if matches!(chars.peek(), Some('\n' | '\r')) => {
                if chars.next() == Some('\r') && chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            '#' if !in_word => {
                while let Some(&n) = chars.peek() {
                    if n == '\n' {
                        break;
                    }
                    chars.next();
                }
            }
            '<' | '>' => {
                // Drop an unquoted numeric fd prefix immediately preceding `<` or `>` (e.g. `2>&1`, `1>out`).
                if in_word && !word_has_quotes && !word.is_empty() && word.chars().all(|ch| ch.is_ascii_digit()) {
                    word.clear();
                    in_word = false;
                } else {
                    flush(&mut word, &mut in_word, &mut word_has_quotes, &mut out);
                }
                if c == '<' && chars.peek() == Some(&'<') {
                    chars.next();
                    if chars.peek() == Some(&'<') {
                        // Here-string `<<< word`: consume its argument word.
                        chars.next();
                        let _ = consume_word(&mut chars, false);
                    } else {
                        // Heredoc `<<WORD`, `<<'WORD'`, `<<"WORD"`, `<<-WORD`.
                        let strip_tabs = if chars.peek() == Some(&'-') {
                            chars.next();
                            true
                        } else {
                            false
                        };
                        let delimiter = consume_word(&mut chars, true);
                        if !delimiter.is_empty() {
                            pending_heredocs.push(HeredocSpec { delimiter, strip_tabs });
                        }
                    }
                } else {
                    // Other redirections: `>`, `>>`, `>|`, `>&`, `<`, `<>`, `<&`.
                    if matches!(chars.peek(), Some('>' | '<' | '&' | '|')) {
                        chars.next();
                    }
                    let _ = consume_word(&mut chars, false);
                }
            }
            '&' if chars.peek() == Some(&'>') => {
                // Combined stdout+stderr redirection `&>` / `&>>`.
                flush(&mut word, &mut in_word, &mut word_has_quotes, &mut out);
                chars.next();
                if chars.peek() == Some(&'>') {
                    chars.next();
                }
                let _ = consume_word(&mut chars, false);
            }
            '&' | '|' | ';' => {
                flush(&mut word, &mut in_word, &mut word_has_quotes, &mut out);
                if (c == '&' && chars.peek() == Some(&'&')) || (c == '|' && matches!(chars.peek(), Some('|' | '&'))) {
                    chars.next();
                }
                out.push(ShellToken::Sep);
            }
            '(' => {
                if !in_word {
                    out.push(ShellToken::Sep);
                } else {
                    // Part of a word (e.g. bash array assignment `arr=(...)`): consume balanced parens into the word.
                    word.push('(');
                    let mut depth = 1u32;
                    while let Some(p) = chars.next() {
                        word.push(p);
                        match p {
                            '(' => depth += 1,
                            ')' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            '\'' => {
                                for q in chars.by_ref() {
                                    word.push(q);
                                    if q == '\'' {
                                        break;
                                    }
                                }
                            }
                            '"' => {
                                while let Some(q) = chars.next() {
                                    word.push(q);
                                    if q == '"' {
                                        break;
                                    }
                                    if q == '\\'
                                        && let Some(n) = chars.next()
                                    {
                                        word.push(n);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            ')' => {
                flush(&mut word, &mut in_word, &mut word_has_quotes, &mut out);
                out.push(ShellToken::Sep);
            }
            '\n' => {
                flush(&mut word, &mut in_word, &mut word_has_quotes, &mut out);
                out.push(ShellToken::Sep);
                for spec in pending_heredocs.drain(..) {
                    skip_heredoc_body(&mut chars, &spec);
                }
            }
            '\r' => flush(&mut word, &mut in_word, &mut word_has_quotes, &mut out),
            c if c.is_whitespace() => flush(&mut word, &mut in_word, &mut word_has_quotes, &mut out),
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    flush(&mut word, &mut in_word, &mut word_has_quotes, &mut out);
    out
}

/// The agent CLI a shell command starts, if any (`cat claude.md`, `grep codex`, `claude --version` → none).
pub fn detect_cli(command: &str) -> Option<Detected> {
    detect_cli_depth(command, 0)
}

fn detect_cli_depth(command: &str, depth: u8) -> Option<Detected> {
    if depth > MAX_SCRIPT_DEPTH {
        return None;
    }
    let tokens = tokenize(command);
    let user_message = has_user_message(command);
    for segment in tokens.split(|t| *t == ShellToken::Sep) {
        let words: Vec<&str> = segment
            .iter()
            .filter_map(|t| match t {
                ShellToken::Word(w) => Some(w.as_str()),
                ShellToken::Sep => None,
            })
            .collect();
        if let Some(found) = detect_segment(&words, depth, user_message) {
            return Some(found);
        }
    }
    None
}

/// Wrapper flags that take a separate following argument word.
fn wrapper_flag_takes_arg(wrapper: &str, flag: &str) -> bool {
    match wrapper {
        "env" => matches!(flag, "-u" | "--unset" | "-C" | "--chdir" | "-P" | "-S" | "--split-string"),
        "timeout" => matches!(flag, "-k" | "--kill-after" | "-s" | "--signal"),
        "nice" => flag == "-n",
        "stdbuf" => matches!(flag, "-i" | "-o" | "-e"),
        "exec" => flag == "-a",
        "sudo" => {
            matches!(flag, "-u" | "--user" | "-g" | "--group" | "-C" | "-p" | "-h" | "-r" | "-t" | "-D" | "--chdir")
        }
        "xargs" => matches!(flag, "-I" | "-L" | "-n" | "-P" | "-d" | "-E" | "-s" | "-a"),
        _ => false,
    }
}

/// Skips flags of a shell invocation (`bash -euo pipefail script.sh`, `sh -c '...'`).
/// Returns `ShellAction::RunScript(code)` for `-c`, `ShellAction::NoExec` for syntax-check `-n`,
/// or `ShellAction::NextIndex(idx)` pointing at the script file argument (if any).
enum ShellAction<'a> {
    RunScript(&'a str),
    NoExec,
    NextIndex(usize),
}

fn parse_shell_invocation<'a>(words: &'a [&'a str], start: usize) -> ShellAction<'a> {
    let mut i = start + 1;
    while let Some(&w) = words.get(i) {
        if w == "--" {
            i += 1;
            break;
        }
        if !w.starts_with('-') && !w.starts_with('+') {
            break;
        }
        if w == "-c" || (w.starts_with('-') && !w.starts_with("--") && w[1..].contains('c')) {
            return match words.get(i + 1) {
                Some(&script) => ShellAction::RunScript(script),
                None => ShellAction::NoExec,
            };
        }
        if w == "-n" || (w.starts_with('-') && !w.starts_with("--") && w[1..].contains('n')) {
            return ShellAction::NoExec;
        }
        let takes_opt_arg = w == "-o" || w == "+o" || (w.starts_with('-') && !w.starts_with("--") && w.ends_with('o'));
        i += 1;
        if takes_opt_arg && words.get(i).is_some() {
            i += 1;
        }
    }
    ShellAction::NextIndex(i)
}

fn detect_segment(words: &[&str], depth: u8, user_message: bool) -> Option<Detected> {
    let mut i = 0;
    // `FOO=bar cmd`, prefix keywords, wrappers (`env`, `timeout N`, `nohup`…), runners, `bash script.sh` / `bash -c`.
    loop {
        let word = *words.get(i)?;
        if COMMAND_PREFIX_KEYWORDS.contains(&word) || is_env_assignment(word) {
            i += 1;
            continue;
        }
        let base = base_name(word);
        if WRAPPERS.contains(&base.as_str()) {
            i += 1;
            while let Some(&w) = words.get(i) {
                if w == "--" {
                    i += 1;
                    break;
                }
                if !w.starts_with('-') {
                    break;
                }
                if base == "command" && (w == "-v" || w == "-V") {
                    return None;
                }
                i += 1;
                if wrapper_flag_takes_arg(&base, w) && words.get(i).is_some() {
                    i += 1;
                }
            }
            if base == "timeout" {
                // `timeout [OPTS] DURATION COMMAND [ARGS...]`
                let _ = words.get(i)?;
                i += 1;
            }
        } else if RUNNERS.contains(&base.as_str()) || base == "pnpm" || base == "yarn" {
            i += 1;
            while words.get(i).is_some_and(|w| w.starts_with('-') || *w == "dlx" || *w == "exec") {
                i += 1;
            }
        } else if SHELLS.contains(&base.as_str()) {
            match parse_shell_invocation(words, i) {
                ShellAction::RunScript(script) => return detect_cli_depth(script, depth + 1),
                ShellAction::NoExec => return None,
                ShellAction::NextIndex(next) => {
                    if next < words.len() {
                        i = next;
                    } else {
                        break;
                    }
                }
            }
        } else {
            break;
        }
    }
    let program = *words.get(i)?;
    let key = program_key(program)?;
    let args = &words[i + 1..];
    if args.is_empty() && key != "antigravity" {
        // `claude` alone = interactive session, not something an agent runs.
        return None;
    }
    if is_utility_call(args) {
        return None;
    }
    // Maybe only a probe: left to the process watch, which lists it if it keeps running.
    if !args.is_empty() && is_protocol_driven(args) && !user_message {
        return None;
    }
    let prompt = args.iter().filter(|a| a.contains(' ')).max_by_key(|a| a.len()).map(|a| a.trim().to_string());
    let model = extract_model_flag(args);
    Some(Detected { key, program: program.to_string(), prompt, model })
}

/// Extracts `-m <val>`, `--model <val>`, or `--model=<val>` from an agent CLI invocation.
fn extract_model_flag(args: &[&str]) -> Option<String> {
    let mut i = 0;
    while let Some(&arg) = args.get(i) {
        if arg == "--" {
            break;
        }
        if let Some(val) = arg.strip_prefix("--model=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('-') {
                return Some(trimmed.to_string());
            }
        } else if (arg == "--model" || arg == "-m")
            && let Some(&next) = args.get(i + 1)
        {
            let trimmed = next.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('-') {
                return Some(trimmed.to_string());
            }
        }
        i += 1;
    }
    None
}

/// Tools that run a shell command, for every agent (Claude `Bash`, Codex `Shell`, agy `run_command`…).
pub fn is_shell_tool(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "bash" | "powershell" | "shell" | "exec" | "run_command" | "execute_command" | "run_shell_command"
    )
}

/// Command line of a shell tool call's input.
pub fn shell_command(input: &serde_json::Value) -> Option<&str> {
    ["command", "cmd", "CommandLine", "Command"].iter().find_map(|k| input.get(*k).and_then(|v| v.as_str()))
}

/// Last `max` non-empty lines of a command's output, terminal escape codes removed.
pub fn output_tail(output: &str, max: usize) -> String {
    let clean = strip_ansi(output);
    let lines: Vec<&str> = clean.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(max)..].join("\n")
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if c != '\r' {
                out.push(c);
            }
            continue;
        }
        match chars.next() {
            // CSI: parameters then one final byte in @..~
            Some('[') => {
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            // OSC: up to BEL or ESC \
            Some(']') => {
                while let Some(n) = chars.next() {
                    if n == '\u{7}' || (n == '\u{1b}' && chars.peek() == Some(&'\\')) {
                        if n == '\u{1b}' {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// An agent process found under a chat (see [`crate::agents::proc_watch`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ProcAgent {
    pub pid: u32,
    pub key: &'static str,
    pub command: String,
    /// See [`is_protocol_driven`]: listed only once it has run for [`DRIVEN_MIN_AGE`].
    pub driven: bool,
}

/// What the tracker reports after looking at the processes.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackerUpdate {
    /// A sub-agent process appeared. `merged`: it is the one a command already announced (same id).
    Started { id: String, agent: ProcAgent, merged: bool },
    /// A sub-agent process (or a background command never seen as a process) ended.
    Ended { id: String, source: SubagentSource },
}

#[derive(Debug)]
struct Tracked {
    id: String,
    source: SubagentSource,
    key: Option<&'static str>,
    pid: Option<u32>,
    background: bool,
    /// When the launching tool call returned (a background command keeps running after it).
    returned_at: Option<Instant>,
    /// When a foreground command's process disappeared from the process tree (grace before forcing end).
    gone_at: Option<Instant>,
}

/// A background command whose process never showed up is considered over after this long.
const UNSEEN_BACKGROUND_TTL: Duration = Duration::from_secs(15);
/// Grace period after a foreground command's sub-agent process exits before ending it if the tool hasn't returned.
const FOREGROUND_GONE_TTL: Duration = Duration::from_secs(6);

/// A protocol-driven process nobody announced is a sub-agent only after this long: probes last a few seconds.
const DRIVEN_MIN_AGE: Duration = Duration::from_secs(45);

/// Sub-agents of one session, from commands, processes and native tasks (one entry each).
#[derive(Debug, Default)]
pub struct SubagentTracker {
    entries: Vec<Tracked>,
    /// Protocol-driven processes not listed (yet): pid → first seen.
    undecided: HashMap<u32, Instant>,
}

impl SubagentTracker {
    pub fn command_started(&mut self, id: &str, key: &'static str, background: bool) {
        self.entries.push(Tracked {
            id: id.to_string(),
            source: SubagentSource::Command,
            key: Some(key),
            pid: None,
            background,
            returned_at: None,
            gone_at: None,
        });
    }

    /// Track a native sub-agent launched by an agent tool (`Agent` / `Task`).
    pub fn task_started(&mut self, id: &str, background: bool) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            entry.background = background;
            return;
        }
        self.entries.push(Tracked {
            id: id.to_string(),
            source: SubagentSource::Task,
            key: None,
            pid: None,
            background,
            returned_at: None,
            gone_at: None,
        });
    }

    /// Record a status update for a native (`Task`) sub-agent so turn-end / stop cleanup knows what is still running.
    pub fn task_update(&mut self, id: &str, status: SubagentStatus) {
        if status == SubagentStatus::Running {
            if !self.entries.iter().any(|e| e.id == id) {
                self.entries.push(Tracked {
                    id: id.to_string(),
                    source: SubagentSource::Task,
                    key: None,
                    pid: None,
                    background: true,
                    returned_at: None,
                    gone_at: None,
                });
            }
        } else {
            self.entries.retain(|e| e.id != id);
        }
    }

    /// The launching tool call of a foreground native task returned. Returns `true` if one was still running.
    pub fn task_returned(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| !(e.id == id && e.source == SubagentSource::Task && !e.background));
        self.entries.len() < before
    }

    pub fn is_tracked(&self, id: &str) -> bool {
        self.entries.iter().any(|e| e.id == id)
    }

    pub fn is_tracked_command(&self, id: &str) -> bool {
        self.entries.iter().any(|e| e.id == id && e.source == SubagentSource::Command)
    }

    /// The launching tool call returned. `true`: the sub-agent is over (foreground command); `false`: a
    /// background command, still running until its process ends.
    pub fn command_returned(&mut self, id: &str, now: Instant) -> bool {
        let Some(index) = self.entries.iter().position(|e| e.id == id && e.source == SubagentSource::Command) else {
            return true;
        };
        if self.entries[index].background {
            self.entries[index].returned_at = Some(now);
            return false;
        }
        self.entries.remove(index);
        true
    }

    /// Drain every still-running sub-agent (called when the parent turn ends or the chat stops / exits).
    pub fn finish_all(&mut self) -> Vec<(String, SubagentSource)> {
        self.entries.drain(..).map(|e| (e.id, e.source)).collect()
    }

    /// Compares with the agent processes now running under the session.
    pub fn processes(&mut self, seen: &[ProcAgent], now: Instant) -> Vec<TrackerUpdate> {
        let mut updates = Vec::new();
        self.undecided.retain(|pid, _| seen.iter().any(|a| a.pid == *pid));
        for agent in seen {
            if let Some(entry) = self.entries.iter_mut().find(|e| e.pid == Some(agent.pid)) {
                entry.gone_at = None;
                continue;
            }
            if let Some(entry) = self
                .entries
                .iter_mut()
                .find(|e| e.source != SubagentSource::Task && e.pid.is_none() && e.key == Some(agent.key))
            {
                entry.pid = Some(agent.pid);
                entry.gone_at = None;
                updates.push(TrackerUpdate::Started { id: entry.id.clone(), agent: agent.clone(), merged: true });
            } else {
                if agent.driven {
                    let since = *self.undecided.entry(agent.pid).or_insert(now);
                    if now.duration_since(since) < DRIVEN_MIN_AGE {
                        continue;
                    }
                }
                let id = format!("proc:{}", agent.pid);
                self.entries.push(Tracked {
                    id: id.clone(),
                    source: SubagentSource::Process,
                    key: Some(agent.key),
                    pid: Some(agent.pid),
                    background: true,
                    returned_at: None,
                    gone_at: None,
                });
                updates.push(TrackerUpdate::Started { id, agent: agent.clone(), merged: false });
            }
        }
        self.entries.retain_mut(|e| {
            if e.source == SubagentSource::Task {
                return true;
            }
            let ended = match e.pid {
                Some(pid) => {
                    if seen.iter().any(|a| a.pid == pid) {
                        e.gone_at = None;
                        false
                    } else if e.background {
                        true
                    } else {
                        // A foreground command's process may end just before its tool call returns: give the tool
                        // call a short grace period, then end it anyway if the shell keeps running something else.
                        let since = *e.gone_at.get_or_insert(now);
                        now.duration_since(since) >= FOREGROUND_GONE_TTL
                    }
                }
                None => e.returned_at.is_some_and(|t| now.duration_since(t) >= UNSEEN_BACKGROUND_TTL),
            };
            if ended {
                updates.push(TrackerUpdate::Ended { id: e.id.clone(), source: e.source });
            }
            !ended
        });
        updates
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(command: &str) -> Option<&'static str> {
        detect_cli(command).map(|d| d.key)
    }

    #[test]
    fn recognises_agent_cli_commands() {
        assert_eq!(key("scripts/neon-bridge.sh -d . -f brief.md"), Some("antigravity"));
        assert_eq!(key("bash scripts/neon-bridge.sh -d . \"polish the dock\""), Some("antigravity"));
        assert_eq!(key("cd /repo && codex exec --json \"fix the tests\""), Some("codex"));
        assert_eq!(key("npx -y @google/gemini-cli -p \"summarize this\""), Some("gemini"));
        assert_eq!(key("npx @openai/codex exec \"fix the tests\""), Some("codex"));
        assert_eq!(key("AGY_BIN=agy agy -p \"\" --output-format stream-json < prompt.txt"), Some("antigravity"));
        assert_eq!(key("claude -p 'review the diff' --output-format json"), Some("claude"));
        assert_eq!(key("C:\\Users\\me\\.local\\bin\\agy.exe --model gemini \"x y\""), Some("antigravity"));
        assert_eq!(key("cat prompt.md | gemini --yolo"), Some("gemini"));
        assert_eq!(key("cd x && NEON_SCOPE=full bash scripts/neon-bridge.sh -f b.md > out 2>&1"), Some("antigravity"));
        assert_eq!(key("timeout 60 agy -p \"hello world\""), Some("antigravity"));
        assert_eq!(key("timeout -k 5 120 codex exec \"fix tests\""), Some("codex"));
        assert_eq!(key("nohup env -u FOO NEON_SCOPE=full bash scripts/neon-bridge.sh -f b.md &"), Some("antigravity"));
        assert_eq!(key("bash -c 'NEON_SCOPE=full bash scripts/neon-bridge.sh -f b.md'"), Some("antigravity"));
        assert_eq!(key("sh -lc \"cd /repo && codex exec 'review diff'\""), Some("codex"));
        assert_eq!(key("cat <<'EOF' > f.md && agy -p \"real\"\nnot executed\nEOF"), Some("antigravity"));
        let d = detect_cli("codex exec \"refactor the parser\"").unwrap();
        assert_eq!(d.prompt.as_deref(), Some("refactor the parser"));
    }

    #[test]
    fn ignores_mentions_and_utilities() {
        for cmd in [
            "cat claude.md",
            "grep -rn codex src/",
            "claude --version",
            r"C:\Users\me\AppData\Local\agy\bin\agy.exe --version",
            "agy changelog",
            "codex login status",
            "agy mcp add neuron",
            "gemini --help",
            "claude",
            "which agy",
            "command -v agy",
            "bash -n scripts/neon-bridge.sh",
            "echo \"run codex exec later\"",
            "echo \"use codex exec\"",
            "git commit -m \"gemini support\"",
            "# agy -p \"commented out\"",
            "echo ok # codex exec \"commented out\"",
            "sh -c 'echo \"use codex exec\"'",
            "python - <<'EOF'\np='scripts/neon-bridge.sh'\ns=open(p,encoding='utf-8').read()\nprint(len(s))\nEOF",
            "cat > f.md <<'EOF'\nrun agy -p x\nEOF",
            "cat <<\"END\"\ncodex exec \"not run\"\nEND",
            "cat <<-EOF\n\tagy -p \"indented heredoc\"\n\tEOF",
            "p='scripts/neon-bridge.sh' && echo \"$p\"",
            // Antigravity / Claude slash utility commands (including with flags before `--print`).
            "agy --print /help --output-format json; Write-Output \"---\"; agy --version",
            "agy models --output-format json; Write-Output \"---\"; agy --print /model --output-format json",
            "git show --stat d8da16b; Write-Output \"---\"; agy models --help; Write-Output \"---\"; agy --print /context --output-format json; Write-Output \"---\"; agy --print /status --output-format json",
            "agy --conversation 7d472600-5676-440c-8ed3-eafa6655f639 --print /context --output-format json",
            "agy --effort max --print /model --output-format json 2>&1; Write-Output \"---\"; agy --effort low --print /model --output-format json 2>&1",
            "agy --model gemini-4-neon-high --effort high --print /model --output-format json",
            "agy --print /models --output-format json",
            "agy --print /quota --output-format json",
            "agy --print=/help --output-format=json",
            "agy --print \"/plugin list\" --output-format json",
            "claude -p /status",
            "claude --model sonnet -p /context",
            "claude --model sonnet --help",
            "codex exec --help",
            "codex -m gpt-5.4 login status",
        ] {
            assert_eq!(key(cmd), None, "{cmd}");
        }
        // Still recognise real prompts that merely mention slash commands or flags.
        assert_eq!(
            key("agy --model gemini-4-neon-high --effort high -p \"inspect /model output\""),
            Some("antigravity")
        );
        assert_eq!(key("claude -p \"explain --help and --version flags\""), Some("claude"));
        assert_eq!(key("agy --print /model --output-format json; agy -p \"fix parser bug\""), Some("antigravity"));
    }

    /// A CLI fed through stdin: a probe (seen in real chats) is not a sub-agent, a user message is.
    #[test]
    fn protocol_probes_are_not_subagents() {
        let init = r#"'{"type":"control_request","request_id":"init-1","request":{"subtype":"initialize"}}'"#;
        let flags = "-p --input-format stream-json --output-format stream-json --verbose --safe-mode";
        assert_eq!(key(&format!("{init} | claude {flags} --strict-mcp-config")), None);
        assert_eq!(key(&format!("$sw = 1\n$out = {init} | claude {flags} '--mcp-config={{}}'\n$sw.Stop()")), None);
        assert_eq!(key("claude -p --input-format=stream-json < init.jsonl"), None);
        assert_eq!(key("agy acp --stdio"), None);
        let user = r#"'{"type": "user", "message": {"role":"user","content":"fix it"}}'"#;
        assert_eq!(key(&format!("echo {user} | claude {flags}")), Some("claude"));
        // A probe does not hide the agent started after it.
        assert_eq!(key(&format!("{init} | claude {flags}; codex exec \"fix tests\"")), Some("codex"));
    }

    #[test]
    fn driven_processes_are_listed_only_when_they_last() {
        let t0 = Instant::now();
        let driven = |pid| ProcAgent { driven: true, ..proc(pid, "claude") };
        let mut tracker = SubagentTracker::default();
        // A probe: gone before the delay, never reported.
        assert!(tracker.processes(&[driven(1)], t0).is_empty());
        assert!(tracker.processes(&[], t0 + Duration::from_secs(4)).is_empty());
        // The same pid later starts a new delay.
        assert!(tracker.processes(&[driven(1)], t0 + DRIVEN_MIN_AGE).is_empty());
        // Still there after the delay: an agent at work, reported once, then ended.
        let up = tracker.processes(&[driven(1)], t0 + DRIVEN_MIN_AGE * 2);
        assert!(matches!(&up[..], [TrackerUpdate::Started { id, merged: false, .. }] if id == "proc:1"));
        assert!(tracker.processes(&[driven(1)], t0 + DRIVEN_MIN_AGE * 2).is_empty());
        assert_eq!(tracker.processes(&[], t0 + DRIVEN_MIN_AGE * 2).len(), 1);
        // Announced by a command: merged at once.
        tracker.command_started("call", "claude", false);
        let up = tracker.processes(&[driven(2)], t0);
        assert!(matches!(&up[..], [TrackerUpdate::Started { merged: true, .. }]));
        // A command line not readable yet is undecided too.
        assert!(is_protocol_driven::<&str>(&[]));
        assert!(!is_protocol_driven(&["-p", "fix it", "--output-format", "stream-json"]));
    }

    #[test]
    fn package_paths() {
        assert_eq!(program_key("C:\\nvm\\node_modules\\@google\\gemini-cli\\dist\\index.js"), Some("gemini"));
        assert_eq!(program_key("/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js"), Some("claude"));
        assert_eq!(program_key("/usr/bin/node"), None);
        assert_eq!(program_key("codex-linux-sandbox"), None);
    }

    #[test]
    fn output_tail_keeps_the_end_without_escape_codes() {
        let out = "\u{1b}[32mok\u{1b}[0m\r\n\nline 2\nline 3\n\u{1b}]0;title\u{7}line 4\n";
        assert_eq!(output_tail(out, 2), "line 3\nline 4");
        assert_eq!(output_tail(out, 10), "ok\nline 2\nline 3\nline 4");
    }

    fn proc(pid: u32, key: &'static str) -> ProcAgent {
        ProcAgent { pid, key, command: format!("{key} …"), driven: false }
    }

    #[test]
    fn tracker_merges_commands_and_processes() {
        let t0 = Instant::now();
        let mut tracker = SubagentTracker::default();
        // Foreground `codex exec`: command first, then its process, then the call returns.
        tracker.command_started("call-1", "codex", false);
        let up = tracker.processes(&[proc(10, "codex")], t0);
        assert_eq!(up, vec![TrackerUpdate::Started { id: "call-1".into(), agent: proc(10, "codex"), merged: true }]);
        assert!(tracker.processes(&[proc(10, "codex")], t0).is_empty());
        // Its process ended just before the call returned: no « ended » from the processes.
        assert!(tracker.processes(&[], t0).is_empty());
        assert!(tracker.command_returned("call-1", t0));
        assert!(!tracker.is_tracked("call-1"));

        // An agy started by a script nobody announced.
        let up = tracker.processes(&[proc(20, "antigravity")], t0);
        assert!(matches!(&up[..], [TrackerUpdate::Started { id, merged: false, .. }] if id == "proc:20"));
        assert_eq!(
            tracker.processes(&[], t0),
            vec![TrackerUpdate::Ended { id: "proc:20".into(), source: SubagentSource::Process }]
        );

        // Background command: stays running after its call returned, ends with its process.
        tracker.command_started("call-2", "gemini", true);
        assert!(!tracker.command_returned("call-2", t0));
        tracker.processes(&[proc(30, "gemini")], t0);
        assert_eq!(
            tracker.processes(&[], t0),
            vec![TrackerUpdate::Ended { id: "call-2".into(), source: SubagentSource::Command }]
        );

        // Background command never seen as a process: ended after the grace period.
        tracker.command_started("call-3", "claude", true);
        tracker.command_returned("call-3", t0);
        assert!(tracker.processes(&[], t0).is_empty());
        let later = t0 + UNSEEN_BACKGROUND_TTL;
        assert_eq!(
            tracker.processes(&[], later),
            vec![TrackerUpdate::Ended { id: "call-3".into(), source: SubagentSource::Command }]
        );
    }

    #[test]
    fn tracker_ends_stale_foreground_process_and_finishes_all_on_turn_end() {
        let t0 = Instant::now();
        let mut tracker = SubagentTracker::default();

        // Foreground command whose sub-agent process exits while the shell keeps running: ends after grace.
        tracker.command_started("fg-1", "codex", false);
        tracker.processes(&[proc(40, "codex")], t0);
        assert!(tracker.processes(&[], t0).is_empty());
        assert_eq!(
            tracker.processes(&[], t0 + FOREGROUND_GONE_TTL),
            vec![TrackerUpdate::Ended { id: "fg-1".into(), source: SubagentSource::Command }]
        );
        assert!(!tracker.is_tracked("fg-1"));

        // Native tasks: foreground ends on tool return; background stays until task_update or finish_all.
        tracker.task_started("task-fg", false);
        tracker.task_started("task-bg", true);
        tracker.task_update("agy:1:0", SubagentStatus::Running);
        // Process ticks never prematurely end native tasks.
        assert!(tracker.processes(&[], t0 + UNSEEN_BACKGROUND_TTL).is_empty());
        tracker.task_returned("task-fg");
        assert!(!tracker.is_tracked("task-fg"));
        assert!(tracker.is_tracked("task-bg"));
        tracker.task_returned("task-bg");
        assert!(tracker.is_tracked("task-bg"));

        // Also a running command and process sub-agent still active when the turn ends / chat stops.
        tracker.command_started("cmd-1", "gemini", true);
        tracker.processes(&[proc(50, "antigravity")], t0);
        let ended = tracker.finish_all();
        assert_eq!(
            ended,
            vec![
                ("task-bg".into(), SubagentSource::Task),
                ("agy:1:0".into(), SubagentSource::Task),
                ("cmd-1".into(), SubagentSource::Command),
                ("proc:50".into(), SubagentSource::Process),
            ]
        );
        assert!(tracker.finish_all().is_empty());
    }

    #[test]
    fn detect_cli_extracts_model_flag() {
        let a = detect_cli("claude -p --model claude-haiku-4-5 \"audit tests\"").unwrap();
        assert_eq!(a.model.as_deref(), Some("claude-haiku-4-5"));
        let b = detect_cli("codex exec -m gpt-5.4 \"check code\"").unwrap();
        assert_eq!(b.model.as_deref(), Some("gpt-5.4"));
        let c = detect_cli("agy --model=gemini-4-neon-high -p \"inspect repo\"").unwrap();
        assert_eq!(c.model.as_deref(), Some("gemini-4-neon-high"));
        let d = detect_cli("codex exec \"no model flag\"").unwrap();
        assert_eq!(d.model, None);
    }
}
