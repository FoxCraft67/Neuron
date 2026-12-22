//! Async ACP (Agent Client Protocol) JSON-RPC 2.0 session driver for `agy acp --stdio`.
//!
//! Owns one `agy acp --stdio` child process per thread, handles the `initialize` → `session/new|resume`
//! handshake, version check, live `session/set_mode` / `session/set_config_option`, interactive
//! `session/request_permission` routing, `session/cancel` interrupts, and `session/close` shutdown.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::mpsc;

use crate::agents::antigravity::parser::{
    AcpParser, concrete_model_from_config_options, format_rpc_error, normalize_mcp_tool,
};
use crate::agents::antigravity::{
    MIN_ACP_VERSION, acp_args, acp_mode, auto_permission_decision, build_mcp_servers, build_prompt_blocks,
    build_system_prompt, check_acp_version, split_model_effort,
};
use crate::agents::events::TokenUsage;
use crate::agents::process::{THREAD_ID_ENV, command, spawn_error, spawn_tail};
use crate::agents::{
    AdapterEvent, PermissionDecision, SessionCommand, SessionHandle, SessionSpec, UserTurn, kill_process_tree,
};
use crate::error::{AppError, AppResult};

const CLOSE_GRACE: Duration = Duration::from_millis(400);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const EXIT_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
struct PendingPermission {
    rpc_id: Value,
    options: Vec<Value>,
}

enum Phase {
    Initializing { init_req_id: u64 },
    CreatingSession { sess_req_id: u64 },
    Ready { session_id: String, default_model: Option<String>, default_thought: Option<String> },
}

struct ActivePrompt {
    req_id: u64,
    started_at: Instant,
}

/// Spawn one `agy acp --stdio` process and return a [`SessionHandle`] wired to its JSON-RPC event loop.
pub fn start_session(binary: &str, spec: &SessionSpec) -> AppResult<SessionHandle> {
    if !spec.cwd.is_dir() {
        return Err(AppError::Invalid(crate::tr!(
            "dossier de travail introuvable : {}",
            "working folder not found: {}",
            spec.cwd.display()
        )));
    }

    let args = acp_args(spec);
    let mut cmd = command(binary, &args, &spec.cwd);
    cmd.env(THREAD_ID_ENV, &spec.thread_id);
    if let Some(dir) = spec.project_dir.as_deref() {
        cmd.env(crate::agents::process::PROJECT_DIR_ENV, dir);
    }

    let mut child: Child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| spawn_error(binary, err))?;
    let pid = child.id();
    let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(AppError::Other(crate::tr!("pipes du processus indisponibles", "process pipes unavailable")));
    };

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<SessionCommand>();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel::<AdapterEvent>();
    let tail_rx = spawn_tail(stderr);

    let spec = spec.clone();
    tauri::async_runtime::spawn(async move {
        run_loop(child, stdin, stdout, tail_rx, spec, cmd_rx, ev_tx).await;
    });

    Ok(SessionHandle { commands: cmd_tx, events: ev_rx, pid, turn_pid: None })
}

async fn write_json(stdin: &mut tokio::process::ChildStdin, value: &Value) -> bool {
    let line = format!("{value}\n");
    stdin.write_all(line.as_bytes()).await.is_ok() && stdin.flush().await.is_ok()
}

fn pick_option_id(options: &[Value], allow: bool) -> String {
    let preferred: &[&str] = if allow { &["allow_once", "allow"] } else { &["reject_once", "reject"] };
    for kind in preferred {
        if let Some(id) = options
            .iter()
            .find(|o| o.get("kind").and_then(Value::as_str) == Some(*kind))
            .and_then(|o| o.get("optionId").and_then(Value::as_str))
        {
            return id.to_string();
        }
    }
    let fallback_id = if allow { "allow" } else { "deny" };
    if let Some(id) = options
        .iter()
        .find(|o| o.get("optionId").and_then(Value::as_str) == Some(fallback_id))
        .and_then(|o| o.get("optionId").and_then(Value::as_str))
    {
        return id.to_string();
    }
    let fallback = if allow { options.first() } else { options.last() };
    fallback.and_then(|o| o.get("optionId").and_then(Value::as_str)).unwrap_or(fallback_id).to_string()
}

