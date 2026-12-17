//! Control the chats of other devices running Neuron, without any central server.
//!
//! Each instance has an iroh endpoint identified by a public key (`<data_dir>/remote.key`). Devices find each
//! other on the local network (mDNS), pair once with a 6-digit code ([`pairing`]), then a paired *client* sends the
//! host the same commands as the local frontend ([`dispatch`], checked against its [`AccessLevel`]) and receives
//! the host's events ([`hub`]). Local network only for now: no relay, no DNS, no traffic leaves the LAN.
//!
//! Nothing runs until it is needed: the endpoint starts when access from other devices is enabled, when this
//! device controls a paired host, or when the user looks for nearby devices.

pub mod client_api;
#[cfg(feature = "desktop")]
pub mod dispatch;
pub mod hub;
#[cfg(feature = "desktop")]
pub mod mcp;
pub mod mdns;
pub mod node;
pub mod pairing;
pub mod protocol;
#[cfg(feature = "desktop")]
pub mod workspace;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use iroh::SecretKey;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

#[cfg(feature = "desktop")]
use crate::db::remote::AccessLevel;
use crate::db::{Db, remote as store};
use crate::error::{AppError, AppResult};
use crate::events::{self, EventSink};
#[cfg(feature = "desktop")]
use crate::state::AppState;
use crate::util::now_ms;
use node::{Backend, BoxFut, Node, NodeConfig};
#[cfg(feature = "desktop")]
use protocol::DeviceKind;
use protocol::{RpcRequest, WireEvent};

/// Host events, re-emitted to this device's frontend.
pub const REMOTE_EVENT_CHANNEL: &str = "remote://event";
/// Paired devices, connections, nearby devices or pairing window changed.
pub const REMOTE_STATUS_CHANNEL: &str = "remote://status";
const SETTINGS_KEY: &str = "remote.settings";
const KEY_FILE: &str = "remote.key";

/// Settings of the feature (own key in `settings`, changed only through the `remote_*` commands).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct RemoteSettings {
    /// Other devices may pair with and control this one.
    pub enabled: bool,
    /// Name shown to the other devices.
    pub device_name: String,
    /// Reachable / reaching paired devices outside the local network (public relays + address directory).
    pub internet: bool,
    /// Paired `Full` clients may run remote workspace tools (files) on this device.
    pub allow_remote_tools: bool,
    /// Folder scope for remote workspace tools on this device.
    pub remote_tools_scope: store::WorkspaceScope,
    /// Explicit opt-in allowing remote shell execution (`WorkspaceOp::Run`) on this device.
    #[serde(default)]
    pub allow_remote_shell: bool,
}

impl Default for RemoteSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            device_name: default_device_name(),
            internet: false,
            allow_remote_tools: false,
            remote_tools_scope: store::WorkspaceScope::ProjectOnly,
            allow_remote_shell: false,
        }
    }
}

/// The machine's name (`COMPUTERNAME`, `/etc/hostname`…), else « Neuron ».
pub fn default_device_name() -> String {
    let from_env = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok();
    let from_file = || std::fs::read_to_string("/etc/hostname").ok();
    from_env
        .or_else(from_file)
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Neuron".into())
}

pub fn load_settings(conn: &Connection) -> AppResult<RemoteSettings> {
    Ok(crate::db::settings::get(conn, SETTINGS_KEY)?.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default())
}

/// Whether the settings were ever saved on this device (first launch otherwise).
pub fn settings_saved(conn: &Connection) -> AppResult<bool> {
    Ok(crate::db::settings::get(conn, SETTINGS_KEY)?.is_some())
}

pub fn save_settings(conn: &Connection, settings: &RemoteSettings) -> AppResult<()> {
    crate::db::settings::set(conn, SETTINGS_KEY, &serde_json::to_value(settings)?)
}

