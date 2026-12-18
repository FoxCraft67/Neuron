//! Commands of the phone app: same names and arguments as the desktop app's, so that `src/lib/ipc.ts` works as is.
//! This device has no chats or projects of its own: their lists are empty and everything goes to the hosts.

use std::path::Path;

use neuron_lib::attachments::{self, Attachment};
use neuron_lib::client::MobileShared;
use neuron_lib::error::{AppError, AppResult};
use neuron_lib::release::{self, MobileInstallOutcome, MobileUpdateInfo};
use neuron_lib::remote::client_api::{self as client, RemoteDevices, RemoteStatus};
use neuron_lib::remote::node::NearbyDevice;
use neuron_lib::remote::protocol::DeviceKind;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_apk_installer::ApkInstallerExt;
use tauri_plugin_mobile_attachments::{self as mobile_attachments, MobileAttachmentsExt};
use tauri_plugin_opener::OpenerExt;

/// Progress of the APK download ([`release::MobileUpdateProgress`]).
const UPDATE_PROGRESS_EVENT: &str = "mobile-update://progress";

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

fn too_large_error(name: &str) -> AppError {
    let max = attachments::MAX_SHARED / 1_048_576;
    AppError::Invalid(neuron_lib::tr!(
        "{name} : trop lourd pour un autre appareil (max {max} Mo)",
        "{name}: too large for another device (max {max} MB)"
    ))
}

fn import_one(
    app: &AppHandle,
    root: &Path,
    pasted_cache: Option<&Path>,
    raw: &str,
) -> AppResult<Attachment> {
    if raw.starts_with("content://") {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir = root.join(&id);
        std::fs::create_dir_all(&dir)?;
        let staging = dir.join(".incoming");
        let copied = match app
            .mobile_attachments()
            .copy_uri(raw, &staging, attachments::MAX_SHARED)
        {
            Ok(meta) => meta,
            Err(mobile_attachments::Error::TooLarge(name)) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(too_large_error(&name));
            }
            Err(err) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(AppError::Invalid(err.to_string()));
            }
        };
        let result = attachments::finalize_staged(
            root,
            id,
            &staging,
            &copied.name,
            Some(&copied.mime),
            copied.size,
        );
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        return result;
    }

    let local_str = raw.strip_prefix("file://").unwrap_or(raw);
    let local = Path::new(local_str);
    let pasted_parent = pasted_cache.and_then(|cache| {
        let cache_canon = std::fs::canonicalize(cache).ok()?;
        let local_canon = std::fs::canonicalize(local).ok()?;
        let parent = local_canon.parent()?;
        (local_canon.starts_with(&cache_canon)
            && parent != cache_canon
            && parent.starts_with(&cache_canon))
        .then(|| parent.to_path_buf())
    });
    let result = match std::fs::metadata(local) {
        Ok(meta) if meta.is_file() && meta.len() > attachments::MAX_SHARED => {
            let name = local
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(local_str);
            Err(too_large_error(name))
        }
        _ => attachments::import_file(root, local),
    };
    if let Some(parent) = pasted_parent {
        let _ = std::fs::remove_dir_all(parent);
    }
    result
}

