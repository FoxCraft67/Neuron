//! Local control channel: the `neuron` command line talks to the running instance (desktop app or `neuron serve`).
//!
//! One request per connection, one JSON line each way: `{"method", "args"}` → `{"ok": …}` or `{"error": IpcError}`.
//! Transport: a named pipe that refuses remote clients on Windows (`\\.\pipe\neuron-<hash of the data folder>`), a
//! Unix socket readable by the user only elsewhere (`<data_dir>/neuron.sock`). The channel is also the instance
//! lock: one listener per data folder, so `neuron serve` refuses to start while an instance answers.
//!
//! Allow-list only ([`dispatch`]): instance status, the `remote_*` settings and pairing, the CLIs' state. Chats are
//! never driven from here (that is what paired devices are for).

use std::collections::HashMap;
use std::path::Path;
#[cfg(any(unix, test))]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::commands::remote as rc;
use crate::error::{AppError, AppResult, IpcError};
use crate::remote::dispatch::{arg, json};
use crate::state::Shared;

/// Longest request or response accepted (workspace tool calls may carry file contents / command output).
const MAX_LINE: u64 = 8 * 1024 * 1024;
/// A request that takes longer is given up by the client.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(60);
/// Environment variable carrying a scoped per-session MCP token (passed to MCP child processes only).
pub const MCP_TOKEN_ENV: &str = "NEURON_MCP_TOKEN";
/// File in `data_dir` holding the current instance's admin token (read by the `neuron` CLI and `take_over`).
const ADMIN_TOKEN_FILE: &str = "control.token";

/// Scope bound to one in-memory MCP session token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpTokenScope {
    pub thread_id: String,
    pub allow_remote_workspace: bool,
}

/// Per-instance authentication state for the local control channel.
///
/// - `admin_token`: 256-bit secret generated on startup and written to `<data_dir>/control.token` (mode `0600` on
///   Unix). Required for administrative CLI methods (`remote_*`, `shutdown`, `agent_access`).
/// - `mcp_tokens`: strictly in-memory, per-session 256-bit tokens passed via `NEURON_MCP_TOKEN` to MCP servers.
///   Scoped to one `thread_id` (and optionally `remote_workspace_op`), never accepted for admin methods.
pub struct ControlAuth {
    admin_token: String,
    mcp_tokens: Mutex<HashMap<String, McpTokenScope>>,
}

impl Default for ControlAuth {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlAuth {
    pub fn new() -> Self {
        Self { admin_token: random_token(), mcp_tokens: Mutex::new(HashMap::new()) }
    }

    pub fn admin_token(&self) -> &str {
        &self.admin_token
    }

    /// Issues a fresh in-memory MCP session token bound to `thread_id`.
    pub fn issue_mcp(&self, thread_id: &str, allow_remote_workspace: bool) -> String {
        let token = random_token();
        let mut map = self.mcp_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        map.insert(token.clone(), McpTokenScope { thread_id: thread_id.to_string(), allow_remote_workspace });
        token
    }

    /// Revokes one specific MCP session token.
    pub fn revoke_token(&self, token: &str) {
        let mut map = self.mcp_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        map.remove(token);
    }

    /// Revokes every MCP session token bound to `thread_id`.
    pub fn revoke_thread(&self, thread_id: &str) {
        let mut map = self.mcp_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        map.retain(|_, scope| scope.thread_id != thread_id);
    }

    /// Constant-time verification of the instance admin token.
    pub fn verify_admin(&self, candidate: Option<&str>) -> bool {
        let Some(token) = candidate.filter(|t| !t.is_empty()) else {
            return false;
        };
        // `blake3::Hash::eq` performs constant-time comparison over fixed 32-byte digests.
        blake3::hash(token.as_bytes()) == blake3::hash(self.admin_token.as_bytes())
    }

