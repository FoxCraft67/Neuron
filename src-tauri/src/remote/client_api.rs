//! What a device does to control its paired hosts: status, pairing, calls, files. Shared by the desktop app's
//! commands (`crate::commands::remote`) and the phone app (`crate::client`), through [`RemoteCtx`].

use std::net::SocketAddr;
use std::sync::Arc;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ts_rs::TS;

use super::node::{NearbyDevice, Node};
use super::pairing::{self, PairingCode};
use super::protocol::{DeviceKind, RpcRequest};
use super::{RemoteCtx, RemoteSettings, load_settings, save_settings};
use crate::attachments::{self, Attachment, SharedFile};
use crate::db::remote::{self as store, RemoteClient, RemoteHost};
use crate::error::{AppError, AppResult};
use crate::util::now_ms;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteStatus {
    pub settings: RemoteSettings,
    /// This device's id (public key), once the endpoint has started.
    pub node_id: Option<String>,
    /// The endpoint is running (hosting and/or controlling devices).
    pub running: bool,
    /// UDP port the endpoint is listening on (useful for firewall rules when hosting).
    pub port: Option<u16>,
    /// Open pairing code (host side).
    pub pairing: Option<PairingCode>,
    /// Invitation (id + code) of the open pairing window, when it accepts devices outside the local network.
    pub invite: Option<String>,
    /// Invitation of the open pairing window with this device's direct addresses (any network mode), for a phone.
    #[serde(default)]
    pub pairing_link: Option<String>,
    /// SVG QR code of [`Self::pairing_link`], scanned by a phone.
    #[serde(default)]
    pub invite_qr_svg: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteDevices {
    /// Devices allowed to control this one.
    pub clients: Vec<RemoteClient>,
    /// Devices this one controls.
    pub hosts: Vec<RemoteHost>,
}

pub async fn status<C: RemoteCtx>(ctx: &C) -> AppResult<RemoteStatus> {
    let settings = ctx.db().call(|c| load_settings(c)).await?;
    let node = ctx.remote().node().await;
    let invite = node.as_ref().and_then(|n| n.invite());
    let pairing_link = node.as_ref().and_then(|n| n.pairing_link());
    let invite_qr_svg = pairing_link.as_deref().and_then(|link| pairing::qr_svg(link).ok());
    Ok(RemoteStatus {
        settings,
        node_id: node.as_ref().map(|n| n.id().to_string()),
        running: node.is_some(),
        port: node.as_ref().and_then(|n| n.port()),
        pairing: node.as_ref().and_then(|n| n.pairing()),
        invite,
        pairing_link,
        invite_qr_svg,
    })
}

/// Changes the settings, then restarts the endpoint to match them.
pub async fn update_settings<C: RemoteCtx>(
    ctx: &Arc<C>,
    change: impl FnOnce(&mut RemoteSettings) + Send + 'static,
) -> AppResult<RemoteStatus> {
    ctx.db()
        .call(move |c| {
            let mut settings = load_settings(c)?;
            change(&mut settings);
            save_settings(c, &settings)
        })
        .await?;
    ctx.remote().sync(ctx).await?;
    status(ctx.as_ref()).await
}

pub async fn set_internet<C: RemoteCtx>(ctx: &Arc<C>, enabled: bool) -> AppResult<RemoteStatus> {
    update_settings(ctx, move |s| s.internet = enabled).await
}

pub async fn set_device_name<C: RemoteCtx>(ctx: &Arc<C>, name: String) -> AppResult<RemoteStatus> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::Invalid(crate::tr!("le nom est requis", "the name is required")));
    }
    update_settings(ctx, move |s| s.device_name = name).await
}

/// Neuron instances that accept connections on the local network (starts listening if needed).
pub async fn nearby<C: RemoteCtx>(ctx: &Arc<C>) -> AppResult<Vec<NearbyDevice>> {
    Ok(ctx.remote().ensure(ctx).await?.nearby())
}

/// Pairs with a host showing `code` (reached at `direct_addrs` too, when known); returns its name.
pub async fn pair<C: RemoteCtx>(
    ctx: &Arc<C>,
    node_id: &str,
    code: &str,
    direct_addrs: &[SocketAddr],
    kind: DeviceKind,
) -> AppResult<String> {
    let node = ctx.remote().ensure(ctx).await?;
    node.add_direct_addrs(node_id, direct_addrs)?;
    let name = node.pair(node_id, code, kind).await?;
    // Connect right away: its chats and events show up without waiting.
    if let Err(err) = node.connect_host(node_id).await {
        tracing::debug!(%err, "remote: first connection after pairing failed");
    }
    Ok(name)
}

/// Pairs from an invitation (`neuron-pair:<id>:<code>[@<addr>,...]`, typed or scanned). Without direct addresses,
/// needs this device to be reachable outside the local network (the host is found through the address directory).
pub async fn pair_invite<C: RemoteCtx>(ctx: &Arc<C>, invite: &str, kind: DeviceKind) -> AppResult<String> {
    let (node_id, code, addrs) = pairing::parse_invite(invite)?;
    let internet = ctx.db().call(|c| load_settings(c)).await?.internet;
    if !internet && addrs.is_empty() {
        return Err(AppError::Invalid(crate::tr!(
            "active « Accessible hors du réseau local » sur cet appareil pour appairer avec une invitation",
            "turn on “Reachable outside the local network” on this device to pair with an invitation"
        )));
    }
    pair(ctx, &node_id, &code, &addrs, kind).await
}