/// Files picked from the phone (Android `content://` URIs) or staged from the keyboard clipboard,
/// saved locally before being uploaded to the paired host with the message.
#[tauri::command]
pub async fn import_attachments(
    app: AppHandle,
    state: State<'_, MobileShared>,
    paths: Vec<String>,
) -> AppResult<Vec<Attachment>> {
    let root = attachments::root(&state.data_dir);
    let pasted_cache = app
        .path()
        .app_cache_dir()
        .ok()
        .map(|d| d.join("pasted-media"));
    tokio::task::spawn_blocking(move || {
        paths
            .iter()
            .map(|raw| import_one(&app, &root, pasted_cache.as_deref(), raw))
            .collect()
    })
    .await?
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

#[tauri::command]
pub async fn remote_host_capabilities(
    state: State<'_, MobileShared>,
    device: String,
) -> AppResult<neuron_lib::remote::workspace::RemoteCapabilities> {
    let val = client::call(state.inner(), &device, "remote_capabilities".into(), None).await?;
    serde_json::from_value(val)
        .map_err(|err| AppError::Invalid(format!("remote_capabilities: {err}")))
}

#[tauri::command]
pub async fn remote_stop_scanning(state: State<'_, MobileShared>) -> AppResult<()> {
    state.remote.stop_scanning(state.inner()).await;
    Ok(())
}

#[tauri::command]
pub fn open_link(app: AppHandle, target: String) -> AppResult<()> {
    let trimmed = target.trim();
    let parsed = tauri::Url::parse(trimmed).ok();
    let allowed = parsed
        .as_ref()
        .is_some_and(|u| matches!(u.scheme(), "https" | "http" | "mailto"));
    if !allowed {
        return Err(AppError::Invalid(neuron_lib::tr!(
            "lien non pris en charge sur téléphone",
            "link not supported on phone"
        )));
    }
    app.opener()
        .open_url(trimmed, None::<&str>)
        .map_err(|err| AppError::Other(err.to_string()))
}

#[tauri::command]
pub fn frontend_log(level: String, message: String) {
    let capped: String = message.chars().take(4000).collect();
    match level.as_str() {
        "error" => tracing::error!(target: "frontend", "{capped}"),
        "warn" => tracing::warn!(target: "frontend", "{capped}"),
        _ => tracing::info!(target: "frontend", "{capped}"),
    }
}

/// Back on screen (or the network changed): notify iroh of any network change, probe cached connections
/// to evict half-open zombies, and reconnect paired hosts in parallel.
#[tauri::command]
pub async fn reconnect(state: State<'_, MobileShared>) -> AppResult<()> {
    let Some(node) = state.remote.sync(state.inner()).await? else {
        return Ok(());
    };
    node.network_change().await;
    let hosts = state
        .db
        .call(|c| neuron_lib::db::remote::list_hosts(c))
        .await?;
    let connected = node.connected_hosts();
    let mut set = tokio::task::JoinSet::new();
    for host in hosts {
        let node = std::sync::Arc::clone(&node);
        let was_connected = connected.contains(&host.node_id);
        set.spawn(async move {
            if was_connected && node.probe_host(&host.node_id).await {
                return;
            }
            if let Err(err) = node.connect_host(&host.node_id).await {
                tracing::debug!(%err, host = %host.name, "paired host not reachable");
            }
        });
    }
    while set.join_next().await.is_some() {}
    Ok(())
}

/// Checks GitHub's latest release for a newer Android APK.
#[tauri::command]
pub async fn check_update(app: AppHandle) -> AppResult<MobileUpdateInfo> {
    let current = app.package_info().version.to_string();
    release::check_mobile(&current).await
}

/// Downloads the APK of a newer release and hands it to Android (installed in place, no file to open by hand).
/// Nothing is downloaded while Neuron may not install apps: the screen first asks for that permission.
#[tauri::command]
pub async fn install_update(app: AppHandle, apk_url: String) -> AppResult<MobileInstallOutcome> {
    if !release::is_trusted_apk_url(&apk_url) {
        return Err(AppError::Invalid(neuron_lib::tr!(
            "adresse de mise à jour refusée : {apk_url}",
            "update address refused: {apk_url}"
        )));
    }
    if !can_install_updates(app.clone()).await? {
        return Ok(MobileInstallOutcome::NeedsPermission);
    }
    let apk = app
        .path()
        .app_cache_dir()?
        .join("update")
        .join("Neuron.apk");
    let progress = app.clone();
    release::download_apk(&apk_url, &apk, move |p| {
        let _ = progress.emit(UPDATE_PROGRESS_EVENT, p);
    })
    .await?;
    let installer = app.clone();
    tokio::task::spawn_blocking(move || installer.apk_installer().install(&apk))
        .await?
        .map_err(|e| {
            AppError::Other(neuron_lib::tr!(
                "installation impossible : {e}",
                "could not install: {e}"
            ))
        })?;
    Ok(MobileInstallOutcome::Started)
}

/// Whether Android lets Neuron install its updates ("Install unknown apps"); always false off Android.
#[tauri::command]
pub async fn can_install_updates(app: AppHandle) -> AppResult<bool> {
    tokio::task::spawn_blocking(move || app.apk_installer().can_install())
        .await?
        .map_err(|e| AppError::Other(e.to_string()))
}

/// Opens Android's "Install unknown apps" switch for Neuron.
#[tauri::command]
pub async fn open_install_settings(app: AppHandle) -> AppResult<()> {
    tokio::task::spawn_blocking(move || app.apk_installer().open_settings())
        .await?
        .map_err(|e| AppError::Other(e.to_string()))
}