    /// Resolves a valid in-memory MCP session token to its bound scope.
    pub fn verify_mcp(&self, candidate: Option<&str>) -> Option<McpTokenScope> {
        let token = candidate.filter(|t| !t.is_empty())?;
        let map = self.mcp_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(token).cloned()
    }
}

fn random_token() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

fn write_admin_token(data_dir: &Path, token: &str) {
    let path = data_dir.join(ADMIN_TOKEN_FILE);
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let res = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut f| f.write_all(token.as_bytes()));
        if let Err(err) = res {
            tracing::warn!(%err, path = %path.display(), "control: failed to write admin token");
        } else {
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    if let Err(err) = std::fs::write(&path, token.as_bytes()) {
        tracing::warn!(%err, path = %path.display(), "control: failed to write admin token");
    }
}

fn read_admin_token(data_dir: &Path) -> Option<String> {
    std::fs::read_to_string(data_dir.join(ADMIN_TOKEN_FILE))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn unauthorized() -> AppError {
    AppError::Invalid(crate::tr!("accès refusé sur le canal de contrôle", "unauthorized control channel request"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlRequest {
    pub method: String,
    #[serde(default)]
    pub args: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlResponse {
    Ok(Value),
    Error(IpcError),
}

/// What kind of process answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InstanceMode {
    /// The desktop app (window, tray).
    App,
    /// `neuron serve` (no window).
    Serve,
}

/// Answer of the `status` method.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceInfo {
    pub version: String,
    pub mode: InstanceMode,
    pub pid: u32,
    pub data_dir: String,
    /// Webview engine version loaded by the instance (older instances don't send it).
    #[serde(default)]
    pub webview: Option<String>,
}

/// What the server needs to answer requests.
pub struct Control {
    pub state: Shared,
    pub mode: InstanceMode,
    /// Called once the reply to `shutdown` is sent (exits the app / stops `serve`).
    pub on_shutdown: Box<dyn Fn() + Send + Sync>,
}

/// Runs one allowed method. `shutdown` only answers here: the caller acts once the reply is sent.
pub async fn dispatch(ctl: &Control, method: &str, args: Value, token: Option<&str>) -> AppResult<Value> {
    let state = &ctl.state;
    let auth = &state.control_auth;
    match method {
        // Instance probe / lock check: read-only metadata, allowed without a token.
        "ping" => Ok(Value::Bool(true)),
        "status" => json(InstanceInfo {
            version: env!("CARGO_PKG_VERSION").into(),
            mode: ctl.mode,
            pid: std::process::id(),
            data_dir: state.paths.data_dir.display().to_string(),
            webview: match ctl.mode {
                InstanceMode::App => crate::webkit::runtime_version(),
                InstanceMode::Serve => None,
            },
        }),
        // Scoped MCP workspace execution: strictly requires an MCP session token bound to `threadId`.
        "remote_workspace_op" => {
            let thread_id: String = arg(&args, "threadId")?;
            let scope = auth.verify_mcp(token).ok_or_else(unauthorized)?;
            if !scope.allow_remote_workspace || scope.thread_id != thread_id {
                return Err(unauthorized());
            }
            let op: crate::remote::workspace::WorkspaceOp = arg(&args, "op")?;
            let res = rc::execute_remote_workspace_op(state, &thread_id, op).await?;
            json(res)
        }
        // Inter-chat relay: accepts a scoped MCP session token (forcing `caller_thread_id` to the token's
        // bound thread so MCP servers cannot spoof callers) or the local admin token.
        "group_op" => {
            // The caller is the chat the session token was issued for: a participant can't act as another.
            let scope = auth.verify_mcp(token).ok_or_else(unauthorized)?;
            json(crate::group::tool::run(state, &scope.thread_id, serde_json::from_value(args)?).await?)
        }
        "chats_send" => {
            let mcp_scope = auth.verify_mcp(token);
            if mcp_scope.is_none() && !auth.verify_admin(token) {
                return Err(unauthorized());
            }
            let mut input: crate::interchat::ChatsSendInput = serde_json::from_value(args)?;
            if let Some(scope) = mcp_scope {
                input.caller_thread_id = Some(scope.thread_id);
            }
            json(crate::interchat::chats_send(state, input).await?)
        }
        "chats_start" => {
            let mcp_scope = auth.verify_mcp(token);
            if mcp_scope.is_none() && !auth.verify_admin(token) {
                return Err(unauthorized());
            }
            let mut input: crate::interchat::ChatsStartInput = serde_json::from_value(args)?;
            if let Some(scope) = mcp_scope {
                input.caller_thread_id = Some(scope.thread_id);
            }
            json(crate::interchat::chats_start(state, input).await?)
        }
        "chats_wait" => {
            let mcp_scope = auth.verify_mcp(token);
            if mcp_scope.is_none() && !auth.verify_admin(token) {
                return Err(unauthorized());
            }
            let mut input: crate::interchat::ChatsWaitInput = serde_json::from_value(args)?;
            if let Some(scope) = mcp_scope {
                input.caller_thread_id = Some(scope.thread_id);
            }
            json(crate::interchat::chats_wait(state, input).await?)
        }
        "chats_wait_multi" => {
            let mcp_scope = auth.verify_mcp(token);
            if mcp_scope.is_none() && !auth.verify_admin(token) {
                return Err(unauthorized());
            }
            let mut input: crate::interchat::ChatsWaitMultiInput = serde_json::from_value(args)?;
            if let Some(scope) = mcp_scope {
                input.caller_thread_id = Some(scope.thread_id);
            }
            json(crate::interchat::chats_wait_multi(state, input).await?)
        }
        "chats_stop" => {
            let mcp_scope = auth.verify_mcp(token);
            if mcp_scope.is_none() && !auth.verify_admin(token) {
                return Err(unauthorized());
            }
            let mut input: crate::interchat::ChatsStopInput = serde_json::from_value(args)?;
            if let Some(scope) = mcp_scope {
                input.caller_thread_id = Some(scope.thread_id);
            }
            json(crate::interchat::chats_stop(state, input).await?)
        }
        "chats_remote" => {
            let mcp_scope = auth.verify_mcp(token);
            if mcp_scope.is_none() && !auth.verify_admin(token) {
                return Err(unauthorized());
            }
            let mut input: crate::interchat::ChatsRemoteInput = serde_json::from_value(args)?;
            if let Some(scope) = mcp_scope {
                input.caller_thread_id = Some(scope.thread_id);
            }
            crate::interchat::chats_remote(state, input).await
        }
        // All remaining methods are administrative (CLI / `take_over`) and require the instance admin token.
        _ => {
            if !auth.verify_admin(token) {
                return Err(unauthorized());
            }
            match method {
                "shutdown" => Ok(Value::Bool(true)),
                "remote_status" => json(rc::remote_status_inner(state).await?),
                "remote_set_enabled" => json(rc::remote_set_enabled_inner(state, arg(&args, "enabled")?).await?),
                "remote_set_internet" => json(rc::remote_set_internet_inner(state, arg(&args, "enabled")?).await?),
                "remote_set_device_name" => json(rc::remote_set_device_name_inner(state, arg(&args, "name")?).await?),
                "remote_start_pairing" => json(rc::remote_start_pairing_inner(state, arg(&args, "level")?).await?),
                "remote_cancel_pairing" => json(rc::remote_cancel_pairing_inner(state).await?),
                "remote_devices" => json(rc::remote_devices_inner(state).await?),
                "remote_set_level" => {
                    json(rc::remote_set_level_inner(state, arg(&args, "nodeId")?, arg(&args, "level")?).await?)
                }
                "remote_set_tools" => json(
                    rc::remote_set_tools_inner(
                        state,
                        arg(&args, "enabled")?,
                        arg(&args, "scope")?,
                        arg(&args, "allowShell")?,
                    )
                    .await?,
                ),
                "remote_revoke" => json(rc::remote_revoke_inner(state, arg(&args, "nodeId")?).await?),
                "remote_forget" => json(rc::remote_forget_inner(state, arg(&args, "nodeId")?).await?),
                "agent_access" => {
                    let refresh: Option<bool> = arg(&args, "refresh")?;
                    json(crate::agents::access::list(refresh.unwrap_or(false)).await)
                }
                _ => Err(AppError::Invalid(crate::tr!("méthode inconnue : {method}", "unknown method: {method}"))),
            }
        }
    }
}

/// Reads one request, answers it, then runs `shutdown` if it was asked for and authorized.
async fn handle<S: AsyncRead + AsyncWrite + Unpin>(stream: S, ctl: &Control) {
    let (read, mut write) = tokio::io::split(stream);
    let mut line = String::new();
    match tokio::time::timeout(Duration::from_secs(10), BufReader::new(read.take(MAX_LINE)).read_line(&mut line)).await
    {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => {
            tracing::debug!(%err, "control: unreadable request");
            return;
        }
        Err(_) => {
            tracing::debug!("control: request read timed out");
            return;
        }
    }
    let (method, response) = match serde_json::from_str::<ControlRequest>(&line) {
        Ok(req) => {
            let res = dispatch(ctl, &req.method, req.args, req.token.as_deref()).await;
            (req.method, res)
        }
        Err(err) => (String::new(), Err(AppError::Invalid(err.to_string()))),
    };
    let ok = response.is_ok();
    let response = match response {
        Ok(value) => ControlResponse::Ok(value),
        Err(err) => ControlResponse::Error(IpcError { kind: err.kind(), message: err.plain_message() }),
    };
    let mut out = serde_json::to_vec(&response).unwrap_or_default();
    out.push(b'\n');
    let _ = write.write_all(&out).await;
    let _ = write.flush().await;
    let _ = write.shutdown().await;
    if ok && method == "shutdown" {
        tracing::info!("control: shutdown requested");
        (ctl.on_shutdown)();
    }
}

/// Sends one request and reads the answer.
async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    method: &str,
    args: Value,
    token: Option<String>,
) -> AppResult<Value> {
    let (read, mut write) = tokio::io::split(stream);
    let mut out = serde_json::to_vec(&ControlRequest { method: method.into(), args, token })?;
    out.push(b'\n');
    write.write_all(&out).await?;
    write.flush().await?;
    let mut line = String::new();
    BufReader::new(read.take(MAX_LINE)).read_line(&mut line).await?;
    if line.trim().is_empty() {
        return Err(AppError::Other(crate::tr!("réponse vide de Neuron", "empty answer from Neuron")));
    }
    match serde_json::from_str::<ControlResponse>(&line)? {
        ControlResponse::Ok(value) => Ok(value),
        ControlResponse::Error(err) => Err(AppError::Other(err.message)),
    }
}

/// Calls `method` on the instance using `data_dir` with an explicit token (used by MCP servers).
pub async fn request_with_token(
    data_dir: &Path,
    method: &str,
    args: Value,
    token: Option<String>,
    timeout: Duration,
) -> AppResult<Value> {
    let stream = transport::connect(data_dir).await?;
    tokio::time::timeout(timeout, exchange(stream, method, args, token))
        .await
        .map_err(|_| AppError::Other(crate::tr!("Neuron ne répond pas", "Neuron is not answering")))?
}

/// Calls `method` on the instance using `data_dir` with a custom timeout and the local admin token.
/// [`AppError::NotRunning`] when none answers.
pub async fn request_with_timeout(data_dir: &Path, method: &str, args: Value, timeout: Duration) -> AppResult<Value> {
    let token = read_admin_token(data_dir);
    request_with_token(data_dir, method, args, token, timeout).await
}

/// Calls `method` on the instance using `data_dir`. [`AppError::NotRunning`] when none answers.
pub async fn request(data_dir: &Path, method: &str, args: Value) -> AppResult<Value> {
    request_with_timeout(data_dir, method, args, CLIENT_TIMEOUT).await
}

/// Same as [`request`], deserialized.
pub async fn call<T: serde::de::DeserializeOwned>(data_dir: &Path, method: &str, args: Value) -> AppResult<T> {
    Ok(serde_json::from_value(request(data_dir, method, args).await?)?)
}

/// The running instance, if any.
pub async fn probe(data_dir: &Path) -> Option<InstanceInfo> {
    // `status` is unauthenticated; never send the local admin token while probing an untrusted/squatted pipe.
    let raw = request_with_token(data_dir, "status", Value::Null, None, Duration::from_secs(3)).await.ok()?;
    serde_json::from_value(raw).ok()
}

/// Desktop app starting while `neuron serve` runs on the same data: the server is asked to stop (agents, endpoint)
/// and the app takes over. Waits up to 8 s for the channel to be free.
pub async fn take_over(data_dir: &Path) {
    let Some(info) = probe(data_dir).await else { return };
    if info.mode != InstanceMode::Serve {
        return;
    }
    tracing::info!(pid = info.pid, "control: stopping `neuron serve` to take over");
    if let Err(err) = request(data_dir, "shutdown", json!({})).await {
        tracing::warn!(%err, "control: `neuron serve` did not accept to stop");
        return;
    }
    for _ in 0..80 {
        if probe(data_dir).await.is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tracing::warn!("control: `neuron serve` still answers");
}

/// The listener of this instance (bound: no other instance can bind the same data folder).
pub struct Listener(transport::Listener);

/// Binds the channel. [`AppError::AlreadyRunning`] when another instance answers on it.
pub async fn bind(data_dir: &Path) -> AppResult<Listener> {
    match transport::bind(data_dir).await {
        Ok(listener) => Ok(Listener(listener)),
        Err(err) => {
            if probe(data_dir).await.is_some() {
                Err(AppError::AlreadyRunning)
            } else {
                Err(err)
            }
        }
    }
}

/// Serves requests until the process ends.
pub fn spawn(listener: Listener, ctl: Control) {
    write_admin_token(&ctl.state.paths.data_dir, ctl.state.control_auth.admin_token());
    let ctl = Arc::new(ctl);
    tauri::async_runtime::spawn(async move {
        if let Err(err) = transport::serve(listener.0, ctl).await {
            tracing::warn!(%err, "control: channel closed");
        }
    });
}

/// Address of the channel, for messages and logs.
pub fn address(data_dir: &Path) -> String {
    transport::address(data_dir)
}

#[cfg(windows)]
mod transport {
    use super::*;
    use std::ffi::c_void;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    /// All pipe instances busy: retry for a short while.
    const ERROR_PIPE_BUSY: i32 = 231;
    /// Prevent pipe servers from impersonating the calling client (`SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`).
    const PIPE_SQOS_FLAGS: u32 = 0x0010_0000 | 0x0001_0000;

    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        security_descriptor: *mut c_void,
        inherit_handle: i32,
    }

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: u32,
    }

    #[repr(C)]
    struct TokenUser {
        user: SidAndAttributes,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn CloseHandle(handle: isize) -> i32;
        fn LocalFree(mem: *mut c_void) -> *mut c_void;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: isize, desired_access: u32, token_handle: *mut isize) -> i32;
        fn GetTokenInformation(
            token_handle: isize,
            token_info_class: u32,
            token_info: *mut c_void,
            token_info_len: u32,
            return_len: *mut u32,
        ) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_sd: *const u16,
            revision: u32,
            sd: *mut *mut c_void,
            sd_size: *mut u32,
        ) -> i32;
    }

