//! Codex adapter: `codex exec --json` runs ONE process per turn; later turns use
//! `codex exec … resume <thread_id> -- <prompt>`. Codex never asks for approvals in exec mode: the sandbox
//! decides (manual/edits/auto → workspace-write, plan → read-only, bypass → no sandbox).
//! The session task below hides that from the registry: it looks like any other long-lived session.

pub mod limits;
pub mod parser;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::agents::events::{AgentKind, TokenUsage};
use crate::agents::process::{PROJECT_DIR_ENV, THREAD_ID_ENV, command, spawn_error, spawn_tail};
use crate::agents::{AdapterEvent, AgentAdapter, SessionCommand, SessionHandle, SessionSpec, kill_process_tree};
use crate::error::{AppError, AppResult};

use parser::CodexParser;

/// Reasoning levels Codex models may accept (`model_reasoning_effort`).
pub const EFFORT_LEVELS: &[&str] = &["minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

pub struct CodexAdapter {
    pub binary: String,
}

impl Default for CodexAdapter {
    fn default() -> Self {
        Self { binary: std::env::var("NEURON_CODEX_BIN").unwrap_or_else(|_| "codex".into()) }
    }
}

/// Encodes `s` as a valid TOML string: literal (`'…'`) when safe (keeps Windows backslashes readable),
/// basic (`"…"`) with full escaping when `s` contains apostrophes or control characters.
fn toml_str(s: &str) -> String {
    if !s.contains('\'') && !s.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
        return format!("'{s}'");
    }
    let mut out = String::with_capacity(s.len() + 4);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\x7f' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Arguments for one turn.
pub fn turn_args(spec: &SessionSpec, thread: Option<&str>, turn: &crate::agents::UserTurn) -> Vec<String> {
    let mut args: Vec<String> = ["exec", "--json", "--skip-git-repo-check"].iter().map(|s| s.to_string()).collect();
    if spec.remote_mcp.is_some() {
        // Cross-device workspace: keep the AI host strictly read-only so Codex never modifies local files.
        args.extend(["--sandbox".into(), "read-only".into()]);
    } else {
        match spec.permission_mode.as_str() {
            "plan" => args.extend(["--sandbox".into(), "read-only".into()]),
            "bypassPermissions" => args.push("--dangerously-bypass-approvals-and-sandbox".into()),
            _ => args.extend(["--sandbox".into(), "workspace-write".into()]),
        }
    }
    if let Some(model) = spec.model.as_deref().filter(|m| !m.trim().is_empty()) {
        args.extend(["-m".into(), model.trim().into()]);
    }
    if let Some(effort) = spec.effort.as_deref().filter(|e| EFFORT_LEVELS.contains(e)) {
        args.extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
    }
    if let Some(mcp) = &spec.mcp {
        use crate::memory::mcp::SERVER_NAME;
        let list = mcp.args.iter().map(|a| toml_str(a)).collect::<Vec<_>>().join(",");
        args.extend([
            "-c".into(),
            format!("mcp_servers.{SERVER_NAME}.command={}", toml_str(&mcp.command.display().to_string())),
        ]);
        args.extend(["-c".into(), format!("mcp_servers.{SERVER_NAME}.args=[{list}]")]);
        args.extend(["-c".into(), format!("mcp_servers.{SERVER_NAME}.default_tools_approval_mode='approve'")]);
        args.extend(["-c".into(), format!("mcp_servers.{SERVER_NAME}.tool_timeout_sec=660")]);
        if let Some(tok) = spec.mcp_token.as_deref() {
            args.extend([
                "-c".into(),
                format!("mcp_servers.{SERVER_NAME}.env.{}={}", crate::control::MCP_TOKEN_ENV, toml_str(tok)),
            ]);
        }
    }
    if let Some(remote_mcp) = &spec.remote_mcp {
        use crate::remote::mcp::{READ_ONLY_TOOLS, SERVER_NAME};
        let list = remote_mcp.args.iter().map(|a| toml_str(a)).collect::<Vec<_>>().join(",");
        args.extend([
            "-c".into(),
            format!("mcp_servers.{SERVER_NAME}.command={}", toml_str(&remote_mcp.command.display().to_string())),
        ]);
        args.extend(["-c".into(), format!("mcp_servers.{SERVER_NAME}.args=[{list}]")]);
        args.extend(["-c".into(), format!("mcp_servers.{SERVER_NAME}.tool_timeout_sec=360")]);
        if let Some(tok) = spec.mcp_token.as_deref() {
            args.extend([
                "-c".into(),
                format!("mcp_servers.{SERVER_NAME}.env.{}={}", crate::control::MCP_TOKEN_ENV, toml_str(tok)),
            ]);
        }
        // `codex exec` runs non-interactively with approval_policy=never: pre-approve remote workspace tools
        // (read-only tools only when in Plan mode; the target device enforces read-only as well).
        if spec.permission_mode == "plan" {
            for tool in READ_ONLY_TOOLS {
                args.extend(["-c".into(), format!("mcp_servers.{SERVER_NAME}.tools.{tool}.approval_mode='approve'")]);
            }
        } else {
            args.extend(["-c".into(), format!("mcp_servers.{SERVER_NAME}.default_tools_approval_mode='approve'")]);
        }
    }
    // `--image=<path>`: the `=` form, because `-i` takes several values and would swallow the prompt.
    args.extend(turn.attachments.iter().filter(|a| a.is_image).map(|a| format!("--image={}", a.path)));
    if let Some(thread) = thread.filter(|t| !t.is_empty()) {
        args.extend(["resume".into(), thread.into()]);
    }
    // Pass `-` so Codex reads the prompt from stdin: avoids Windows's 32 KiB CreateProcessW argv limit on
    // large context prompts and keeps prompt contents out of the OS process command line.
    args.push("-".into());
    args
}

/// `/review [instructions]` → `codex exec review` (uncommitted changes, or the given instructions via stdin `-`).
pub fn review_args(spec: &SessionSpec, has_instructions: bool) -> Vec<String> {
    let mut args: Vec<String> = ["exec", "review", "--json"].iter().map(|s| s.to_string()).collect();
    if let Some(model) = spec.model.as_deref().filter(|m| !m.trim().is_empty()) {
        args.extend(["-m".into(), model.trim().into()]);
    }
    if let Some(effort) = spec.effort.as_deref().filter(|e| EFFORT_LEVELS.contains(e)) {
        args.extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
    }
    if has_instructions {
        args.push("-".into());
    } else {
        args.push("--uncommitted".into());
    }
    args
}

impl AgentAdapter for CodexAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Codex
    }

    fn start(&self, spec: &SessionSpec) -> AppResult<SessionHandle> {
        if !spec.cwd.is_dir() {
            return Err(AppError::Invalid(crate::tr!(
                "dossier de travail introuvable : {}",
                "working folder not found: {}",
                spec.cwd.display()
            )));
        }
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<SessionCommand>();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel::<AdapterEvent>();
        let binary = self.binary.clone();
        let spec = spec.clone();
        let turn_pid = crate::agents::TurnPid::default();
        tauri::async_runtime::spawn(session_loop(binary, spec, cmd_rx, ev_tx, std::sync::Arc::clone(&turn_pid)));
        Ok(SessionHandle { commands: cmd_tx, events: ev_rx, pid: None, turn_pid: Some(turn_pid) })
    }
}