/// This device's identity, created on first use. Whoever has this file can pass for this device: it stays in the
/// app's data folder, readable by the user only on Unix.
fn load_or_create_secret(data_dir: &Path) -> AppResult<SecretKey> {
    use std::io::{ErrorKind, Write};
    let path = data_dir.join(KEY_FILE);
    match std::fs::read(&path) {
        Ok(bytes) => {
            if let Ok(bytes) = <[u8; 32]>::try_from(bytes.as_slice()) {
                return Ok(SecretKey::from_bytes(&bytes));
            }
            return Err(AppError::Other(crate::tr!(
                "fichier de clé distant corrompu : {}",
                "corrupted remote key file: {}",
                path.display()
            )));
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    let secret = SecretKey::generate();
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&path)?;
    file.write_all(&secret.to_bytes())?;
    file.sync_all()?;
    Ok(secret)
}

/// Payload of [`REMOTE_EVENT_CHANNEL`]: an event of a paired host.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteEventPayload {
    /// Host's node id.
    pub device: String,
    /// Original channel (`agent://event`…).
    pub channel: String,
    #[ts(type = "unknown")]
    pub payload: Value,
}

/// What the remote layer needs from the app that runs it: the desktop app (`AppState`: hosts and controls devices)
/// or the phone app (`crate::client::MobileState`: only controls paired hosts).
pub trait RemoteCtx: Send + Sync + Sized + 'static {
    fn db(&self) -> &Db;
    fn events(&self) -> &dyn EventSink;
    fn remote(&self) -> &Remote;
    /// Folder of the attachments and of their copies fetched from hosts.
    fn data_dir(&self) -> &Path;
    /// Answers the paired clients' requests and receives the hosts' events.
    fn backend(self: &Arc<Self>) -> Arc<dyn Backend>;
    /// Whether this app may host other devices (never on a phone).
    fn can_host(&self) -> bool {
        true
    }
}

/// The feature's state, kept in the app's state ([`RemoteCtx::remote`]).
pub struct Remote {
    data_dir: PathBuf,
    node: tokio::sync::Mutex<Option<Arc<Node>>>,
    /// The user looked for nearby devices: keep the endpoint running for this session.
    scanning: AtomicBool,
}

impl Remote {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir, node: tokio::sync::Mutex::new(None), scanning: AtomicBool::new(false) }
    }

    /// The running node, if any.
    pub async fn node(&self) -> Option<Arc<Node>> {
        self.node.lock().await.clone()
    }

    /// Starts, restarts or stops the endpoint to match the settings and paired devices.
    pub async fn sync<C: RemoteCtx>(&self, ctx: &Arc<C>) -> AppResult<Option<Arc<Node>>> {
        let (mut settings, hosts) = ctx.db().call(|c| Ok((load_settings(c)?, store::list_hosts(c)?.len()))).await?;
        settings.enabled &= ctx.can_host();
        let needed = settings.enabled || hosts > 0 || self.scanning.load(Ordering::Relaxed);
        let mut slot = self.node.lock().await;
        if let Some(node) = slot.as_ref() {
            if needed
                && node.is_hosting() == settings.enabled
                && node.is_internet() == settings.internet
                && node.name() == node::clean_name(&settings.device_name)
            {
                return Ok(Some(Arc::clone(node)));
            }
        }
        if let Some(old) = slot.take() {
            old.shutdown().await;
        }
        if needed {
            let secret = load_or_create_secret(&self.data_dir)?;
            let config = NodeConfig {
                secret,
                name: settings.device_name.clone(),
                hosting: settings.enabled,
                mdns: true,
                fixed_port: settings.enabled,
                internet: settings.internet,
            };
            let node = Node::start(config, ctx.backend(), hub::sender()).await?;
            tracing::info!(
                id = %node.id().fmt_short(),
                hosting = settings.enabled,
                port = ?node.port(),
                "remote: endpoint started"
            );
            spawn_reconnect(ctx, &node);
            *slot = Some(node);
        }
        events::emit_local(ctx.events(), REMOTE_STATUS_CHANNEL, &());
        Ok(slot.clone())
    }

    /// The node, started if needed (looking for devices, pairing, calling a host).
    pub async fn ensure<C: RemoteCtx>(&self, ctx: &Arc<C>) -> AppResult<Arc<Node>> {
        self.scanning.store(true, Ordering::Relaxed);
        self.sync(ctx).await?.ok_or_else(|| AppError::Other("remote endpoint not started".into()))
    }

    /// Stops nearby scanning and shuts down the endpoint if no paired hosts or hosting require it.
    pub async fn stop_scanning<C: RemoteCtx>(&self, ctx: &Arc<C>) {
        if self.scanning.swap(false, Ordering::Relaxed) {
            let _ = self.sync(ctx).await;
        }
    }

    pub async fn shutdown(&self) {
        if let Some(node) = self.node.lock().await.take() {
            node.shutdown().await;
        }
    }
}