fn permission_reply(rpc_id: Value, options: &[Value], allow: bool) -> Value {
    let option_id = pick_option_id(options, allow);
    json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "result": {
            "outcome": {
                "outcome": "selected",
                "optionId": option_id,
            }
        }
    })
}

fn config_current_value(options: &[Value], id: &str) -> Option<String> {
    options
        .iter()
        .find(|o| o.get("id").and_then(Value::as_str) == Some(id))
        .and_then(|o| o.get("currentValue").and_then(Value::as_str))
        .map(str::to_string)
}

fn normalize_windows_location(path: &str) -> String {
    let bytes = path.as_bytes();
    if cfg!(windows) && bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        path[1..].to_string()
    } else {
        path.to_string()
    }
}

fn permission_description(tool_call: &Value, tool_name: &str) -> String {
    if let Some(title) = tool_call.get("title").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(rest) = title.strip_prefix("File ") {
            return format!("File {}", normalize_windows_location(rest));
        }
        if title != format!("Run {tool_name}") {
            return title.to_string();
        }
    }
    String::new()
}

/// Canonicalizes `dir` once (falling back to the raw path) for `read_file` attachment checks.
fn attachments_root(dir: Option<&Path>) -> Option<PathBuf> {
    dir.map(|d| d.canonicalize().unwrap_or_else(|_| d.to_path_buf()))
}

