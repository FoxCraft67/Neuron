//! Remote devices: settings, pairing, paired devices and calls to a paired host (see `crate::remote`).

use std::time::Duration;

use serde_json::{Value, json};
use tauri::State;

use crate::attachments::Attachment;
use crate::db::remote::{self as store, AccessLevel, WorkspaceGrant, WorkspaceScope};
use crate::error::{AppError, AppResult};
use crate::events;
use crate::remote::node::NearbyDevice;
use crate::remote::pairing::PairingCode;
use crate::remote::protocol::{DeviceKind, RpcRequest};
use crate::remote::workspace::{RemoteCapabilities, WorkspaceOp, WorkspaceOpResult};
use crate::remote::{self, REMOTE_STATUS_CHANNEL};
use crate::state::Shared;
use crate::util::now_ms;

use crate::remote::client_api as client;
pub use crate::remote::client_api::{RemoteDevices, RemoteStatus};

pub async fn remote_status_inner(state: &Shared) -> AppResult<RemoteStatus> {
    client::status(state.as_ref()).await
}

#[tauri::command]
pub async fn remote_status(state: State<'_, Shared>) -> AppResult<RemoteStatus> {
    remote_status_inner(&state).await
}

pub async fn remote_set_enabled_inner(state: &Shared, enabled: bool) -> AppResult<RemoteStatus> {
    client::update_settings(state, move |s| s.enabled = enabled).await
}

/// Allow (or stop allowing) other devices to pair with and control this one.
#[tauri::command]
pub async fn remote_set_enabled(state: State<'_, Shared>, enabled: bool) -> AppResult<RemoteStatus> {
    remote_set_enabled_inner(&state, enabled).await
}

pub async fn remote_set_internet_inner(state: &Shared, enabled: bool) -> AppResult<RemoteStatus> {
    client::set_internet(state, enabled).await
}

/// Reach (and be reached by) paired devices outside the local network, through public relays. Pairing itself
/// stays local-only.
#[tauri::command]
pub async fn remote_set_internet(state: State<'_, Shared>, enabled: bool) -> AppResult<RemoteStatus> {
    remote_set_internet_inner(&state, enabled).await
}

pub async fn remote_set_device_name_inner(state: &Shared, name: String) -> AppResult<RemoteStatus> {
    client::set_device_name(state, name).await
}

#[tauri::command]
pub async fn remote_set_device_name(state: State<'_, Shared>, name: String) -> AppResult<RemoteStatus> {
    remote_set_device_name_inner(&state, name).await
}

pub async fn remote_start_pairing_inner(state: &Shared, level: Option<AccessLevel>) -> AppResult<PairingCode> {
    state.remote.ensure(state).await?.open_pairing(level.unwrap_or(AccessLevel::Chat))
}

/// Opens a pairing window on this device: the code to type on the other one (2 minutes, 3 attempts).
#[tauri::command]
pub async fn remote_start_pairing(state: State<'_, Shared>, level: Option<AccessLevel>) -> AppResult<PairingCode> {
    remote_start_pairing_inner(&state, level).await
}

pub async fn remote_cancel_pairing_inner(state: &Shared) -> AppResult<()> {
    if let Some(node) = state.remote.node().await {
        node.cancel_pairing();
    }
    Ok(())
}

#[tauri::command]
pub async fn remote_cancel_pairing(state: State<'_, Shared>) -> AppResult<()> {
    remote_cancel_pairing_inner(&state).await
}

/// Neuron instances that accept connections on the local network (starts listening if needed).
#[tauri::command]
pub async fn remote_nearby(state: State<'_, Shared>) -> AppResult<Vec<NearbyDevice>> {
    client::nearby(state.inner()).await
}

/// Stop scanning the local network for nearby devices when no longer needed.
#[tauri::command]
pub async fn remote_stop_scanning(state: State<'_, Shared>) -> AppResult<()> {
    state.remote.stop_scanning(state.inner()).await;
    Ok(())
}

/// Pairs with a nearby device showing `code`; this device can then control it. Returns its name.
#[tauri::command]
pub async fn remote_pair(state: State<'_, Shared>, node_id: String, code: String) -> AppResult<String> {
    client::pair(state.inner(), &node_id, &code, &[], DeviceKind::Desktop).await
}

/// Pairs with a device from its invitation (`neuron-pair:<id>:<code>[@<addr>,...]`).
#[tauri::command]
pub async fn remote_pair_invite(state: State<'_, Shared>, invite: String) -> AppResult<String> {
    client::pair_invite(state.inner(), &invite, DeviceKind::Desktop).await
}

pub async fn remote_devices_inner(state: &Shared) -> AppResult<RemoteDevices> {
    client::devices(state.as_ref()).await
}