/// How often paired hosts that are not connected are tried again (no mDNS announcement outside the LAN).
const RECONNECT_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// Keeps the paired hosts connected: right away, then every [`RECONNECT_EVERY`] for those that are not.
fn spawn_reconnect<C: RemoteCtx>(ctx: &Arc<C>, node: &Arc<Node>) {
    let weak_state = Arc::downgrade(ctx);
    let weak = Arc::downgrade(node);
    node.spawn(async move {
        loop {
            let Some(node) = weak.upgrade() else { break };
            let Some(state) = weak_state.upgrade() else { break };
            let hosts = state.db().call(|c| store::list_hosts(c)).await.unwrap_or_default();
            let connected = node.connected_hosts();
            let dials = hosts.into_iter().filter(|h| !connected.contains(&h.node_id)).map(|host| {
                let node = Arc::clone(&node);
                async move {
                    if let Err(err) = node.connect_host(&host.node_id).await {
                        tracing::debug!(%err, host = %host.name, "remote: paired host not reachable");
                    }
                }
            });
            futures_util::future::join_all(dials).await;
            drop(node);
            drop(state);
            tokio::time::sleep(RECONNECT_EVERY).await;
        }
    });
}

/// Starts the endpoint in the background when the feature is in use (never blocks the startup).
pub fn spawn_start<C: RemoteCtx>(ctx: &Arc<C>) {
    let state = Arc::clone(ctx);
    tauri::async_runtime::spawn(async move {
        if let Err(err) = state.remote().sync(&state).await {
            tracing::warn!(%err, "remote: endpoint not started");
        }
    });
}

/// Client side of a [`Backend`] (this device controls paired hosts): SQLite for the paired hosts, EventSink for the
/// UI. Used as is by the phone app, which hosts nobody: requests from other devices are refused.
pub struct ClientBackend<C: RemoteCtx> {
    ctx: Weak<C>,
}

impl<C: RemoteCtx> ClientBackend<C> {
    pub fn new(ctx: &Arc<C>) -> Self {
        Self { ctx: Arc::downgrade(ctx) }
    }

    fn ctx(&self) -> Option<Arc<C>> {
        self.ctx.upgrade()
    }
}

fn not_hosting() -> AppError {
    AppError::Invalid(crate::tr!("cet appareil n'accepte pas d'autres appareils", "this device does not host others"))
}

impl<C: RemoteCtx> Backend for ClientBackend<C> {
    fn client_level(&self, _client: String) -> BoxFut<Option<store::AccessLevel>> {
        Box::pin(async { None })
    }

    fn is_paired_host(&self, host: String) -> BoxFut<bool> {
        let ctx = self.ctx();
        Box::pin(async move {
            let Some(ctx) = ctx else { return false };
            ctx.db().call(move |c| store::has_host(c, &host)).await.unwrap_or(false)
        })
    }

    fn call(&self, _client: String, _level: store::AccessLevel, _request: RpcRequest) -> BoxFut<AppResult<Value>> {
        Box::pin(async { Err(not_hosting()) })
    }

    fn client_paired(
        &self,
        _client: String,
        _name: String,
        _kind: protocol::DeviceKind,
        _level: store::AccessLevel,
    ) -> BoxFut<AppResult<()>> {
        Box::pin(async { Err(not_hosting()) })
    }

    fn host_paired(&self, host: String, name: String) -> BoxFut<AppResult<()>> {
        let ctx = self.ctx();
        Box::pin(async move {
            let ctx = ctx.ok_or_else(|| AppError::Other("application shutting down".into()))?;
            ctx.db().call(move |c| store::upsert_host(c, &host, &name, now_ms())).await
        })
    }

    fn client_seen(&self, _client: String) {}

    fn host_seen(&self, host: String) {
        let Some(ctx) = self.ctx() else { return };
        tauri::async_runtime::spawn(async move {
            let _ = ctx.db().call(move |c| store::touch_host(c, &host, now_ms())).await;
        });
    }

    fn host_event(&self, host: String, event: WireEvent) {
        let Some(ctx) = self.ctx() else { return };
        let payload = RemoteEventPayload { device: host, channel: event.channel, payload: event.payload };
        events::emit_local(ctx.events(), REMOTE_EVENT_CHANNEL, &payload);
    }