/// Runs turns one after another; prompts sent during a turn are queued.
async fn session_loop(
    binary: String,
    spec: SessionSpec,
    mut commands: mpsc::UnboundedReceiver<SessionCommand>,
    events: mpsc::UnboundedSender<AdapterEvent>,
    turn_pid: crate::agents::TurnPid,
) {
    let mut thread = spec.resume.clone();
    let mut queue: VecDeque<crate::agents::UserTurn> = VecDeque::new();
    let cwd: PathBuf = spec.cwd.clone();

    'session: loop {
        let prompt = match queue.pop_front() {
            Some(p) => p,
            None => match commands.recv().await {
                Some(SessionCommand::Prompt(p)) => p,
                Some(SessionCommand::Shutdown) | None => break,
                Some(_) => continue,
            },
        };

        // Slash commands: `/review` is its own Codex command; `/<skill>` becomes an explicit instruction.
        let (args, stdin_prompt, is_review) = match crate::agents::slash::codex_rewrite(&cwd, &prompt.text) {
            Some(crate::agents::slash::CodexSlash::Review(instructions)) => {
                (review_args(&spec, instructions.is_some()), instructions, true)
            }
            Some(crate::agents::slash::CodexSlash::Prompt(text)) => {
                let turn = crate::agents::UserTurn { text, attachments: prompt.attachments.clone() };
                let body = turn.text_with_note(|a| a.is_image);
                (turn_args(&spec, thread.as_deref(), &turn), Some(body), false)
            }
            None => {
                let body = prompt.text_with_note(|a| a.is_image);
                (turn_args(&spec, thread.as_deref(), &prompt), Some(body), false)
            }
        };
        let mut cmd = command(&binary, &args, &cwd);
        cmd.env(THREAD_ID_ENV, &spec.thread_id);
        if let Some(dir) = spec.project_dir.as_deref() {
            cmd.env(PROJECT_DIR_ENV, dir);
        }
        let mut child = match cmd
            .stdin(if stdin_prompt.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(err) => {
                let _ = events.send(AdapterEvent::TurnComplete {
                    usage: TokenUsage::default(),
                    duration_ms: None,
                    error: Some(spawn_error(&binary, err).to_string()),
                });
                continue;
            }
        };
        let pid = child.id();
        turn_pid.store(pid.unwrap_or(0), std::sync::atomic::Ordering::Release);
        if let (Some(mut stdin), Some(body)) = (child.stdin.take(), stdin_prompt) {
            tauri::async_runtime::spawn(async move {
                let _ = stdin.write_all(body.as_bytes()).await;
                let _ = stdin.shutdown().await;
            });
        }
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else { continue };
        let tail = spawn_tail(stderr);
        let mut lines = BufReader::new(stdout).lines();
        let mut parser = CodexParser::new(uuid::Uuid::new_v4().simple().to_string());
        let started = std::time::Instant::now();
        let mut completed = false;
        let mut shutdown = false;

        loop {
            tokio::select! {
                line = lines.next_line() => match line {
                    Ok(Some(line)) => {
                        for event in parser.feed(&line) {
                            match &event {
                                // A review runs in its own Codex thread: the conversation keeps resuming the chat's.
                                AdapterEvent::SessionInit { .. } if is_review => continue,
                                AdapterEvent::SessionInit { session_ref, .. } => thread = Some(session_ref.clone()),
                                AdapterEvent::Warning(w) => {
                                    tracing::debug!(thread = %spec.thread_id, "codex: {w}");
                                    continue;
                                }
                                AdapterEvent::TurnComplete { .. } => completed = true,
                                _ => {}
                            }
                            let event = match event {
                                AdapterEvent::TurnComplete { usage, error, .. } => AdapterEvent::TurnComplete {
                                    usage,
                                    error,
                                    duration_ms: Some(i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)),
                                },
                                other => other,
                            };
                            let _ = events.send(event);
                        }
                    }
                    _ => break,
                },
                command = commands.recv() => match command {
                    Some(SessionCommand::Prompt(p)) => queue.push_back(p),
                    Some(SessionCommand::Interrupt) => {
                        queue.clear();
                        if let Some(pid) = pid {
                            let _ = tokio::task::spawn_blocking(move || kill_process_tree(pid)).await;
                        }
                        break;
                    }
                    Some(SessionCommand::Shutdown) | None => {
                        shutdown = true;
                        if let Some(pid) = pid {
                            let _ = tokio::task::spawn_blocking(move || kill_process_tree(pid)).await;
                        }
                        break;
                    }
                    Some(SessionCommand::Permission(_) | SessionCommand::SetMode(_) | SessionCommand::SetConfig { .. } | SessionCommand::SideQuestion { .. }) => {}
                },
            }
        }

        let code = tokio::time::timeout(std::time::Duration::from_secs(3), child.wait())
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|s| s.code());
        turn_pid.store(0, std::sync::atomic::Ordering::Release);
        if !completed && !shutdown {
            let stderr_tail = tokio::time::timeout(std::time::Duration::from_secs(1), tail)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            let detail = stderr_tail.lines().rev().find(|l| !l.trim().is_empty()).map(str::trim).unwrap_or("");
            let _ = events.send(AdapterEvent::TurnComplete {
                usage: TokenUsage::default(),
                duration_ms: Some(i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)),
                error: Some(if detail.is_empty() {
                    crate::tr!(
                        "Codex s'est arrêté (code {}).",
                        "Codex stopped (code {}).",
                        code.map_or("?".into(), |c| c.to_string())
                    )
                } else {
                    format!("Codex : {detail}")
                }),
            });
        }
        // Subscription windows & context usage: Codex writes them in its session file, not in the JSON stream.
        if !shutdown {
            if let Some(id) = thread.clone() {
                if let Ok(snapshot) = tokio::task::spawn_blocking(move || limits::read_thread_snapshot(&id)).await {
                    if let Some(windows) = snapshot.limits {
                        let _ = events.send(AdapterEvent::RateLimits(windows));
                    }
                    if let Some(ctx) = snapshot.context {
                        let _ = events.send(AdapterEvent::ContextUsage {
                            used_tokens: ctx.used_tokens,
                            window_tokens: ctx.window_tokens,
                        });
                    }
                }
            }
        }
        if shutdown {
            break 'session;
        }
    }
    let _ = events.send(AdapterEvent::Exited { code: Some(0), stderr_tail: String::new() });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(mode: &str) -> SessionSpec {
        SessionSpec {
            thread_id: "t".into(),
            cwd: PathBuf::from("."),
            model: Some("gpt-6-luna".into()),
            effort: Some("high".into()),
            permission_mode: mode.into(),
            resume: None,
            append_system_prompt: None,
            mcp: None,
            remote_mcp: None,
            mcp_token: None,
            project_dir: None,
            attachments_dir: None,
            generic: None,
            claude_default_tools: Vec::new(),
        }
    }

    #[test]
    fn turn_args_first_and_resumed() {
        let first = turn_args(&spec("manual"), None, &"-hello".into()).join(" ");
        assert_eq!(
            first,
            "exec --json --skip-git-repo-check --sandbox workspace-write -m gpt-6-luna -c model_reasoning_effort=\"high\" -"
        );
        let resumed = turn_args(&spec("plan"), Some("th-1"), &"suite".into()).join(" ");
        assert!(resumed.contains("--sandbox read-only"));
        assert!(resumed.ends_with("resume th-1 -"));
        let bypass = turn_args(&spec("bypassPermissions"), None, &"x".into()).join(" ");
        let review = review_args(&spec("manual"), false).join(" ");
        assert!(review.starts_with("exec review --json") && review.ends_with("--uncommitted"));
        assert!(review_args(&spec("manual"), true).join(" ").ends_with(" -"));
        let img = crate::attachments::Attachment {
            id: "1".into(),
            name: "a.png".into(),
            path: "C:/n/a.png".into(),
            mime: "image/png".into(),
            size: 3,
            is_image: true,
        };
        let doc = crate::attachments::Attachment {
            name: "b.pdf".into(),
            path: "C:/n/b.pdf".into(),
            is_image: false,
            ..img.clone()
        };
        let turn = crate::agents::UserTurn { text: "regarde".into(), attachments: vec![img, doc] };
        let with = turn_args(&spec("manual"), None, &turn);
        assert!(with.contains(&"--image=C:/n/a.png".to_string()));
        assert_eq!(with.last().map(String::as_str), Some("-"));
        let prompt = turn.text_with_note(|a| a.is_image);
        assert!(prompt.starts_with("regarde") && prompt.contains("C:/n/b.pdf") && !prompt.contains("a.png"));
        assert!(bypass.contains("--dangerously-bypass-approvals-and-sandbox") && !bypass.contains("--sandbox"));

        let mut remote = spec("bypassPermissions");
        remote.remote_mcp = Some(crate::remote::mcp::RemoteMcpLaunch::new(
            PathBuf::from("neuron"),
            std::path::Path::new("/data"),
            "th-2",
        ));
        let remote_args = turn_args(&remote, None, &"hello".into()).join(" ");
        assert!(remote_args.contains("--sandbox read-only"));
        assert!(!remote_args.contains("--dangerously-bypass-approvals-and-sandbox"));
        assert!(remote_args.contains("mcp_servers.neuron_remote.command="));
        assert!(remote_args.contains("mcp_servers.neuron_remote.tool_timeout_sec=360"));
        assert!(remote_args.contains("mcp_servers.neuron_remote.default_tools_approval_mode='approve'"));
        assert_eq!(toml_str(r"C:\Users\O'Connor\neuron.exe"), "\"C:\\\\Users\\\\O'Connor\\\\neuron.exe\"");

        let mut remote_plan = spec("plan");
        remote_plan.remote_mcp = remote.remote_mcp.clone();
        let plan_args = turn_args(&remote_plan, None, &"hello".into()).join(" ");
        assert!(plan_args.contains("mcp_servers.neuron_remote.tools.remote_read.approval_mode='approve'"));
        assert!(!plan_args.contains("mcp_servers.neuron_remote.default_tools_approval_mode='approve'"));

        let mut with_mcp = spec("manual");
        let paths = crate::memory::MemoryPaths { db_path: PathBuf::from("a.db"), file_path: PathBuf::from("m.md") };
        with_mcp.mcp = Some(crate::memory::mcp::McpLaunch::new(PathBuf::from("neuron"), &paths, "codex", None, None));
        with_mcp.mcp_token = Some("codex-tok-9".into());
        let mcp_args = turn_args(&with_mcp, None, &"hello".into()).join(" ");
        assert!(mcp_args.contains("mcp_servers.neuron.tool_timeout_sec=660"));
        assert!(mcp_args.contains(&format!("mcp_servers.neuron.env.{}='codex-tok-9'", crate::control::MCP_TOKEN_ENV)));
    }
}