#[tauri::command]
pub async fn remote_devices(state: State<'_, Shared>) -> AppResult<RemoteDevices> {
    remote_devices_inner(&state).await
}

pub async fn remote_set_level_inner(state: &Shared, node_id: String, level: AccessLevel) -> AppResult<()> {
    state.db.call(move |c| store::set_client_level(c, &node_id, level)).await
}

/// What a paired client may do on this device (applies to its next request).
#[tauri::command]
pub async fn remote_set_level(state: State<'_, Shared>, node_id: String, level: AccessLevel) -> AppResult<()> {
    remote_set_level_inner(&state, node_id, level).await
}

pub async fn remote_revoke_inner(state: &Shared, node_id: String) -> AppResult<()> {
    let id = node_id.clone();
    state
        .db
        .call(move |c| {
            store::revoke_grants_for_peer(c, &id, now_ms())?;
            store::delete_client(c, &id)
        })
        .await?;
    if let Some(node) = state.remote.node().await {
        node.drop_client(&node_id);
    }
    Ok(())
}

/// A paired client loses access right away (its connections are closed).
#[tauri::command]
pub async fn remote_revoke(state: State<'_, Shared>, node_id: String) -> AppResult<()> {
    remote_revoke_inner(&state, node_id).await
}

pub async fn remote_forget_inner(state: &Shared, node_id: String) -> AppResult<()> {
    client::forget(state, node_id).await
}

/// Enable/disable remote workspace tool execution (files, plus optional shell opt-in) for paired `Full` clients.
pub async fn remote_set_tools_inner(
    state: &Shared,
    enabled: bool,
    scope: WorkspaceScope,
    allow_shell: Option<bool>,
) -> AppResult<RemoteStatus> {
    state
        .db
        .call(move |c| {
            let mut settings = remote::load_settings(c)?;
            settings.allow_remote_tools = enabled;
            settings.remote_tools_scope = scope;
            if let Some(shell) = allow_shell {
                settings.allow_remote_shell = shell;
            } else if !enabled {
                settings.allow_remote_shell = false;
            }
            remote::save_settings(c, &settings)
        })
        .await?;
    events::emit_local(state.events.as_ref(), REMOTE_STATUS_CHANNEL, &());
    client::status(state.as_ref()).await
}

#[tauri::command]
pub async fn remote_set_tools(
    state: State<'_, Shared>,
    enabled: bool,
    scope: WorkspaceScope,
    allow_shell: Option<bool>,
) -> AppResult<RemoteStatus> {
    remote_set_tools_inner(&state, enabled, scope, allow_shell).await
}

/// Active per-chat workspace grants issued by this device to paired AI hosts.
pub async fn remote_list_grants_inner(state: &Shared) -> AppResult<Vec<WorkspaceGrant>> {
    state.db.call(|c| store::list_active_grants(c, now_ms())).await
}

#[tauri::command]
pub async fn remote_list_grants(state: State<'_, Shared>) -> AppResult<Vec<WorkspaceGrant>> {
    remote_list_grants_inner(&state).await
}

/// Issue a scoped grant letting a paired AI host execute workspace tools in `root_cwd` on this device.
pub async fn remote_create_grant_inner(
    state: &Shared,
    peer_node_id: String,
    root_cwd: String,
    scope: Option<WorkspaceScope>,
    read_only: Option<bool>,
) -> AppResult<WorkspaceGrant> {
    if !std::path::Path::new(&root_cwd).is_dir() {
        return Err(AppError::NotFound(crate::tr!("dossier introuvable : {root_cwd}", "folder not found: {root_cwd}")));
    }
    let probe = peer_node_id.clone();
    let host = state
        .db
        .call(move |c| Ok(store::list_hosts(c)?.into_iter().find(|h| h.node_id == probe)))
        .await?
        .ok_or_else(|| AppError::NotFound(crate::tr!("appareil non appairé", "device not paired")))?;
    let grant_id = uuid::Uuid::new_v4().to_string();
    let scope = scope.unwrap_or(WorkspaceScope::ProjectOnly);
    let read_only = read_only.unwrap_or(false);
    let grant = state
        .db
        .call(move |c| {
            store::create_grant(
                c,
                &store::NewWorkspaceGrant {
                    id: &grant_id,
                    peer_node_id: &host.node_id,
                    peer_name: &host.name,
                    root_cwd: &root_cwd,
                    scope,
                    read_only,
                    now: now_ms(),
                },
            )
        })
        .await?;
    events::emit_local(state.events.as_ref(), REMOTE_STATUS_CHANNEL, &());
    Ok(grant)
}

#[tauri::command]
pub async fn remote_create_grant(
    state: State<'_, Shared>,
    peer_node_id: String,
    root_cwd: String,
    scope: Option<WorkspaceScope>,
    read_only: Option<bool>,
) -> AppResult<WorkspaceGrant> {
    remote_create_grant_inner(&state, peer_node_id, root_cwd, scope, read_only).await
}