    /// A paired host showed up on the network: connect, so its chats and events appear right away.
    fn discovered(&self, id: String) {
        let Some(ctx) = self.ctx() else { return };
        tauri::async_runtime::spawn(async move {
            let probe = id.clone();
            let paired = ctx.db().call(move |c| Ok(store::list_hosts(c)?.iter().any(|h| h.node_id == probe))).await;
            if !paired.unwrap_or(false) {
                return;
            }
            if let Some(node) = ctx.remote().node().await {
                if let Err(err) = node.connect_host(&id).await {
                    tracing::debug!(%err, "remote: paired host not reachable yet");
                }
            }
        });
    }

    fn changed(&self) {
        if let Some(ctx) = self.ctx() {
            events::emit_local(ctx.events(), REMOTE_STATUS_CHANNEL, &());
        }
    }
}

#[cfg(feature = "desktop")]
impl RemoteCtx for AppState {
    fn db(&self) -> &Db {
        &self.db
    }

    fn events(&self) -> &dyn EventSink {
        self.events.as_ref()
    }

    fn remote(&self) -> &Remote {
        &self.remote
    }

    fn data_dir(&self) -> &Path {
        &self.paths.data_dir
    }

    fn backend(self: &Arc<Self>) -> Arc<dyn Backend> {
        Arc::new(AppBackend { state: Arc::downgrade(self), client: ClientBackend::new(self) })
    }
}

/// [`Backend`] of the desktop app: it also hosts paired clients (their requests go through the commands, see
/// [`dispatch`]); the client side is [`ClientBackend`]'s.
#[cfg(feature = "desktop")]
struct AppBackend {
    state: Weak<AppState>,
    client: ClientBackend<AppState>,
}

#[cfg(feature = "desktop")]
impl AppBackend {
    fn state(&self) -> Option<Arc<AppState>> {
        self.state.upgrade()
    }
}

#[cfg(feature = "desktop")]
impl Backend for AppBackend {
    fn client_level(&self, client: String) -> BoxFut<Option<AccessLevel>> {
        let state = self.state();
        Box::pin(async move {
            let state = state?;
            state.db.call(move |c| store::client_level(c, &client)).await.ok().flatten()
        })
    }

    fn is_paired_host(&self, host: String) -> BoxFut<bool> {
        self.client.is_paired_host(host)
    }

    fn call(&self, client: String, level: AccessLevel, request: RpcRequest) -> BoxFut<AppResult<Value>> {
        let state = self.state();
        Box::pin(async move {
            let state = state.ok_or_else(|| AppError::Other("application shutting down".into()))?;
            tracing::info!(client = %client.get(..10).unwrap_or(&client), method = %request.method, "remote call");
            dispatch::call(&state, &client, level, &request.method, request.args).await
        })
    }

    fn reverse_call(&self, host: String, request: RpcRequest) -> BoxFut<AppResult<Value>> {
        let state = self.state();
        Box::pin(async move {
            let state = state.ok_or_else(|| AppError::Other("application shutting down".into()))?;
            tracing::info!(host = %host.get(..10).unwrap_or(&host), method = %request.method, "remote reverse call");
            dispatch::reverse_call(&state, &host, &request.method, request.args).await
        })
    }

    fn client_paired(
        &self,
        client: String,
        name: String,
        kind: DeviceKind,
        level: AccessLevel,
    ) -> BoxFut<AppResult<()>> {
        let state = self.state();
        Box::pin(async move {
            let state = state.ok_or_else(|| AppError::Other("application shutting down".into()))?;
            state.db.call(move |c| store::upsert_client(c, &client, &name, level, kind, now_ms())).await
        })
    }

    fn host_paired(&self, host: String, name: String) -> BoxFut<AppResult<()>> {
        self.client.host_paired(host, name)
    }

    fn client_seen(&self, client: String) {
        let Some(state) = self.state() else { return };
        tauri::async_runtime::spawn(async move {
            let _ = state.db.call(move |c| store::touch_client(c, &client, now_ms())).await;
        });
    }

    fn host_seen(&self, host: String) {
        self.client.host_seen(host);
    }

    fn host_event(&self, host: String, event: WireEvent) {
        self.client.host_event(host, event);
    }

    fn discovered(&self, id: String) {
        self.client.discovered(id);
    }

    fn changed(&self) {
        self.client.changed();
    }
}