async fn run_loop(
    mut child: Child,
    mut stdin: tokio::process::ChildStdin,
    stdout: tokio::process::ChildStdout,
    tail_rx: tokio::sync::oneshot::Receiver<String>,
    spec: SessionSpec,
    mut cmd_rx: mpsc::UnboundedReceiver<SessionCommand>,
    ev_tx: mpsc::UnboundedSender<AdapterEvent>,
) {
    let mut lines = BufReader::new(stdout).lines();
    let mut parser = AcpParser::new(uuid::Uuid::new_v4().simple().to_string());
    let mut next_id: u64 = 1;
    let mut alloc_id = || {
        let id = next_id;
        next_id += 1;
        id
    };

    let mut desired_model = spec.model.clone();
    let mut desired_effort = spec.effort.clone();
    let mut permission_mode = spec.permission_mode.clone();
    let is_remote = spec.remote_mcp.is_some();
    let att_root = attachments_root(spec.attachments_dir.as_deref());

    let mut pending_prompts: VecDeque<UserTurn> = VecDeque::new();
    let mut active_prompt: Option<ActivePrompt> = None;
    let mut pending_perms: HashMap<String, PendingPermission> = HashMap::new();
    let mut config_req_ids: Vec<u64> = Vec::new();
    let mut shutdown_requested = false;
    let mut startup_error_emitted = false;

    // 1. Send `initialize` immediately so the handshake overlaps with prompt queueing.
    let init_req_id = alloc_id();
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": init_req_id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": { "readTextFile": false, "writeTextFile": false },
                "terminal": false,
            },
            "clientInfo": {
                "name": "Neuron",
                "version": env!("CARGO_PKG_VERSION"),
            }
        }
    });
    if !write_json(&mut stdin, &init_req).await {
        let code = child.wait().await.ok().and_then(|s| s.code());
        let stderr_tail = tail_rx.await.unwrap_or_default();
        let _ = ev_tx.send(AdapterEvent::Exited { code, stderr_tail });
        return;
    }

    let mut phase = Phase::Initializing { init_req_id };
    let handshake_deadline = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;

    'main: loop {
        let waiting_handshake = !matches!(phase, Phase::Ready { .. });
        tokio::select! {
            _ = tokio::time::sleep_until(handshake_deadline), if waiting_handshake => {
                startup_error_emitted = true;
                tracing::warn!(thread = %spec.thread_id, "agy acp handshake timed out");
                let _ = ev_tx.send(AdapterEvent::TurnComplete {
                    usage: TokenUsage::default(),
                    duration_ms: None,
                    error: Some(crate::tr!(
                        "Antigravity (`agy acp`) n'a pas répondu à l'initialisation dans le délai imparti.",
                        "Antigravity (`agy acp`) did not respond during initialization within the timeout."
                    )),
                });
                break 'main;
            }
            line = lines.next_line() => {
                let line = match line {
                    Ok(Some(l)) => l,
                    Ok(None) => break 'main,
                    Err(err) => {
                        tracing::warn!(thread = %spec.thread_id, %err, "agy acp stdout read failed");
                        break 'main;
                    }
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                    let _ = ev_tx.send(AdapterEvent::Warning(format!(
                        "ligne ACP non JSON : {}",
                        trimmed.chars().take(200).collect::<String>()
                    )));
                    continue;
                };

                let has_method = msg.get("method").and_then(Value::as_str);
                let has_id = msg.get("id").is_some();

                // Server -> client request (e.g. `session/request_permission`)
                if let (Some(method), true) = (has_method, has_id) {
                    let rpc_id = msg["id"].clone();
                    let params = msg.get("params").unwrap_or(&Value::Null);
                    if method == "session/request_permission" {
                        let tool_call = params.get("toolCall").unwrap_or(&Value::Null);
                        let raw_name = tool_call
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("outil");
                        let raw_input = tool_call
                            .get("rawInput")
                            .or_else(|| tool_call.get("args"))
                            .unwrap_or(&Value::Null);
                        let (tool_name, input) = normalize_mcp_tool(raw_name, raw_input);
                        let options = params
                            .get("options")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();

                        if let Some(allow) = auto_permission_decision(
                            is_remote,
                            &permission_mode,
                            att_root.as_deref(),
                            &tool_name,
                            &input,
                        ) {
                            let reply = permission_reply(rpc_id, &options, allow);
                            let _ = write_json(&mut stdin, &reply).await;
                        } else {
                            let mut flush_evs = Vec::new();
                            parser.flush_open_block(&mut flush_evs);
                            for ev in flush_evs {
                                if ev_tx.send(ev).is_err() {
                                    break 'main;
                                }
                            }
                            let request_id = format!("acp-perm-{}", uuid::Uuid::new_v4().simple());
                            let description = permission_description(tool_call, &tool_name);
                            let tool_use_id =
                                tool_call.get("toolCallId").and_then(Value::as_str).map(str::to_string);
                            pending_perms.insert(request_id.clone(), PendingPermission { rpc_id, options });
                            if ev_tx
                                .send(AdapterEvent::PermissionRequest {
                                    request_id,
                                    tool_name,
                                    description,
                                    input,
                                    tool_use_id,
                                })
                                .is_err()
                            {
                                break 'main;
                            }
                        }
                    } else {
                        // Unknown server -> client request: fail cleanly per JSON-RPC 2.0.
                        let reply = json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "error": { "code": -32601, "message": format!("Method not supported: {method}") }
                        });
                        let _ = write_json(&mut stdin, &reply).await;
                    }
                    continue;
                }

                // Server -> client notification (`session/update`)
                if let Some(method) = has_method {
                    if method == "session/update" {
                        if let Some(update) = msg.pointer("/params/update") {
                            for ev in parser.on_update(update) {
                                if let AdapterEvent::ModeChanged(ref mode) = ev {
                                    permission_mode = mode.clone();
                                    let (_, bypass) = acp_mode(&permission_mode, is_remote);
                                    parser.set_bypass_mode(bypass);
                                }
                                if ev_tx.send(ev).is_err() {
                                    break 'main;
                                }
                            }
                        }
                    }
                    continue;
                }

                // Response to one of our JSON-RPC requests
                let Some(resp_id) = msg.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                let result = msg.get("result");
                let error = msg.get("error");

                match &phase {
                    Phase::Initializing { init_req_id } if resp_id == *init_req_id => {
                        if let Some(err) = error {
                            startup_error_emitted = true;
                            let _ = ev_tx.send(AdapterEvent::TurnComplete {
                                usage: TokenUsage::default(),
                                duration_ms: None,
                                error: Some(format_rpc_error(err)),
                            });
                            break 'main;
                        }
                        let version = result.and_then(|r| r.pointer("/agentInfo/version")).and_then(Value::as_str);
                        if let Err(msg) = check_acp_version(version) {
                            startup_error_emitted = true;
                            let _ = ev_tx.send(AdapterEvent::TurnComplete {
                                usage: TokenUsage::default(),
                                duration_ms: None,
                                error: Some(msg),
                            });
                            break 'main;
                        }

                        // Send `session/resume` or `session/new`.
                        let sess_req_id = alloc_id();
                        let (mcp_servers, eager_servers) = build_mcp_servers(&spec);
                        let mut agy_meta = serde_json::Map::new();
                        if let Some(sys) = build_system_prompt(&spec) {
                            agy_meta.insert("systemPrompt".into(), json!({ "append": sys }));
                        }
                        if !eager_servers.is_empty() {
                            agy_meta.insert("eagerMcpServers".into(), json!(eager_servers));
                        }
                        let mut params = serde_json::Map::new();
                        params.insert("cwd".into(), json!(spec.cwd.display().to_string()));
                        params.insert("mcpServers".into(), Value::Array(mcp_servers));
                        if !agy_meta.is_empty() {
                            params.insert("_meta".into(), json!({ "antigravity": Value::Object(agy_meta) }));
                        }
                        let method = if let Some(resume_id) = spec.resume.as_deref().filter(|s| !s.is_empty()) {
                            params.insert("sessionId".into(), json!(resume_id));
                            "session/resume"
                        } else {
                            "session/new"
                        };
                        let sess_req = json!({
                            "jsonrpc": "2.0",
                            "id": sess_req_id,
                            "method": method,
                            "params": Value::Object(params),
                        });
                        if !write_json(&mut stdin, &sess_req).await {
                            break 'main;
                        }
                        phase = Phase::CreatingSession { sess_req_id };
                    }
                    Phase::CreatingSession { sess_req_id } if resp_id == *sess_req_id => {
                        if let Some(err) = error {
                            startup_error_emitted = true;
                            let _ = ev_tx.send(AdapterEvent::TurnComplete {
                                usage: TokenUsage::default(),
                                duration_ms: None,
                                error: Some(format_rpc_error(err)),
                            });
                            break 'main;
                        }
                        let Some(res) = result else {
                            startup_error_emitted = true;
                            let _ = ev_tx.send(AdapterEvent::TurnComplete {
                                usage: TokenUsage::default(),
                                duration_ms: None,
                                error: Some(crate::tr!(
                                    "Réponse ACP inattendue lors de l'ouverture de session.",
                                    "Unexpected ACP response when opening session."
                                )),
                            });
                            break 'main;
                        };
                        let Some(session_id) =
                            res.get("sessionId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
                        else {
                            startup_error_emitted = true;
                            let _ = ev_tx.send(AdapterEvent::TurnComplete {
                                usage: TokenUsage::default(),
                                duration_ms: None,
                                error: Some(crate::tr!(
                                    "Identifiant de session ACP manquant.",
                                    "Missing ACP sessionId."
                                )),
                            });
                            break 'main;
                        };

                        let cfg_opts = res.get("configOptions").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
                        let default_model = config_current_value(cfg_opts, "model");
                        let default_thought = config_current_value(cfg_opts, "thought_level");
                        let current_acp_mode = res
                            .pointer("/modes/currentModeId")
                            .and_then(Value::as_str)
                            .unwrap_or("default")
                            .to_string();
                        let reported_concrete = res
                            .pointer("/models/currentModelId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .or_else(|| concrete_model_from_config_options(cfg_opts));

                        // Re-apply model, effort, and permission mode on BOTH `session/new` and `session/resume`.
                        let (target_model, target_thought) =
                            split_model_effort(desired_model.as_deref(), desired_effort.as_deref());
                        if let Some(m) = target_model.as_deref()
                            && default_model.as_deref() != Some(m)
                        {
                            let cid = alloc_id();
                            config_req_ids.push(cid);
                            let req = json!({
                                "jsonrpc": "2.0",
                                "id": cid,
                                "method": "session/set_config_option",
                                "params": { "sessionId": session_id, "configId": "model", "value": m }
                            });
                            let _ = write_json(&mut stdin, &req).await;
                        }
                        if let Some(lvl) = target_thought.as_deref() {
                            let cid = alloc_id();
                            config_req_ids.push(cid);
                            let req = json!({
                                "jsonrpc": "2.0",
                                "id": cid,
                                "method": "session/set_config_option",
                                "params": { "sessionId": session_id, "configId": "thought_level", "value": lvl }
                            });
                            let _ = write_json(&mut stdin, &req).await;
                        }

                        let (acp_mode_id, bypass) = acp_mode(&permission_mode, is_remote);
                        parser.set_bypass_mode(bypass);
                        if acp_mode_id != current_acp_mode {
                            let cid = alloc_id();
                            config_req_ids.push(cid);
                            let req = json!({
                                "jsonrpc": "2.0",
                                "id": cid,
                                "method": "session/set_mode",
                                "params": { "sessionId": session_id, "modeId": acp_mode_id }
                            });
                            let _ = write_json(&mut stdin, &req).await;
                        }

                        let init_model = desired_model.clone().or(reported_concrete);
                        parser.set_current_model(init_model.clone());
                        if ev_tx
                            .send(AdapterEvent::SessionInit { session_ref: session_id.clone(), model: init_model })
                            .is_err()
                        {
                            break 'main;
                        }

                        phase = Phase::Ready { session_id: session_id.clone(), default_model, default_thought };

                        // Dispatch the first queued prompt immediately now that the session is ready.
                        if let Some(turn) = pending_prompts.pop_front() {
                            let pid_req = alloc_id();
                            let prompt_req = json!({
                                "jsonrpc": "2.0",
                                "id": pid_req,
                                "method": "session/prompt",
                                "params": {
                                    "sessionId": session_id,
                                    "prompt": build_prompt_blocks(&turn),
                                }
                            });
                            if write_json(&mut stdin, &prompt_req).await {
                                active_prompt = Some(ActivePrompt { req_id: pid_req, started_at: Instant::now() });
                            } else {
                                break 'main;
                            }
                        }
                    }
                    Phase::Ready { session_id, .. } => {
                        if let Some(pos) = config_req_ids.iter().position(|&id| id == resp_id) {
                            config_req_ids.remove(pos);
                            if let Some(err) = error {
                                tracing::debug!(thread = %spec.thread_id, %err, "agy acp config/mode reply error");
                            } else if let Some(opts) = result.and_then(|r| r.get("configOptions")).and_then(Value::as_array)
                                && let Some(model) = concrete_model_from_config_options(opts)
                            {
                                parser.set_current_model(Some(model.clone()));
                                let _ = ev_tx.send(AdapterEvent::ModelChanged(model));
                            }
                        } else if let Some(started) =
                            active_prompt.take_if(|p| p.req_id == resp_id).map(|p| p.started_at)
                        {
                            let duration_ms = i64::try_from(started.elapsed().as_millis()).ok();
                            // Clear any stale unanswered permissions when the turn finishes.
                            pending_perms.clear();
                            for ev in parser.on_prompt_result(result, error, duration_ms) {
                                if ev_tx.send(ev).is_err() {
                                    break 'main;
                                }
                            }
                            if let Some(next_turn) = pending_prompts.pop_front() {
                                let pid_req = alloc_id();
                                let prompt_req = json!({
                                    "jsonrpc": "2.0",
                                    "id": pid_req,
                                    "method": "session/prompt",
                                    "params": {
                                        "sessionId": session_id,
                                        "prompt": build_prompt_blocks(&next_turn),
                                    }
                                });
                                if write_json(&mut stdin, &prompt_req).await {
                                    active_prompt = Some(ActivePrompt { req_id: pid_req, started_at: Instant::now() });
                                } else {
                                    break 'main;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else {
                    shutdown_requested = true;
                    break 'main;
                };
                match cmd {
                    SessionCommand::Prompt(turn) => {
                        match &phase {
                            Phase::Ready { session_id, .. } if active_prompt.is_none() => {
                                let pid_req = alloc_id();
                                let prompt_req = json!({
                                    "jsonrpc": "2.0",
                                    "id": pid_req,
                                    "method": "session/prompt",
                                    "params": {
                                        "sessionId": session_id,
                                        "prompt": build_prompt_blocks(&turn),
                                    }
                                });
                                if write_json(&mut stdin, &prompt_req).await {
                                    active_prompt = Some(ActivePrompt { req_id: pid_req, started_at: Instant::now() });
                                } else {
                                    break 'main;
                                }
                            }
                            _ => pending_prompts.push_back(turn),
                        }
                    }
                    SessionCommand::Permission(PermissionDecision { request_id, allow, .. }) => {
                        if let Some(pending) = pending_perms.remove(&request_id) {
                            let reply = permission_reply(pending.rpc_id, &pending.options, allow);
                            let _ = write_json(&mut stdin, &reply).await;
                        }
                    }
                    SessionCommand::SetMode(mode) => {
                        permission_mode = mode;
                        let (acp_mode_id, bypass) = acp_mode(&permission_mode, is_remote);
                        parser.set_bypass_mode(bypass);
                        if let Phase::Ready { session_id, .. } = &phase {
                            let cid = alloc_id();
                            config_req_ids.push(cid);
                            let req = json!({
                                "jsonrpc": "2.0",
                                "id": cid,
                                "method": "session/set_mode",
                                "params": { "sessionId": session_id, "modeId": acp_mode_id }
                            });
                            let _ = write_json(&mut stdin, &req).await;
                        }
                    }
                    SessionCommand::SetConfig { model, effort } => {
                        desired_model = model;
                        desired_effort = effort;
                        if let Phase::Ready { session_id, default_model, default_thought } = &phase {
                            let (target_model, target_thought) =
                                split_model_effort(desired_model.as_deref(), desired_effort.as_deref());
                            let model_val = target_model.as_deref().or(default_model.as_deref());
                            if let Some(m) = model_val {
                                let cid = alloc_id();
                                config_req_ids.push(cid);
                                let req = json!({
                                    "jsonrpc": "2.0",
                                    "id": cid,
                                    "method": "session/set_config_option",
                                    "params": { "sessionId": session_id, "configId": "model", "value": m }
                                });
                                let _ = write_json(&mut stdin, &req).await;
                            }
                            let thought_val = match (&desired_model, target_thought.as_deref()) {
                                (_, Some(lvl)) => Some(lvl),
                                (None, None) => default_thought.as_deref(),
                                (Some(_), None) => None, // Fixed model without thought_level
                            };
                            if let Some(lvl) = thought_val {
                                let cid = alloc_id();
                                config_req_ids.push(cid);
                                let req = json!({
                                    "jsonrpc": "2.0",
                                    "id": cid,
                                    "method": "session/set_config_option",
                                    "params": { "sessionId": session_id, "configId": "thought_level", "value": lvl }
                                });
                                let _ = write_json(&mut stdin, &req).await;
                            }
                        }
                    }
                    SessionCommand::Interrupt => {
                        pending_prompts.clear();
                        // Reject any pending permissions first so `agy acp` isn't blocked waiting for an answer.
                        for (_, pending) in pending_perms.drain() {
                            let reply = permission_reply(pending.rpc_id, &pending.options, false);
                            let _ = write_json(&mut stdin, &reply).await;
                        }
                        if let Phase::Ready { session_id, .. } = &phase {
                            let cancel = json!({
                                "jsonrpc": "2.0",
                                "method": "session/cancel",
                                "params": { "sessionId": session_id }
                            });
                            let _ = write_json(&mut stdin, &cancel).await;
                        } else {
                            // Interrupted before `Ready`: kill the process immediately so `stop()` doesn't wait 5 s.
                            if let Some(pid) = child.id() {
                                let _ = tokio::task::spawn_blocking(move || kill_process_tree(pid)).await;
                            } else {
                                let _ = child.kill().await;
                            }
                            break 'main;
                        }
                    }
                    SessionCommand::SideQuestion { .. } => {}
                    SessionCommand::Shutdown => {
                        shutdown_requested = true;
                        if let Phase::Ready { session_id, .. } = &phase {
                            let close_id = alloc_id();
                            let close_req = json!({
                                "jsonrpc": "2.0",
                                "id": close_id,
                                "method": "session/close",
                                "params": { "sessionId": session_id }
                            });
                            let _ = write_json(&mut stdin, &close_req).await;
                            let _ = tokio::time::timeout(CLOSE_GRACE, async {
                                while let Ok(Some(line)) = lines.next_line().await {
                                    if let Ok(v) = serde_json::from_str::<Value>(line.trim())
                                        && v.get("id").and_then(Value::as_u64) == Some(close_id)
                                    {
                                        break;
                                    }
                                }
                            })
                            .await;
                        }
                        break 'main;
                    }
                }
            }
        }
    }

    drop(stdin);
    let code = match tokio::time::timeout(EXIT_GRACE, child.wait()).await {
        Ok(res) => res.ok().and_then(|s| s.code()),
        Err(_) => {
            if let Some(pid) = child.id() {
                let _ = tokio::task::spawn_blocking(move || kill_process_tree(pid)).await;
            } else {
                let _ = child.kill().await;
            }
            tokio::time::timeout(Duration::from_secs(1), child.wait())
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|s| s.code())
        }
    };
    let stderr_tail =
        tokio::time::timeout(Duration::from_secs(1), tail_rx).await.ok().and_then(Result::ok).unwrap_or_default();

    // If `agy acp` exited during `initialize` or `session/new|resume` (e.g. an older `agy` CLI without the `acp`
    // subcommand or startup failure), report a clear message before `Exited`.
    if !shutdown_requested
        && !startup_error_emitted
        && matches!(phase, Phase::Initializing { .. } | Phase::CreatingSession { .. })
    {
        let lower = stderr_tail.to_lowercase();
        let error = if lower.contains("unknown") || lower.contains("usage of agy") || lower.contains("not found") {
            crate::tr!(
                "Ta version d'Antigravity CLI (`agy`) est trop ancienne pour le mode ACP (version {MIN_ACP_VERSION}+ requise). Mets-le à jour avec `agy update`.",
                "Your Antigravity CLI (`agy`) version is too old for ACP mode (version {MIN_ACP_VERSION}+ required). Update it with `agy update`."
            )
        } else if !stderr_tail.trim().is_empty() {
            stderr_tail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(stderr_tail.trim()).to_string()
        } else {
            crate::tr!(
                "Antigravity (`agy acp`) s'est arrêté avant l'initialisation (version {MIN_ACP_VERSION}+ requise).",
                "Antigravity (`agy acp`) stopped before initialization (version {MIN_ACP_VERSION}+ required)."
            )
        };
        let _ = ev_tx.send(AdapterEvent::TurnComplete {
            usage: TokenUsage::default(),
            duration_ms: None,
            error: Some(error),
        });
    }

    let _ = ev_tx.send(AdapterEvent::Exited { code, stderr_tail });
}