/// Associate an existing grant with the remote thread id created on the AI host.
#[tauri::command]
pub async fn remote_bind_grant_thread(state: State<'_, Shared>, grant_id: String, thread_id: String) -> AppResult<()> {
    state.db.call(move |c| store::bind_grant_thread(c, &grant_id, &thread_id)).await?;
    events::emit_local(state.events.as_ref(), REMOTE_STATUS_CHANNEL, &());
    Ok(())
}

/// Revoke an active workspace grant right away.
pub async fn remote_revoke_grant_inner(state: &Shared, grant_id: String) -> AppResult<()> {
    state.db.call(move |c| store::revoke_grant(c, &grant_id, now_ms())).await?;
    events::emit_local(state.events.as_ref(), REMOTE_STATUS_CHANNEL, &());
    Ok(())
}

#[tauri::command]
pub async fn remote_revoke_grant(state: State<'_, Shared>, grant_id: String) -> AppResult<()> {
    remote_revoke_grant_inner(&state, grant_id).await
}

/// Revoke every local workspace grant bound to a deleted remote thread.
#[tauri::command]
pub async fn remote_revoke_grants_for_thread(state: State<'_, Shared>, thread_id: String) -> AppResult<()> {
    state.db.call(move |c| store::revoke_grants_for_thread(c, &thread_id, now_ms())).await?;
    events::emit_local(state.events.as_ref(), REMOTE_STATUS_CHANNEL, &());
    Ok(())
}

/// Capabilities advertised by a connected paired host (`None` for hosts older than v0.2.6).
#[tauri::command]
pub async fn remote_host_capabilities(
    state: State<'_, Shared>,
    device: String,
) -> AppResult<Option<RemoteCapabilities>> {
    let node = client::host_node(&state, &device).await?;
    match node.call(&device, RpcRequest { method: "remote_capabilities".into(), args: Value::Null }).await {
        Ok(val) => Ok(serde_json::from_value(val).ok()),
        Err(_) => Ok(None),
    }
}

/// Relay one workspace operation from `neuron --mcp-remote` (over `control.rs`) to the chat's target device.
pub async fn execute_remote_workspace_op(state: &Shared, thread_id: &str, op: WorkspaceOp) -> AppResult<Value> {
    let (ws, permission_mode) = state.agents.active_workspace(thread_id).ok_or_else(|| {
        AppError::Invalid(crate::tr!(
            "aucune session distante active pour ce chat",
            "no active cross-device session for this chat"
        ))
    })?;
    let read_only = permission_mode == "plan";
    let timeout = match &op {
        WorkspaceOp::Run { timeout_secs, .. } => Duration::from_secs(timeout_secs.unwrap_or(60).clamp(1, 300) + 15),
        _ => Duration::from_secs(90),
    };
    let node = state.remote.ensure(state).await?;
    let req = RpcRequest {
        method: "workspace_op".into(),
        args: json!({
            "rootCwd": ws.target.cwd,
            "grantId": ws.grant_id,
            "readOnly": read_only,
            "op": op,
        }),
    };
    let value = node.call_peer(&ws.target.device_id, req, timeout).await?;
    let result: WorkspaceOpResult = serde_json::from_value(value)?;
    if let Some(change) = result.change {
        state.agents.push_remote_change(thread_id, change);
    }
    Ok(json!({ "text": result.text, "isError": result.is_error }))
}

/// This device stops controlling a host.
#[tauri::command]
pub async fn remote_forget(state: State<'_, Shared>, node_id: String) -> AppResult<()> {
    remote_forget_inner(&state, node_id).await
}

/// A command run on a paired host (same name and arguments as the local `invoke`); its result as JSON.
#[tauri::command]
pub async fn remote_call(
    state: State<'_, Shared>,
    device: String,
    method: String,
    args: Option<Value>,
) -> AppResult<Value> {
    client::call(state.inner(), &device, method, args).await
}

/// Files attached on this device to a message for a chat of a paired host: copied there (like a pasted file);
/// returns the host's copies, to send with the message.
#[tauri::command]
pub async fn remote_upload_attachments(
    state: State<'_, Shared>,
    device: String,
    attachments: Vec<Attachment>,
) -> AppResult<Vec<Attachment>> {
    client::upload_attachments(state.inner(), &device, attachments).await
}

/// Files of a chat on a paired host, copied into a local cache once so the chat displays them.
#[tauri::command]
pub async fn remote_fetch_attachments(
    state: State<'_, Shared>,
    device: String,
    thread_id: String,
    attachments: Vec<Attachment>,
) -> AppResult<Vec<Attachment>> {
    client::fetch_attachments(state.inner(), &device, &thread_id, attachments).await
}