pub async fn devices<C: RemoteCtx>(ctx: &C) -> AppResult<RemoteDevices> {
    let (mut clients, mut hosts) = ctx.db().call(|c| Ok((store::list_clients(c)?, store::list_hosts(c)?))).await?;
    if let Some(node) = ctx.remote().node().await {
        let (live_clients, live_hosts) = (node.connected_clients(), node.connected_hosts());
        for c in &mut clients {
            c.connected = live_clients.contains(&c.node_id);
        }
        for h in &mut hosts {
            h.connected = live_hosts.contains(&h.node_id);
            h.path = node.host_path(&h.node_id);
        }
    }
    Ok(RemoteDevices { clients, hosts })
}

/// This device stops controlling a host.
pub async fn forget<C: RemoteCtx>(ctx: &Arc<C>, node_id: String) -> AppResult<()> {
    let id = node_id.clone();
    ctx.db()
        .call(move |c| {
            store::revoke_grants_for_peer(c, &id, now_ms())?;
            store::delete_host(c, &id)
        })
        .await?;
    if let Some(node) = ctx.remote().node().await {
        node.drop_host(&node_id);
    }
    ctx.remote().sync(ctx).await?;
    Ok(())
}

/// The node, for a device this one controls (never dials an id that was not paired).
pub async fn host_node<C: RemoteCtx>(ctx: &Arc<C>, device: &str) -> AppResult<Arc<Node>> {
    let probe = device.to_string();
    let paired = ctx.db().call(move |c| Ok(store::list_hosts(c)?.iter().any(|h| h.node_id == probe))).await?;
    if !paired {
        return Err(AppError::NotFound(crate::tr!("appareil non appairé", "device not paired")));
    }
    ctx.remote().ensure(ctx).await
}

/// A command run on a paired host (same name and arguments as the local `invoke`); its result as JSON.
pub async fn call<C: RemoteCtx>(ctx: &Arc<C>, device: &str, method: String, args: Option<Value>) -> AppResult<Value> {
    let node = host_node(ctx, device).await?;
    node.call(device, RpcRequest { method, args: args.unwrap_or(Value::Null) }).await
}

/// Files attached on this device to a message for a chat of a paired host: copied there (like a pasted file);
/// returns the host's copies, to send with the message.
pub async fn upload_attachments<C: RemoteCtx>(
    ctx: &Arc<C>,
    device: &str,
    list: Vec<Attachment>,
) -> AppResult<Vec<Attachment>> {
    let node = host_node(ctx, device).await?;
    let root = attachments::root(ctx.data_dir());
    let mut uploaded = Vec::new();
    for a in attachments::validate(&root, &list)? {
        if a.size > attachments::MAX_SHARED {
            let max = attachments::MAX_SHARED / 1_048_576;
            return Err(AppError::Invalid(crate::tr!(
                "{} : trop lourd pour un autre appareil (max {max} Mo)",
                "{}: too large for another device (max {max} MB)",
                a.name
            )));
        }
        let data = base64::engine::general_purpose::STANDARD.encode(tokio::fs::read(&a.path).await?);
        let args = json!({ "name": a.name, "mime": a.mime, "data": data });
        let copy = node.call(device, RpcRequest { method: "paste_attachment".into(), args }).await?;
        uploaded.push(serde_json::from_value(copy)?);
    }
    Ok(uploaded)
}

/// Files of a chat on a paired host (attachments, images its agent made), copied into a local cache once so the
/// chat displays them. A file the host refuses or can't send is left out.
pub async fn fetch_attachments<C: RemoteCtx>(
    ctx: &Arc<C>,
    device: &str,
    thread_id: &str,
    list: Vec<Attachment>,
) -> AppResult<Vec<Attachment>> {
    let node = host_node(ctx, device).await?;
    // Inside the attachments folder: the webview may load it (asset protocol scope).
    let cache = attachments::root(ctx.data_dir()).join("remote").join(device.get(..16).unwrap_or(device));
    let mut local = Vec::new();
    for a in list {
        let key = blake3::hash(a.path.as_bytes()).to_hex();
        let path = cache.join(&key.as_str()[..16]).join(attachments::safe_name(&a.name));
        if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
            let args = json!({ "threadId": thread_id, "path": a.path });
            let fetched = node.call(device, RpcRequest { method: "read_attachment".into(), args }).await;
            let file: SharedFile = match fetched.and_then(|v| Ok(serde_json::from_value(v)?)) {
                Ok(file) => file,
                Err(err) => {
                    tracing::debug!(%err, name = %a.name, "remote: attachment not fetched");
                    continue;
                }
            };
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(file.data) else { continue };
            if let Some(dir) = path.parent() {
                tokio::fs::create_dir_all(dir).await?;
            }
            tokio::fs::write(&path, bytes).await?;
        }
        local.push(Attachment { path: path.display().to_string(), ..a });
    }
    Ok(local)
}
