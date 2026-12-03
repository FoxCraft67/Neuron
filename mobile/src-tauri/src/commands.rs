//! Commands of the phone app: same names and arguments as the desktop app's, so that `src/lib/ipc.ts` works as is.
//! This device has no chats or projects of its own: their lists are empty and everything goes to the hosts.

use neuron_lib::attachments::{self, Attachment};
use neuron_lib::client::MobileShared;
use neuron_lib::error::AppResult;
use neuron_lib::release::{self, MobileUpdateInfo};
use neuron_lib::remote::client_api::{self as client, RemoteDevices, RemoteStatus};
use neuron_lib::remote::node::NearbyDevice;
use neuron_lib::remote::protocol::DeviceKind;
use serde_json::Value;
use tauri::{AppHandle, State};

#[tauri::command]
pub async fn remote_status(state: State<'_, MobileShared>) -> AppResult<RemoteStatus> {
    client::status(state.inner().as_ref()).await
}

#[tauri::command]
pub async fn remote_set_internet(
    state: State<'_, MobileShared>,
    enabled: bool,
) -> AppResult<RemoteStatus> {
    client::set_internet(state.inner(), enabled).await
}

#[tauri::command]
pub async fn remote_set_device_name(
    state: State<'_, MobileShared>,
    name: String,
) -> AppResult<RemoteStatus> {
    client::set_device_name(state.inner(), name).await
}

#[tauri::command]
pub async fn remote_nearby(state: State<'_, MobileShared>) -> AppResult<Vec<NearbyDevice>> {
    client::nearby(state.inner()).await
}

#[tauri::command]
pub async fn remote_pair(
    state: State<'_, MobileShared>,
    node_id: String,
    code: String,
) -> AppResult<String> {
    client::pair(state.inner(), &node_id, &code, &[], DeviceKind::Phone).await
}

/// Typed, pasted or scanned (QR code of the host's pairing window).
#[tauri::command]
pub async fn remote_pair_invite(
    state: State<'_, MobileShared>,
    invite: String,
) -> AppResult<String> {
    client::pair_invite(state.inner(), &invite, DeviceKind::Phone).await
}

#[tauri::command]
pub async fn remote_devices(state: State<'_, MobileShared>) -> AppResult<RemoteDevices> {
    client::devices(state.inner().as_ref()).await
}

#[tauri::command]
pub async fn remote_forget(state: State<'_, MobileShared>, node_id: String) -> AppResult<()> {
    client::forget(state.inner(), node_id).await
}

#[tauri::command]
pub async fn remote_call(
    state: State<'_, MobileShared>,
    device: String,
    method: String,
    args: Option<Value>,
) -> AppResult<Value> {
    client::call(state.inner(), &device, method, args).await
}

#[tauri::command]
pub async fn remote_upload_attachments(
    state: State<'_, MobileShared>,
    device: String,
    attachments: Vec<Attachment>,
) -> AppResult<Vec<Attachment>> {
    client::upload_attachments(state.inner(), &device, attachments).await
}

#[tauri::command]
pub async fn remote_fetch_attachments(
    state: State<'_, MobileShared>,
    device: String,
    thread_id: String,
    attachments: Vec<Attachment>,
) -> AppResult<Vec<Attachment>> {
    client::fetch_attachments(state.inner(), &device, &thread_id, attachments).await
}

/// A photo or a file picked on the phone, saved here before being sent to the host with the message.
#[tauri::command]
pub async fn paste_attachment(
    state: State<'_, MobileShared>,
    name: String,
    mime: String,
    data: String,
) -> AppResult<Attachment> {
    let root = attachments::root(&state.data_dir);
    tokio::task::spawn_blocking(move || attachments::save_base64(&root, &name, &mime, &data))
        .await?
}

/// No chats on the phone itself (the merged lists only show the hosts').
#[tauri::command]
pub fn list_threads() -> Vec<Value> {
    Vec::new()
}

#[tauri::command]
pub fn list_projects() -> Vec<Value> {
    Vec::new()
}

#[tauri::command]
pub fn running_threads() -> Vec<String> {
    Vec::new()
}

/// Back on screen (or the network changed): reconnect the paired hosts now instead of at the next periodic try;
/// the webview then reloads its lists.
#[tauri::command]
pub async fn reconnect(state: State<'_, MobileShared>) -> AppResult<()> {
    let Some(node) = state.remote.sync(state.inner()).await? else {
        return Ok(());
    };
    let hosts = state
        .db
        .call(|c| neuron_lib::db::remote::list_hosts(c))
        .await?;
    let connected = node.connected_hosts();
    for host in hosts
        .into_iter()
        .filter(|h| !connected.contains(&h.node_id))
    {
        if let Err(err) = node.connect_host(&host.node_id).await {
            tracing::debug!(%err, host = %host.name, "paired host not reachable");
        }
    }
    Ok(())
}

/// Checks GitHub's latest release for a newer Android APK.
#[tauri::command]
pub async fn check_update(app: AppHandle) -> AppResult<MobileUpdateInfo> {
    let current = app.package_info().version.to_string();
    release::check_mobile(&current).await
}