    struct LocalMem(*mut c_void);
    impl Drop for LocalMem {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by `ConvertSidToStringSidW` / `ConvertStringSecurityDescriptor…`.
                unsafe { LocalFree(self.0) };
            }
        }
    }

    struct OwnedHandle(isize);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: `self.0` is a valid token handle returned by `OpenProcessToken`.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    /// Builds a Windows security descriptor granting full access strictly to the current user's SID.
    fn current_user_sd() -> std::io::Result<LocalMem> {
        const TOKEN_QUERY: u32 = 0x0008;
        const TOKEN_USER_CLASS: u32 = 1;
        const SDDL_REVISION_1: u32 = 1;

        let mut token: isize = 0;
        // SAFETY: Standard Win32 calls with stack pointers and valid buffer sizes.
        let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let _token = OwnedHandle(token);

        let mut needed: u32 = 0;
        unsafe { GetTokenInformation(token, TOKEN_USER_CLASS, std::ptr::null_mut(), 0, &mut needed) };
        if needed == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if (needed as usize) < std::mem::size_of::<TokenUser>() {
            return Err(std::io::Error::other("GetTokenInformation returned too-small TokenUser buffer"));
        }
        // Allocate with pointer-width alignment (Vec<usize>) and read unaligned for full soundness.
        let words = (needed as usize).div_ceil(std::mem::size_of::<usize>());
        let mut buf = vec![0usize; words];
        let ok = unsafe { GetTokenInformation(token, TOKEN_USER_CLASS, buf.as_mut_ptr().cast(), needed, &mut needed) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let token_user = unsafe { std::ptr::read_unaligned(buf.as_ptr().cast::<TokenUser>()) };
        let user_sid = token_user.user.sid;
        let mut sid_w: *mut u16 = std::ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(user_sid, &mut sid_w) } == 0 || sid_w.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let _sid_guard = LocalMem(sid_w.cast());
        let sid_str = {
            let mut len = 0usize;
            while unsafe { *sid_w.add(len) } != 0 {
                len += 1;
            }
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(sid_w, len) })
        };
        let sddl = format!("O:{sid_str}G:{sid_str}D:P(A;;GA;;;{sid_str})");
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd: *mut c_void = std::ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            )
        } == 0
            || sd.is_null()
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(LocalMem(sd))
    }

    pub struct Listener {
        name: String,
        first: NamedPipeServer,
    }

    pub fn address(data_dir: &Path) -> String {
        let hash = blake3::hash(data_dir.to_string_lossy().to_lowercase().as_bytes()).to_hex();
        format!(r"\\.\pipe\neuron-{}", &hash.as_str()[..16])
    }

    fn create(name: &str, first: bool) -> std::io::Result<NamedPipeServer> {
        let sd = current_user_sd()?;
        let mut sa = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            security_descriptor: sd.0,
            inherit_handle: 0,
        };
        let mut opts = ServerOptions::new();
        opts.first_pipe_instance(first).reject_remote_clients(true);
        // SAFETY: `sa` points to a valid `SECURITY_ATTRIBUTES` backed by `sd` for the duration of `create`.
        unsafe { opts.create_with_security_attributes_raw(name, (&mut sa as *mut SecurityAttributes).cast()) }
    }

    pub async fn bind(data_dir: &Path) -> AppResult<Listener> {
        let name = address(data_dir);
        let first = create(&name, true)?;
        Ok(Listener { name, first })
    }

    pub async fn serve(listener: Listener, ctl: Arc<Control>) -> AppResult<()> {
        let Listener { name, first } = listener;
        let mut server = first;
        loop {
            if let Err(err) = server.connect().await {
                tracing::warn!(%err, "control: pipe connect failed, recreating instance");
                tokio::time::sleep(Duration::from_millis(50)).await;
                server = loop {
                    match create(&name, false) {
                        Ok(next) => break next,
                        Err(e) => {
                            tracing::warn!(%e, "control: pipe recreate failed");
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                    }
                };
                continue;
            }
            let next = loop {
                match create(&name, false) {
                    Ok(n) => break n,
                    Err(e) => {
                        tracing::warn!(%e, "control: next pipe instance creation failed, retrying");
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            };
            let conn = std::mem::replace(&mut server, next);
            let ctl = Arc::clone(&ctl);
            tauri::async_runtime::spawn(async move { handle(conn, &ctl).await });
        }
    }

    pub async fn connect(data_dir: &Path) -> AppResult<impl AsyncRead + AsyncWrite + Unpin> {
        let name = address(data_dir);
        for _ in 0..50 {
            match ClientOptions::new().security_qos_flags(PIPE_SQOS_FLAGS).open(&name) {
                Ok(client) => return Ok(client),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(_) => return Err(AppError::NotRunning),
            }
        }
        Err(AppError::NotRunning)
    }
}

#[cfg(unix)]
mod transport {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use tokio::net::{UnixListener, UnixStream};

    pub struct Listener {
        inner: UnixListener,
        owner_uid: u32,
    }

    fn socket_path(data_dir: &Path) -> PathBuf {
        data_dir.join("neuron.sock")
    }

    pub fn address(data_dir: &Path) -> String {
        socket_path(data_dir).display().to_string()
    }

    pub async fn bind(data_dir: &Path) -> AppResult<Listener> {
        // Confine `data_dir` to 0o700 BEFORE binding `neuron.sock` so no TOCTOU window exposes the socket.
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(data_dir)?;
        let _ = std::fs::set_permissions(data_dir, std::fs::Permissions::from_mode(0o700));
        let path = socket_path(data_dir);
        if path.exists() {
            if UnixStream::connect(&path).await.is_ok() {
                return Err(AppError::AlreadyRunning);
            }
            // Left by an instance that did not stop cleanly: nobody answers on it.
            std::fs::remove_file(&path)?;
        }
        let inner = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let owner_uid = std::fs::metadata(&path)?.uid();
        Ok(Listener { inner, owner_uid })
    }

    pub async fn serve(listener: Listener, ctl: Arc<Control>) -> AppResult<()> {
        let owner_uid = listener.owner_uid;
        loop {
            let (stream, _) = match listener.inner.accept().await {
                Ok(pair) => pair,
                Err(err) => {
                    tracing::warn!(%err, "control: unix accept failed");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            match stream.peer_cred() {
                Ok(cred) if cred.uid() == owner_uid => {}
                Ok(cred) => {
                    tracing::warn!(peer_uid = cred.uid(), owner_uid, "control: refused peer with mismatched uid");
                    continue;
                }
                Err(err) => {
                    tracing::warn!(%err, "control: unable to verify peer credentials");
                    continue;
                }
            }
            let ctl = Arc::clone(&ctl);
            tauri::async_runtime::spawn(async move { handle(stream, &ctl).await });
        }
    }

    pub async fn connect(data_dir: &Path) -> AppResult<UnixStream> {
        UnixStream::connect(socket_path(data_dir)).await.map_err(|_| AppError::NotRunning)
    }
}

/// Removes the admin token file (and Unix socket) of a stopping instance.
pub fn cleanup(data_dir: &Path) {
    let _ = std::fs::remove_file(data_dir.join(ADMIN_TOKEN_FILE));
    #[cfg(unix)]
    let _ = std::fs::remove_file(data_dir.join("neuron.sock"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::HeadlessSink;
    use crate::state::{AppPaths, AppState};
    use std::sync::atomic::{AtomicBool, Ordering};

    fn temp_state() -> (PathBuf, Shared) {
        let dir = std::env::temp_dir().join(format!("neuron-control-{}", uuid::Uuid::new_v4().simple()));
        let paths = AppPaths {
            data_dir: dir.clone(),
            db_path: dir.join("neuron.db"),
            neuron_home: dir.join(".neuron"),
            memory_file: dir.join(".neuron").join("memory.md"),
        };
        let state = AppState::open(paths, Arc::new(HeadlessSink), std::time::Instant::now()).unwrap();
        (dir, Arc::new(state))
    }

    #[test]
    fn round_trip_lock_and_shutdown() {
        tauri::async_runtime::block_on(async {
            let (dir, state) = temp_state();
            assert!(matches!(request(&dir, "ping", Value::Null).await, Err(AppError::NotRunning)));

            let stopped = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stopped);
            let listener = bind(&dir).await.unwrap();
            let on_shutdown = Box::new(move || flag.store(true, Ordering::SeqCst));
            spawn(listener, Control { state, mode: InstanceMode::Serve, on_shutdown });

            let info = probe(&dir).await.unwrap();
            assert_eq!(info.mode, InstanceMode::Serve);
            assert_eq!(info.pid, std::process::id());
            // The channel is the instance lock.
            assert!(matches!(bind(&dir).await, Err(AppError::AlreadyRunning)));

            let status: rc::RemoteStatus = call(&dir, "remote_status", Value::Null).await.unwrap();
            assert!(!status.settings.enabled);
            let renamed: rc::RemoteStatus =
                call(&dir, "remote_set_device_name", json!({ "name": " Serveur " })).await.unwrap();
            assert_eq!(renamed.settings.device_name, "Serveur");
            let err = request(&dir, "send_message", json!({})).await.unwrap_err();
            assert!(err.to_string().contains("send_message"));
            assert!(request(&dir, "remote_set_level", json!({})).await.is_err());

            // Inter-chat control methods are whitelisted (and refused when mode != Send, not "unknown method").
            for method in ["chats_send", "chats_start", "chats_stop", "chats_wait", "chats_wait_multi"] {
                let args = match method {
                    "chats_send" => json!({ "threadId": "t1", "text": "hello" }),
                    "chats_start" => json!({ "agent": "claude_code", "prompt": "hello" }),
                    "chats_stop" => json!({ "threadId": "t1" }),
                    "chats_wait_multi" => json!({ "threadIds": ["t1"], "timeoutSec": 1 }),
                    _ => json!({ "threadId": "t1", "timeoutSec": 1 }),
                };
                let err = request(&dir, method, args).await.unwrap_err().to_string();
                assert!(!err.contains("inconnue") && !err.contains("unknown method"), "{method}: {err}");
            }

            request(&dir, "shutdown", Value::Null).await.unwrap();
            for _ in 0..50 {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(stopped.load(Ordering::SeqCst));
            cleanup(&dir);
            assert!(!dir.join(ADMIN_TOKEN_FILE).exists());
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn enforces_admin_and_scoped_mcp_tokens() {
        tauri::async_runtime::block_on(async {
            let (dir, state) = temp_state();
            let stopped = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stopped);
            let listener = bind(&dir).await.unwrap();
            let on_shutdown = Box::new(move || flag.store(true, Ordering::SeqCst));
            spawn(listener, Control { state: Arc::clone(&state), mode: InstanceMode::Serve, on_shutdown });

            let t = Duration::from_secs(5);
            // Public ping/status work without any token.
            assert_eq!(request_with_token(&dir, "ping", Value::Null, None, t).await.unwrap(), Value::Bool(true));

            // Missing or bogus token is rejected for admin, inter-chat, and workspace methods.
            for (method, args) in [
                ("remote_status", Value::Null),
                ("remote_set_enabled", json!({ "enabled": true })),
                ("remote_start_pairing", json!({ "level": "chat" })),
                ("shutdown", Value::Null),
                ("chats_send", json!({ "threadId": "t1", "text": "hi" })),
                ("remote_workspace_op", json!({ "threadId": "t1", "op": { "op": "read", "path": "a.txt" } })),
            ] {
                assert!(
                    request_with_token(&dir, method, args.clone(), None, t).await.is_err(),
                    "{method} must reject missing token"
                );
                assert!(
                    request_with_token(&dir, method, args, Some("bogus-token".into()), t).await.is_err(),
                    "{method} must reject invalid token"
                );
            }
            // Unauthorized shutdown must NOT trigger `on_shutdown`.
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert!(!stopped.load(Ordering::SeqCst));

            // Issue an MCP token scoped to `thread-a` WITHOUT remote workspace permission.
            let local_tok = state.control_auth.issue_mcp("thread-a", false);
            for method in ["remote_status", "remote_set_enabled", "remote_start_pairing", "shutdown"] {
                assert!(
                    request_with_token(&dir, method, json!({}), Some(local_tok.clone()), t).await.is_err(),
                    "MCP token must never access admin method {method}"
                );
            }
            assert!(!stopped.load(Ordering::SeqCst));
            // Local-only MCP token cannot call `remote_workspace_op`.
            let err = request_with_token(
                &dir,
                "remote_workspace_op",
                json!({ "threadId": "thread-a", "op": { "op": "read", "path": "a.txt" } }),
                Some(local_tok.clone()),
                t,
            )
            .await
            .unwrap_err()
            .to_string();
            assert!(err.contains("refusé") || err.contains("unauthorized"), "unexpected err: {err}");

            // Inter-chat calls accept the MCP token (reaching inter-chat settings validation, not auth rejection).
            let ic_err = request_with_token(
                &dir,
                "chats_send",
                json!({ "threadId": "t2", "text": "hello" }),
                Some(local_tok.clone()),
                t,
            )
            .await
            .unwrap_err()
            .to_string();
            assert!(!ic_err.contains("refusé") && !ic_err.contains("unauthorized"), "unexpected err: {ic_err}");

            // Issue a remote-workspace MCP token bound to `thread-r`: rejected for `thread-other`,
            // passes auth for `thread-r` (fails only at active workspace lookup).
            // The group tool acts as the token's chat: no token, no group; a claimed identity changes nothing.
            let group = json!({ "action": "tasks", "threadId": "thread-other", "callerThreadId": "thread-other" });
            assert!(request(&dir, "group_op", group.clone()).await.is_err());
            let outsider = state.control_auth.issue_mcp("thread-g", false);
            let err = request_with_token(&dir, "group_op", group, Some(outsider), t).await.unwrap_err().to_string();
            assert!(err.contains("groupe") || err.contains("group"), "{err}");

            let remote_tok = state.control_auth.issue_mcp("thread-r", true);
            let wrong_thread = request_with_token(
                &dir,
                "remote_workspace_op",
                json!({ "threadId": "thread-other", "op": { "op": "read", "path": "a.txt" } }),
                Some(remote_tok.clone()),
                t,
            )
            .await
            .unwrap_err()
            .to_string();
            assert!(
                wrong_thread.contains("refusé") || wrong_thread.contains("unauthorized"),
                "wrong thread should be rejected: {wrong_thread}"
            );

            let right_thread = request_with_token(
                &dir,
                "remote_workspace_op",
                json!({ "threadId": "thread-r", "op": { "op": "read", "path": "a.txt" } }),
                Some(remote_tok.clone()),
                t,
            )
            .await
            .unwrap_err()
            .to_string();
            assert!(
                !right_thread.contains("refusé") && !right_thread.contains("unauthorized"),
                "bound thread should pass token auth: {right_thread}"
            );

            // Revoking the token immediately blocks subsequent calls.
            state.control_auth.revoke_token(&remote_tok);
            let revoked = request_with_token(
                &dir,
                "remote_workspace_op",
                json!({ "threadId": "thread-r", "op": { "op": "read", "path": "a.txt" } }),
                Some(remote_tok),
                t,
            )
            .await
            .unwrap_err()
            .to_string();
            assert!(revoked.contains("refusé") || revoked.contains("unauthorized"), "revoked token: {revoked}");

            // Admin token is still rejected for `remote_workspace_op` (strictly MCP-scoped).
            assert!(
                request_with_token(
                    &dir,
                    "remote_workspace_op",
                    json!({ "threadId": "thread-r", "op": { "op": "read", "path": "a.txt" } }),
                    Some(state.control_auth.admin_token().into()),
                    t,
                )
                .await
                .is_err()
            );

            // Admin token cleanly shuts down the instance.
            request(&dir, "shutdown", Value::Null).await.unwrap();
            for _ in 0..50 {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(stopped.load(Ordering::SeqCst));
            cleanup(&dir);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
