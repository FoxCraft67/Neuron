//! One iroh endpoint per Neuron instance: hosts the paired clients that control this device (when access is
//! enabled) and connects to the paired hosts this device controls. Independent of Tauri: everything app-specific
//! (database, dispatch to the commands, frontend events) goes through [`Backend`], so the networking is tested
//! with two in-process nodes.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::{BindOpts, Connection, Incoming, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey};
use n0_future::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Semaphore, broadcast};
use tokio::task::JoinHandle;
use ts_rs::TS;

use super::mdns::{DiscoveryEvent, MdnsLookup};
use super::pairing::{Exchange, PairingCode, PairingWindow, Role, wrong_code};
use super::protocol::{
    DeviceKind, MAX_MESSAGE, MAX_PAIR_MESSAGE, PAIR_ALPN, PairConfirm, PairHello, PairOutcome, PairReply, RPC_ALPN,
    RpcRequest, RpcResponse, WireEvent, net_err, read_frame, read_frame_bounded, write_frame,
};
use crate::db::remote::AccessLevel;
use crate::error::{AppError, AppResult};
use crate::events::AGENT_EVENT_CHANNEL;
use crate::util::now_ms;

pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// mDNS service under which Neuron instances find each other (other iroh apps are ignored).
const MDNS_SERVICE: &str = "neuron";
/// Preferred UDP port when hosting other devices, so firewalls (e.g. ufw on Linux) only need one rule.
/// Falls back to an ephemeral OS port if already in use.
pub const DEFAULT_HOST_PORT: u16 = 47831;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// Bound for a full pairing handshake (two small JSON round-trips).
const PAIR_TIMEOUT: Duration = Duration::from_secs(10);
/// A request may start a CLI (`agent_access`, `list_models`): generous.
const CALL_TIMEOUT: Duration = Duration::from_secs(90);
/// Maximum concurrent RPC streams served per paired client connection (bounds memory for 32 MiB frames).
const MAX_CONCURRENT_RPCS: usize = 24;
/// Maximum discovered nearby mDNS peers retained in memory.
const MAX_NEARBY_PEERS: usize = 256;
/// Sent to a client whose event stream fell behind: it reloads its lists instead of trusting partial updates.
pub const RESYNC_CHANNEL: &str = "remote://resync";

/// What the networking needs from the app.
pub trait Backend: Send + Sync + 'static {
    /// Level granted to a paired client (`None` = not paired, connection refused).
    fn client_level(&self, client: String) -> BoxFut<Option<AccessLevel>>;
    /// Whether `host` is a paired outbound host this device is allowed to dial.
    fn is_paired_host(&self, _host: String) -> BoxFut<bool> {
        Box::pin(async { true })
    }
    /// Runs a request of a paired client.
    fn call(&self, client: String, level: AccessLevel, request: RpcRequest) -> BoxFut<AppResult<Value>>;
    /// Runs a reverse request sent by a paired host over an already-established client → host connection
    /// (used exclusively for grant-authorized cross-device workspace tools).
    fn reverse_call(&self, _host: String, _request: RpcRequest) -> BoxFut<AppResult<Value>> {
        Box::pin(async { Err(AppError::Invalid("reverse call not supported".into())) })
    }
    /// A client just paired with this device, receiving the `level` chosen by the host when opening the window.
    fn client_paired(
        &self,
        client: String,
        name: String,
        kind: DeviceKind,
        level: AccessLevel,
    ) -> BoxFut<AppResult<()>>;
    /// This device just paired with a host.
    fn host_paired(&self, host: String, name: String) -> BoxFut<AppResult<()>>;
    fn client_seen(&self, client: String);
    fn host_seen(&self, host: String);
    /// An event of a host this device is connected to.
    fn host_event(&self, host: String, event: WireEvent);
    /// A Neuron instance showed up on the local network (mDNS).
    fn discovered(&self, id: String);
    /// Connections, nearby devices or the pairing window changed (the UI refreshes its list).
    fn changed(&self);
}

/// A Neuron instance found on the local network.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NearbyDevice {
    pub node_id: String,
    pub name: String,
}

pub struct NodeConfig {
    pub secret: SecretKey,
    /// Name shown to the other devices.
    pub name: String,
    /// Accept paired clients (and pairing requests).
    pub hosting: bool,
    /// Local network discovery (off in tests).
    pub mdns: bool,
    /// Bind [`DEFAULT_HOST_PORT`] when hosting (with ephemeral fallback if busy; off in tests).
    pub fixed_port: bool,
    /// Reachable outside the local network: n0's public relays (NAT traversal, fallback path) and its address
    /// directory keyed by endpoint id. Off = local network only, nothing leaves the LAN.
    pub internet: bool,
}

/// How a connection to a host currently goes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HostPath {
    /// Through a public relay (no direct path found yet).
    pub via_relay: bool,
    /// Round-trip time of the path in use, in ms.
    pub rtt_ms: u32,
}

/// Per-connection event delivery mode configured via the `subscribe_events` RPC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EventFilterMode {
    /// Forward every host event (default; older clients never call `subscribe_events`).
    #[default]
    All,
    /// Drop `agent://event` `MessageDelta` events except for threads listed in `focus`.
    Summary,
}

/// Per-connection event filter applied by the host's outbound event stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventFilter {
    #[serde(default)]
    pub mode: EventFilterMode,
    #[serde(default)]
    pub focus: HashSet<String>,
}

impl EventFilter {
    /// Whether `event` should be forwarded on a connection with this filter.
    pub fn allows(&self, event: &WireEvent) -> bool {
        if self.mode == EventFilterMode::All {
            return true;
        }
        if event.channel != AGENT_EVENT_CHANNEL {
            return true;
        }
        let is_delta = event.payload.pointer("/event/kind").and_then(Value::as_str) == Some("MessageDelta");
        if !is_delta {
            return true;
        }
        event.payload.get("threadId").and_then(Value::as_str).is_some_and(|id| self.focus.contains(id))
    }
}

/// Maximum time the server waits for a single RPC request body to finish arriving.
const RPC_READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Fast liveness probe timeout used on Android resume / network switch to evict half-open QUIC zombies.
const PROBE_TIMEOUT: Duration = Duration::from_millis(2500);

/// Private, link-local or loopback address: the peer is on the local network.
pub(crate) fn is_local_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback(),
        std::net::IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

/// Whether a local socket IP is worth advertising to another device inside a pairing invitation.
fn is_shareable_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            !v4.is_loopback() && !v4.is_unspecified() && !v4.is_link_local() && !v4.is_multicast() && !v4.is_broadcast()
        }
        std::net::IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            let is_link_local = (first & 0xffc0) == 0xfe80;
            !v6.is_loopback() && !v6.is_unspecified() && !v6.is_multicast() && !is_link_local
        }
    }
}

/// A pairing attempt is served from the local network, or from anywhere while a window opened in internet mode
/// (the invitation) is open.
fn pairing_allowed(local: bool, window_internet: bool) -> bool {
    local || window_internet
}

/// The connection runs over a direct path to a local-network address.
fn is_local_connection(conn: &Connection) -> bool {
    conn.paths()
        .iter()
        .find(|p| p.is_selected())
        .is_some_and(|p| matches!(p.remote_addr(), iroh::TransportAddr::Ip(addr) if is_local_ip(addr.ip())))
}

pub struct Node {
    endpoint: Endpoint,
    addresses: MemoryLookup,
    backend: Arc<dyn Backend>,
    events: broadcast::Sender<WireEvent>,
    name: String,
    hosting: bool,
    internet: bool,
    pairing: Mutex<Option<PairingWindow>>,
    /// Inbound connections of paired clients, by client.
    clients: Mutex<HashMap<EndpointId, Vec<Connection>>>,
    /// Outbound connections to paired hosts.
    hosts: Mutex<HashMap<EndpointId, Connection>>,
    /// Paired hosts whose previous connection dropped; reconnecting emits [`RESYNC_CHANNEL`].
    disconnected_hosts: Mutex<HashSet<EndpointId>>,
    /// Per-host dial lock so an offline host never blocks dialing an online host.
    connecting: Mutex<HashMap<EndpointId, Arc<tokio::sync::Mutex<()>>>>,
    nearby: Mutex<HashMap<EndpointId, String>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

/// Poisoned locks only follow a panic elsewhere; the data stays usable.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Device names come from the other side: trimmed and bounded.
pub fn clean_name(name: &str) -> String {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(64).collect();
    if name.is_empty() { crate::i18n::pick("Appareil", "Device").to_string() } else { name }
}

fn parse_id(id: &str) -> AppResult<EndpointId> {
    id.parse().map_err(|_| AppError::Invalid(crate::tr!("identifiant d'appareil invalide", "invalid device id")))
}

impl Node {
    /// Binds the endpoint (local network only: no relay, no DNS) and starts serving. `events`: the host's event
    /// bus, forwarded to every connected client.
    pub async fn start(
        config: NodeConfig,
        backend: Arc<dyn Backend>,
        events: broadcast::Sender<WireEvent>,
    ) -> AppResult<Arc<Self>> {
        let name = clean_name(&config.name);
        let endpoint = bind_endpoint(&config, &name).await?;
        let addresses = MemoryLookup::new();
        endpoint.address_lookup().map_err(net_err)?.add(addresses.clone());
        let mdns = if config.mdns {
            match MdnsLookup::start(endpoint.id(), MDNS_SERVICE, config.hosting).await {
                Ok(mdns) => {
                    endpoint.address_lookup().map_err(net_err)?.add(mdns.clone());
                    Some(mdns)
                }
                Err(err) if config.internet => {
                    // Cellular / VPN / Android networks without multicast support can still reach hosts over relays.
                    tracing::warn!(%err, "remote: mDNS unavailable, continuing in internet/relay mode");
                    None
                }
                Err(err) => return Err(err),
            }
        } else {
            None
        };

        let node = Arc::new(Self {
            endpoint,
            addresses,
            backend,
            events,
            name,
            hosting: config.hosting,
            internet: config.internet,
            pairing: Mutex::new(None),
            clients: Mutex::new(HashMap::new()),
            hosts: Mutex::new(HashMap::new()),
            disconnected_hosts: Mutex::new(HashSet::new()),
            connecting: Mutex::new(HashMap::new()),
            nearby: Mutex::new(HashMap::new()),
            tasks: Mutex::new(Vec::new()),
        });

        if config.hosting {
            let weak = Arc::downgrade(&node);
            let endpoint = node.endpoint.clone();
            node.spawn(async move {
                while let Some(incoming) = endpoint.accept().await {
                    let Some(node) = weak.upgrade() else { break };
                    tokio::spawn(node.serve(incoming));
                }
            });
        }
        if let Some(mdns) = mdns {
            let weak = Arc::downgrade(&node);
            let own = node.id();
            node.spawn(async move {
                let mut discovered = mdns.subscribe().await;
                while let Some(event) = discovered.next().await {
                    let Some(node) = weak.upgrade() else { break };
                    match event {
                        DiscoveryEvent::Discovered { endpoint_info, .. } if endpoint_info.endpoint_id != own => {
                            let name = endpoint_info.data.user_data().map(|u| clean_name(u.as_ref()));
                            let id = endpoint_info.endpoint_id;
                            {
                                let mut nearby = lock(&node.nearby);
                                if nearby.contains_key(&id) || nearby.len() < MAX_NEARBY_PEERS {
                                    nearby.insert(id, name.unwrap_or_else(|| clean_name("")));
                                }
                            }
                            node.backend.discovered(id.to_string());
                            node.backend.changed();
                        }
                        DiscoveryEvent::Expired { endpoint_id } => {
                            lock(&node.nearby).remove(&endpoint_id);
                            node.backend.changed();
                        }
                        _ => {}
                    }
                }
            });
        }
        Ok(node)
    }

    /// Runs a task for the node's lifetime (aborted by [`Node::shutdown`]).
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = lock(&self.tasks);
        tasks.retain(|h| !h.is_finished());
        tasks.push(tokio::spawn(task));
    }

    pub fn id(&self) -> EndpointId {
        self.endpoint.id()
    }

    pub fn is_hosting(&self) -> bool {
        self.hosting
    }

    /// Name shown to the other devices.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// UDP port this endpoint is listening on (IPv4 preferred).
    pub fn port(&self) -> Option<u16> {
        let sockets = self.endpoint.bound_sockets();
        sockets.iter().find(|s| s.is_ipv4()).or_else(|| sockets.first()).map(SocketAddr::port)
    }

    /// This node's address (tests, and later remembering where a host was reached).
    pub fn addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// Teaches the node where another one can be reached (no discovery needed).
    pub fn add_addr(&self, addr: EndpointAddr) {
        self.addresses.add_endpoint_info(addr);
    }

    /// Registers direct socket addresses for a peer endpoint id (e.g. parsed from a pairing invitation).
    pub fn add_direct_addrs(&self, host: &str, addrs: &[SocketAddr]) -> AppResult<()> {
        if addrs.is_empty() {
            return Ok(());
        }
        let id = parse_id(host)?;
        let addr = EndpointAddr::from_parts(id, addrs.iter().copied().map(iroh::TransportAddr::Ip));
        self.add_addr(addr);
        Ok(())
    }

    /// Current shareable direct socket addresses of this endpoint (cheap: reads iroh's cached address watcher).
    pub fn direct_addrs(&self) -> Vec<SocketAddr> {
        let mut addrs: Vec<SocketAddr> =
            self.endpoint.addr().ip_addrs().copied().filter(|a| is_shareable_ip(a.ip())).collect();
        // Prefer IPv4 addresses first for compact, broadly reachable invitations.
        addrs.sort_by_key(|a| (a.is_ipv6(), *a));
        addrs.dedup();
        addrs.truncate(4);
        addrs
    }

    pub fn nearby(&self) -> Vec<NearbyDevice> {
        let mut list: Vec<NearbyDevice> = lock(&self.nearby)
            .iter()
            .map(|(id, name)| NearbyDevice { node_id: id.to_string(), name: name.clone() })
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
    }

    pub fn connected_clients(&self) -> HashSet<String> {
        lock(&self.clients)
            .iter()
            .filter(|(_, conns)| conns.iter().any(|c| c.close_reason().is_none()))
            .map(|(id, _)| id.to_string())
            .collect()
    }

    pub fn is_internet(&self) -> bool {
        self.internet
    }

    /// Path of the live connection to a host, if any.
    pub fn host_path(&self, host: &str) -> Option<HostPath> {
        let id = parse_id(host).ok()?;
        let hosts = lock(&self.hosts);
        let conn = hosts.get(&id).filter(|c| c.close_reason().is_none())?;
        let paths = conn.paths();
        let path = paths.iter().find(|p| p.is_selected())?;
        Some(HostPath { via_relay: path.is_relay(), rtt_ms: u32::try_from(path.rtt().as_millis()).unwrap_or(u32::MAX) })
    }

    /// Notifies iroh that the device's network interfaces may have changed (important on Android resume /
    /// Wi-Fi ↔ cellular switches, where native code does not receive OS network change callbacks).
    pub async fn network_change(&self) {
        self.endpoint.network_change().await;
    }

    pub fn connected_hosts(&self) -> HashSet<String> {
        lock(&self.hosts).iter().filter(|(_, c)| c.close_reason().is_none()).map(|(id, _)| id.to_string()).collect()
    }

    // --- Pairing window (host side) ---

    pub fn open_pairing(&self, level: AccessLevel) -> AppResult<PairingCode> {
        if !self.hosting {
            return Err(AppError::Invalid(crate::tr!(
                "active d'abord l'accès depuis d'autres appareils",
                "enable access from other devices first"
            )));
        }
        let window = PairingWindow::open(now_ms(), self.internet, level);
        let code = window.code.clone();
        *lock(&self.pairing) = Some(window);
        self.backend.changed();
        Ok(code)
    }

    pub fn cancel_pairing(&self) {
        *lock(&self.pairing) = None;
        self.backend.changed();
    }

    /// Invitation of the open pairing window, when a device outside the local network may use it. Plain format
    /// (no addresses): any Neuron version accepts it.
    pub fn invite(&self) -> Option<String> {
        let mut guard = lock(&self.pairing);
        match guard.as_ref() {
            Some(w) if w.is_open(now_ms()) => {
                w.internet.then(|| super::pairing::invite(&self.id().to_string(), &w.code.code, &[]))
            }
            Some(w) if w.in_flight == 0 => {
                *guard = None;
                None
            }
            _ => None,
        }
    }

    /// Invitation of the open pairing window with this device's direct addresses, for the QR code scanned by a
    /// phone: it reaches this device without mDNS (local network) or through the directory (internet mode).
    /// Neuron 0.2.11 and older don't read the addresses: the QR code is only for newer versions.
    pub fn pairing_link(&self) -> Option<String> {
        let code = self.pairing()?;
        let internet = lock(&self.pairing).as_ref().is_some_and(|w| w.internet);
        let mut addrs = self.direct_addrs();
        // Local network window: pairing is refused from any other address, so only local ones are given (a public
        // IPv6 of the same LAN would be dialed first, then refused).
        if !internet {
            addrs.retain(|a| is_local_ip(a.ip()));
        }
        Some(super::pairing::invite(&self.id().to_string(), &code.code, &addrs))
    }

    /// The open pairing code, if any.
    pub fn pairing(&self) -> Option<PairingCode> {
        let mut guard = lock(&self.pairing);
        match guard.as_ref() {
            Some(w) if w.is_open(now_ms()) => Some(w.code.clone()),
            Some(w) if w.in_flight == 0 => {
                *guard = None;
                None
            }
            _ => None,
        }
    }

    /// Atomically reserves one attempt slot on the active pairing window before the host sends any SPAKE2 reply.
    /// Returns `None` if no open window allows this peer.
    fn begin_pairing_attempt(&self, local: bool) -> Option<PairingAttempt<'_>> {
        let (window_id, code, level, exhausted) = {
            let mut guard = lock(&self.pairing);
            let now = now_ms();
            let window = guard.as_mut()?;
            if !window.is_open(now) {
                if window.in_flight == 0 {
                    *guard = None;
                }
                return None;
            }
            if !pairing_allowed(local, window.internet) {
                return None;
            }
            window.attempts += 1;
            window.in_flight += 1;
            (window.id, window.code.code.clone(), window.level, !window.is_open(now))
        };
        if exhausted {
            self.backend.changed();
        }
        Some(PairingAttempt { node: self, window_id, code, level, completed: false })
    }

    // --- Host side: serving paired clients ---

    async fn serve(self: Arc<Self>, incoming: Incoming) {
        let conn = match incoming.await {
            Ok(conn) => conn,
            Err(err) => {
                tracing::debug!(%err, "remote: incoming connection failed");
                return;
            }
        };
        if conn.alpn() == PAIR_ALPN {
            self.serve_pairing(conn).await;
        } else if conn.alpn() == RPC_ALPN {
            self.serve_rpc(conn).await;
        } else {
            conn.close(1u32.into(), b"unknown protocol");
        }
    }

    async fn serve_pairing(self: Arc<Self>, conn: Connection) {
        let peer = conn.remote_id();
        let local = is_local_connection(&conn);
        // Pairing stays a local-network gesture, unless the window was opened in internet mode (invitation).
        let window_internet = lock(&self.pairing).as_ref().is_some_and(|w| w.internet && w.is_open(now_ms()));
        if !pairing_allowed(local, window_internet) {
            tracing::warn!(peer = %peer.fmt_short(), "remote: pairing refused, not from the local network");
            conn.close(4u32.into(), b"pairing is local only");
            return;
        }
        let run = async {
            let Ok((mut send, mut recv)) = conn.accept_bi().await else { return };
            if let Err(err) = self.pairing_exchange(peer, local, &mut send, &mut recv).await {
                tracing::info!(%err, peer = %peer.fmt_short(), "remote: pairing failed");
            }
            let _ = send.finish();
        };
        if tokio::time::timeout(PAIR_TIMEOUT, run).await.is_err() {
            tracing::info!(peer = %peer.fmt_short(), "remote: pairing timed out");
            conn.close(5u32.into(), b"pairing timeout");
            return;
        }
        // Let the client read the outcome before the connection goes away.
        let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
    }

    async fn pairing_exchange(
        &self,
        peer: EndpointId,
        local: bool,
        send: &mut SendStream,
        recv: &mut RecvStream,
    ) -> AppResult<()> {
        let hello: PairHello = read_frame_bounded(recv, MAX_PAIR_MESSAGE).await?;
        let Some(mut attempt) = self.begin_pairing_attempt(local) else {
            let reason =
                crate::tr!("aucun appairage en cours sur cet appareil", "no pairing in progress on that device");
            return write_frame(send, &PairReply::Refused { reason }).await;
        };
        let (exchange, message) = Exchange::start(Role::Host, &attempt.code, *peer.as_bytes(), *self.id().as_bytes());
        let keys = match exchange.finish(&hello.spake) {
            Ok(keys) => keys,
            Err(_) => return write_frame(send, &PairReply::Refused { reason: wrong_code() }).await,
        };
        let reply = PairReply::Continue { name: self.name.clone(), spake: message, confirm: keys.own_confirmation() };
        write_frame(send, &reply).await?;
        let confirm: PairConfirm = read_frame_bounded(recv, MAX_PAIR_MESSAGE).await?;
        if !keys.verify(&confirm.confirm) || !attempt.complete() {
            return write_frame(send, &PairOutcome { ok: false, reason: Some(wrong_code()) }).await;
        }
        self.backend.client_paired(peer.to_string(), clean_name(&hello.name), hello.kind, attempt.level).await?;
        tracing::info!(
            peer = %peer.fmt_short(),
            kind = hello.kind.as_str(),
            level = attempt.level.as_str(),
            "remote: device paired"
        );
        self.backend.changed();
        write_frame(send, &PairOutcome { ok: true, reason: None }).await
    }

    async fn serve_rpc(self: Arc<Self>, conn: Connection) {
        let peer = conn.remote_id();
        let client = peer.to_string();
        if self.backend.client_level(client.clone()).await.is_none() {
            conn.close(2u32.into(), b"not paired");
            return;
        }
        lock(&self.clients).entry(peer).or_default().push(conn.clone());
        self.backend.client_seen(client.clone());
        self.backend.changed();

        // Events of this device, pushed to the client as they happen (filtered per connection).
        let filter = Arc::new(Mutex::new(EventFilter::default()));
        let forward_filter = Arc::clone(&filter);
        let mut rx = self.events.subscribe();
        let events_conn = conn.clone();
        let forward = tokio::spawn(async move {
            let Ok(mut send) = events_conn.open_uni().await else { return };
            loop {
                let event = match rx.recv().await {
                    Ok(event) => event,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        WireEvent { channel: RESYNC_CHANNEL.into(), payload: Value::Null }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                if !lock(&forward_filter).allows(&event) {
                    continue;
                }
                if write_frame(&mut send, &event).await.is_err() {
                    break;
                }
            }
        });

        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_RPCS));
        while let Ok((send, recv)) = conn.accept_bi().await {
            let Ok(permit) = Arc::clone(&permits).acquire_owned().await else { break };
            let node = Arc::clone(&self);
            let client = client.clone();
            let filter = Arc::clone(&filter);
            tokio::spawn(async move {
                let _permit = permit;
                node.answer(client, filter, send, recv).await;
            });
        }
        forward.abort();
        if let Some(conns) = lock(&self.clients).get_mut(&peer) {
            conns.retain(|c| c.stable_id() != conn.stable_id());
        }
        self.backend.changed();
    }

    async fn answer(
        &self,
        client: String,
        filter: Arc<Mutex<EventFilter>>,
        mut send: SendStream,
        mut recv: RecvStream,
    ) {
        let Ok(Ok(bytes)) = tokio::time::timeout(RPC_READ_TIMEOUT, recv.read_to_end(MAX_MESSAGE)).await else {
            return;
        };
        let result = match serde_json::from_slice::<RpcRequest>(&bytes) {
            // Level read again for every request: a change or a revocation applies right away.
            Ok(request) => match self.backend.client_level(client.clone()).await {
                Some(level) => {
                    if request.method == "subscribe_events" {
                        // Allowed at Read (any paired client); configures only this connection's event stream.
                        match serde_json::from_value::<EventFilter>(request.args) {
                            Ok(next) => {
                                *lock(&filter) = next;
                                Ok(Value::Null)
                            }
                            Err(err) => Err(AppError::Invalid(format!("subscribe_events: {err}"))),
                        }
                    } else {
                        self.backend.call(client, level, request).await
                    }
                }
                None => Err(AppError::Invalid(crate::tr!("appareil non appairé", "device not paired"))),
            },
            Err(err) => Err(AppError::Invalid(format!("bad request: {err}"))),
        };
        let response = RpcResponse::from_result(result);
        if let Ok(bytes) = serde_json::to_vec(&response) {
            let _ = send.write_all(&bytes).await;
        }
        let _ = send.finish();
    }

    /// Closes every connection of a client (revoked).
    pub fn drop_client(&self, client: &str) {
        let Ok(id) = parse_id(client) else { return };
        if let Some(conns) = lock(&self.clients).remove(&id) {
            for conn in conns {
                conn.close(3u32.into(), b"revoked");
            }
        }
        self.backend.changed();
    }

    // --- Client side: controlling paired hosts ---

    /// The live connection to a host, opened when needed (its events start flowing to [`Backend::host_event`]).
    pub async fn connect_host(self: &Arc<Self>, host: &str) -> AppResult<Connection> {
        let id = parse_id(host)?;
        if !self.backend.is_paired_host(host.to_string()).await {
            return Err(AppError::Invalid(crate::tr!("appareil non appairé", "device not paired")));
        }
        let live = |node: &Self| lock(&node.hosts).get(&id).filter(|c| c.close_reason().is_none()).cloned();
        if let Some(conn) = live(self) {
            return Ok(conn);
        }
        let dial_lock = {
            let mut map = lock(&self.connecting);
            Arc::clone(map.entry(id).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))))
        };
        let _one_at_a_time = dial_lock.lock().await;
        if let Some(conn) = live(self) {
            return Ok(conn);
        }
        let conn = tokio::time::timeout(CONNECT_TIMEOUT, self.endpoint.connect(id, RPC_ALPN))
            .await
            .map_err(|_| AppError::Other(crate::tr!("appareil injoignable", "device unreachable")))?
            .map_err(net_err)?;
        let replaced = lock(&self.hosts).insert(id, conn.clone()).is_some();
        let reconnected = lock(&self.disconnected_hosts).remove(&id) || replaced;
        self.backend.host_seen(host.to_string());
        self.backend.changed();

        let weak: Weak<Self> = Arc::downgrade(self);
        let events_conn = conn.clone();
        let rev_conn = conn.clone();
        let rev_host = host.to_string();
        let rev_weak = Arc::downgrade(self);
        let reverse_task = tokio::spawn(async move {
            let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_RPCS));
            while let Ok((send, recv)) = rev_conn.accept_bi().await {
                let Ok(permit) = Arc::clone(&permits).acquire_owned().await else { break };
                let Some(node) = rev_weak.upgrade() else { break };
                let peer = rev_host.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    node.answer_reverse(peer, send, recv).await;
                });
            }
        });
        let host_id = host.to_string();
        self.spawn(async move {
            match events_conn.accept_uni().await {
                Ok(mut recv) => loop {
                    match read_frame::<WireEvent>(&mut recv).await {
                        Ok(event) => {
                            let Some(node) = weak.upgrade() else {
                                reverse_task.abort();
                                return;
                            };
                            node.backend.host_event(host_id.clone(), event);
                        }
                        Err(err) => {
                            if events_conn.close_reason().is_none() {
                                tracing::warn!(%err, host = %host_id, "remote: host event stream ended, closing connection");
                                events_conn.close(6u32.into(), b"event stream ended");
                            }
                            break;
                        }
                    }
                },
                Err(err) => {
                    if events_conn.close_reason().is_none() {
                        tracing::warn!(%err, host = %host_id, "remote: host event stream failed to open, closing connection");
                        events_conn.close(6u32.into(), b"event stream failed");
                    }
                }
            }
            let reason = events_conn.closed().await;
            reverse_task.abort();
            tracing::info!(%reason, host = %host_id, "remote: host connection ended");
            if let Some(node) = weak.upgrade() {
                let mut hosts = lock(&node.hosts);
                let removed = if hosts.get(&id).is_some_and(|c| c.stable_id() == events_conn.stable_id()) {
                    hosts.remove(&id);
                    true
                } else {
                    false
                };
                drop(hosts);
                if removed {
                    lock(&node.disconnected_hosts).insert(id);
                }
                node.backend.changed();
            }
        });
        if reconnected {
            self.backend
                .host_event(host.to_string(), WireEvent { channel: RESYNC_CHANNEL.into(), payload: Value::Null });
        }
        Ok(conn)
    }

    async fn answer_reverse(&self, host: String, mut send: SendStream, mut recv: RecvStream) {
        let Ok(Ok(bytes)) = tokio::time::timeout(RPC_READ_TIMEOUT, recv.read_to_end(MAX_MESSAGE)).await else {
            return;
        };
        let result = match serde_json::from_slice::<RpcRequest>(&bytes) {
            Ok(request) => self.backend.reverse_call(host, request).await,
            Err(err) => Err(AppError::Invalid(format!("bad request: {err}"))),
        };
        let response = RpcResponse::from_result(result);
        if let Ok(bytes) = serde_json::to_vec(&response) {
            let _ = send.write_all(&bytes).await;
        }
        let _ = send.finish();
    }

    /// Evicts a dead/zombie cached host connection (only if it is still the same `stable_id`) and marks it for resync.
    fn evict_host_conn(&self, id: EndpointId, conn: &Connection) {
        let mut hosts = lock(&self.hosts);
        if hosts.get(&id).is_some_and(|c| c.stable_id() == conn.stable_id()) {
            hosts.remove(&id);
            drop(hosts);
            conn.close(2u32.into(), b"stale");
            lock(&self.disconnected_hosts).insert(id);
            self.backend.changed();
        }
    }

    /// Fast liveness probe for an already-cached host connection (used on Android resume / network switch).
    /// Returns `true` if alive; evicts and closes the zombie connection and returns `false` if dead.
    pub async fn probe_host(self: &Arc<Self>, host: &str) -> bool {
        let Ok(id) = parse_id(host) else { return false };
        let Some(conn) = lock(&self.hosts).get(&id).cloned() else { return false };
        if conn.close_reason().is_some() {
            self.evict_host_conn(id, &conn);
            return false;
        }
        let ping = RpcRequest { method: "remote_capabilities".into(), args: Value::Null };
        match Self::exchange_on(&conn, &ping, PROBE_TIMEOUT).await {
            // Any RPC response (even "unknown method" on an older host) proves the QUIC link is alive.
            Ok(_) | Err(AppError::Invalid(_) | AppError::NotFound(_)) => true,
            Err(_) => {
                self.evict_host_conn(id, &conn);
                false
            }
        }
    }

    async fn exchange_on(conn: &Connection, request: &RpcRequest, timeout: Duration) -> AppResult<Value> {
        let exchange = async {
            let (mut send, mut recv) = conn.open_bi().await.map_err(net_err)?;
            send.write_all(&serde_json::to_vec(request)?).await.map_err(net_err)?;
            send.finish().map_err(net_err)?;
            let bytes = recv.read_to_end(MAX_MESSAGE).await.map_err(net_err)?;
            Ok::<_, AppError>(serde_json::from_slice::<RpcResponse>(&bytes)?)
        };
        let response = tokio::time::timeout(timeout, exchange)
            .await
            .map_err(|_| AppError::Other(crate::tr!("l'appareil n'a pas répondu", "the device did not answer")))??;
        response.into_result()
    }

    /// One request to a paired host with a custom timeout.
    pub async fn call_with_timeout(
        self: &Arc<Self>,
        host: &str,
        request: RpcRequest,
        timeout: Duration,
    ) -> AppResult<Value> {
        let id = parse_id(host)?;
        let conn = self.connect_host(host).await?;
        let res = Self::exchange_on(&conn, &request, timeout).await;
        if matches!(&res, Err(AppError::Other(_))) && conn.close_reason().is_some() {
            self.evict_host_conn(id, &conn);
        }
        res
    }

    /// One request to a paired host (default timeout).
    pub async fn call(self: &Arc<Self>, host: &str, request: RpcRequest) -> AppResult<Value> {
        self.call_with_timeout(host, request, CALL_TIMEOUT).await
    }

    /// Calls a connected peer over whichever live connection exists:
    /// 1) outbound connection to a paired host, else
    /// 2) reverse bi-stream on an active inbound connection from a paired client, else
    /// 3) dials the peer as a paired host (reconnect).
    pub async fn call_peer(self: &Arc<Self>, peer: &str, request: RpcRequest, timeout: Duration) -> AppResult<Value> {
        let id = parse_id(peer)?;
        let outbound = lock(&self.hosts).get(&id).filter(|c| c.close_reason().is_none()).cloned();
        if let Some(conn) = outbound {
            return Self::exchange_on(&conn, &request, timeout).await;
        }
        let inbound = lock(&self.clients)
            .get(&id)
            .and_then(|conns| conns.iter().rev().find(|c| c.close_reason().is_none()).cloned());
        if let Some(conn) = inbound {
            return Self::exchange_on(&conn, &request, timeout).await;
        }
        self.call_with_timeout(peer, request, timeout).await
    }

    /// Closes the connection to a host (forgotten).
    pub fn drop_host(&self, host: &str) {
        let Ok(id) = parse_id(host) else { return };
        lock(&self.disconnected_hosts).remove(&id);
        if let Some(conn) = lock(&self.hosts).remove(&id) {
            conn.close(0u32.into(), b"forgotten");
        }
        self.backend.changed();
    }

    /// Pairs with a host showing `code`; returns the host's name. The host is stored through
    /// [`Backend::host_paired`].
    pub async fn pair(&self, host: &str, code: &str, kind: DeviceKind) -> AppResult<String> {
        let id = parse_id(host)?;
        let conn = tokio::time::timeout(CONNECT_TIMEOUT, self.endpoint.connect(id, PAIR_ALPN))
            .await
            .map_err(|_| AppError::Other(crate::tr!("appareil injoignable", "device unreachable")))?
            .map_err(net_err)?;
        let exchange = async {
            let (mut send, mut recv) = conn.open_bi().await.map_err(net_err)?;
            let (exchange, message) = Exchange::start(Role::Client, code, *self.id().as_bytes(), *id.as_bytes());
            write_frame(&mut send, &PairHello { name: self.name.clone(), spake: message, kind }).await?;
            let (name, spake, confirm) = match read_frame_bounded::<PairReply>(&mut recv, MAX_PAIR_MESSAGE).await? {
                PairReply::Refused { reason } => return Err(AppError::Invalid(reason)),
                PairReply::Continue { name, spake, confirm } => (name, spake, confirm),
            };
            let keys = exchange.finish(&spake)?;
            let host_confirmed = keys.verify(&confirm);
            // Wrong code: still send an empty confirmation so older hosts count the failed attempt,
            // but never accept a host that failed to prove knowledge of the code.
            let ours = if host_confirmed { keys.own_confirmation() } else { Vec::new() };
            write_frame(&mut send, &PairConfirm { confirm: ours }).await?;
            let _ = send.finish();
            if !host_confirmed {
                let _ = read_frame_bounded::<PairOutcome>(&mut recv, MAX_PAIR_MESSAGE).await;
                return Err(AppError::Invalid(wrong_code()));
            }
            let outcome: PairOutcome = read_frame_bounded(&mut recv, MAX_PAIR_MESSAGE).await?;
            if !outcome.ok {
                return Err(AppError::Invalid(outcome.reason.unwrap_or_else(wrong_code)));
            }
            Ok(clean_name(&name))
        };
        let result = tokio::time::timeout(PAIR_TIMEOUT, exchange)
            .await
            .map_err(|_| AppError::Other(crate::tr!("l'appareil n'a pas répondu", "the device did not answer")))
            .and_then(|r| r);
        conn.close(0u32.into(), b"done");
        let name = result?;
        self.backend.host_paired(host.to_string(), name.clone()).await?;
        self.backend.changed();
        Ok(name)
    }

    /// Stops every task and closes the endpoint.
    pub async fn shutdown(&self) {
        for task in lock(&self.tasks).drain(..) {
            task.abort();
        }
        if let Ok(lookup) = self.endpoint.address_lookup() {
            lookup.clear();
        }
        self.endpoint.close().await;
    }
}

/// RAII guard for one in-flight pairing attempt on a [`PairingWindow`].
///
/// The attempt slot is already consumed before the host replies; dropping without [`Self::complete`] (error,
/// wrong confirmation, disconnect or timeout) releases `in_flight` and clears the window if no attempts remain.
struct PairingAttempt<'a> {
    node: &'a Node,
    window_id: u64,
    code: String,
    level: AccessLevel,
    completed: bool,
}

impl PairingAttempt<'_> {
    /// Atomically consumes the pairing window on success. Returns `false` if the window expired, was cancelled,
    /// or was already claimed by another concurrent attempt.
    fn complete(&mut self) -> bool {
        let mut guard = lock(&self.node.pairing);
        let ok = guard.as_ref().is_some_and(|w| w.id == self.window_id && w.can_complete(now_ms()));
        if ok {
            *guard = None;
            self.completed = true;
        }
        ok
    }
}

impl Drop for PairingAttempt<'_> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        {
            let mut guard = lock(&self.node.pairing);
            if let Some(w) = guard.as_mut().filter(|w| w.id == self.window_id) {
                w.in_flight = w.in_flight.saturating_sub(1);
                if !w.is_open(now_ms()) && w.in_flight == 0 {
                    *guard = None;
                }
            }
        }
        self.node.backend.changed();
    }
}

fn endpoint_builder(secret: SecretKey, name: &str, hosting: bool, internet: bool) -> iroh::endpoint::Builder {
    let alpns = if hosting { vec![PAIR_ALPN.to_vec(), RPC_ALPN.to_vec()] } else { Vec::new() };
    let builder = if internet {
        // Public relays + address directory: a paired device is found by its id wherever it is.
        Endpoint::builder(presets::N0)
    } else {
        Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled)
    };
    let mut builder = builder.secret_key(secret).alpns(alpns);
    // The name travels with the address info (mDNS, and the address directory when reachable from the internet:
    // readable there only by whoever already knows this device's id).
    if hosting {
        let mut advertised = name.to_string();
        while advertised.len() > iroh::address_lookup::UserData::MAX_LENGTH {
            advertised.pop();
        }
        if let Ok(user_data) = advertised.try_into() {
            builder = builder.user_data_for_address_lookup(user_data);
        }
    }
    builder
}

async fn bind_endpoint(config: &NodeConfig, name: &str) -> AppResult<Endpoint> {
    if config.hosting && config.fixed_port {
        let fixed = endpoint_builder(config.secret.clone(), name, true, config.internet)
            .clear_ip_transports()
            .bind_addr(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DEFAULT_HOST_PORT))
            .and_then(|b| {
                b.bind_addr_with_opts(
                    SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, DEFAULT_HOST_PORT, 0, 0),
                    BindOpts::default().set_is_required(false),
                )
            });
        match fixed {
            Ok(builder) => match builder.bind().await {
                Ok(endpoint) => return Ok(endpoint),
                Err(err) => tracing::warn!(
                    port = DEFAULT_HOST_PORT,
                    %err,
                    "remote: fixed host port busy, falling back to ephemeral port"
                ),
            },
            Err(err) => tracing::warn!(%err, "remote: fixed host bind addr invalid, falling back to ephemeral port"),
        }
    }
    endpoint_builder(config.secret.clone(), name, config.hosting, config.internet).bind().await.map_err(net_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pairing_from_outside_needs_an_internet_window() {
        assert!(pairing_allowed(true, false));
        assert!(pairing_allowed(true, true));
        assert!(pairing_allowed(false, true));
        assert!(!pairing_allowed(false, false));
    }
    use tokio::sync::mpsc;

    /// In-memory backend: paired devices in maps, calls echoed back, host events sent to a channel.
    #[derive(Default)]
    struct Mock {
        clients: Mutex<HashMap<String, AccessLevel>>,
        client_kinds: Mutex<HashMap<String, DeviceKind>>,
        hosts: Mutex<HashMap<String, String>>,
        events: Mutex<Option<mpsc::UnboundedSender<WireEvent>>>,
    }

    impl Backend for Mock {
        fn client_level(&self, client: String) -> BoxFut<Option<AccessLevel>> {
            let level = lock(&self.clients).get(&client).copied();
            Box::pin(async move { level })
        }
        fn call(&self, client: String, level: AccessLevel, request: RpcRequest) -> BoxFut<AppResult<Value>> {
            Box::pin(async move {
                if request.method == "fail" {
                    return Err(AppError::NotFound("thread x".into()));
                }
                Ok(json!({ "client": client, "level": level.as_str(), "method": request.method, "args": request.args }))
            })
        }
        fn reverse_call(&self, host: String, request: RpcRequest) -> BoxFut<AppResult<Value>> {
            Box::pin(async move {
                if request.method != "workspace_op" {
                    return Err(AppError::Invalid("refused".into()));
                }
                Ok(json!({ "reverseHost": host, "args": request.args }))
            })
        }
        fn is_paired_host(&self, host: String) -> BoxFut<bool> {
            let paired = lock(&self.hosts).contains_key(&host);
            Box::pin(async move { paired })
        }
        fn client_paired(
            &self,
            client: String,
            _name: String,
            kind: DeviceKind,
            level: AccessLevel,
        ) -> BoxFut<AppResult<()>> {
            lock(&self.clients).entry(client.clone()).or_insert(level);
            lock(&self.client_kinds).insert(client, kind);
            Box::pin(async { Ok(()) })
        }
        fn host_paired(&self, host: String, name: String) -> BoxFut<AppResult<()>> {
            lock(&self.hosts).insert(host, name);
            Box::pin(async { Ok(()) })
        }
        fn client_seen(&self, _client: String) {}
        fn host_seen(&self, _host: String) {}
        fn host_event(&self, _host: String, event: WireEvent) {
            if let Some(tx) = lock(&self.events).as_ref() {
                let _ = tx.send(event);
            }
        }
        fn discovered(&self, _id: String) {}
        fn changed(&self) {}
    }

    async fn node(name: &str, hosting: bool) -> (Arc<Node>, Arc<Mock>, broadcast::Sender<WireEvent>) {
        let backend = Arc::new(Mock::default());
        let (events, _) = broadcast::channel(64);
        let config = NodeConfig {
            secret: SecretKey::generate(),
            name: name.into(),
            hosting,
            mdns: false,
            fixed_port: false,
            internet: false,
        };
        let node = Node::start(config, backend.clone(), events.clone()).await.unwrap();
        (node, backend, events)
    }

    #[tokio::test]
    async fn pair_call_events_and_revoke() {
        let (host, host_backend, host_events) = node("PC", true).await;
        let (client, client_backend, _) = node("Portable", false).await;
        client.add_addr(host.addr());
        let host_id = host.id().to_string();
        let client_id = client.id().to_string();

        // Not paired yet: requests are refused.
        assert!(client.call(&host_id, RpcRequest { method: "list_threads".into(), args: json!({}) }).await.is_err());
        client.drop_host(&host_id);

        // No pairing window: refused. Wrong code: refused and counted.
        assert!(client.pair(&host_id, "123456", DeviceKind::Desktop).await.is_err());
        let code = host.open_pairing(AccessLevel::Full).unwrap();
        // Local network only (no internet mode): no invitation.
        assert!(host.invite().is_none());
        let wrong = if code.code == "000000" { "111111" } else { "000000" };
        assert!(client.pair(&host_id, wrong, DeviceKind::Desktop).await.is_err());
        assert!(host.pairing().is_some(), "one failure leaves the window open");

        // Right code: both sides remember each other.
        assert_eq!(client.pair(&host_id, &code.code, DeviceKind::Desktop).await.unwrap(), "PC");
        assert!(host.pairing().is_none(), "the window closes once used");
        assert_eq!(lock(&host_backend.clients).get(&client_id), Some(&AccessLevel::Full));
        assert_eq!(lock(&client_backend.hosts).get(&host_id).map(String::as_str), Some("PC"));

        // Requests carry the client's identity and level; errors keep their kind.
        let value = client
            .call(&host_id, RpcRequest { method: "list_threads".into(), args: json!({"limit": 3}) })
            .await
            .unwrap();
        assert_eq!(value["client"], client_id);
        assert_eq!(value["level"], "full");
        assert_eq!(value["args"]["limit"], 3);
        let err = client.call(&host_id, RpcRequest { method: "fail".into(), args: Value::Null }).await;
        assert!(matches!(err, Err(AppError::NotFound(_))));
        assert!(host.connected_clients().contains(&client_id));
        assert!(client.connected_hosts().contains(&host_id));

        // Host events reach the connected client.
        let (tx, mut rx) = mpsc::unbounded_channel();
        *lock(&client_backend.events) = Some(tx);
        let event = WireEvent { channel: "agent://event".into(), payload: json!({"threadId": "t"}) };
        host_events.send(event.clone()).unwrap();
        let received = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
        assert_eq!(received, event);

        // Reverse call (host → client) travels over the client's existing inbound connection.
        let rev = host
            .call_peer(
                &client_id,
                RpcRequest { method: "workspace_op".into(), args: json!({ "grantId": "g1" }) },
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(rev["reverseHost"], host_id);
        assert_eq!(rev["args"]["grantId"], "g1");
        assert!(
            host.call_peer(&client_id, RpcRequest { method: "nope".into(), args: Value::Null }, Duration::from_secs(5))
                .await
                .is_err()
        );

        // Revoked: the connection drops and new requests are refused.
        lock(&host_backend.clients).remove(&client_id);
        host.drop_client(&client_id);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(client.call(&host_id, RpcRequest { method: "list_threads".into(), args: json!({}) }).await.is_err());

        client.shutdown().await;
        host.shutdown().await;
    }

    #[tokio::test]
    async fn three_wrong_codes_close_the_window() {
        let (host, _, _) = node("PC", true).await;
        let (client, _, _) = node("Portable", false).await;
        client.add_addr(host.addr());
        let host_id = host.id().to_string();
        let code = host.open_pairing(AccessLevel::Chat).unwrap();
        let wrong = if code.code == "000000" { "111111" } else { "000000" };
        for _ in 0..3 {
            assert!(client.pair(&host_id, wrong, DeviceKind::Desktop).await.is_err());
        }
        assert!(host.pairing().is_none());
        assert!(
            client.pair(&host_id, &code.code, DeviceKind::Desktop).await.is_err(),
            "the right code no longer works"
        );
        client.shutdown().await;
        host.shutdown().await;
    }

    #[tokio::test]
    async fn third_attempt_with_right_code_still_succeeds() {
        let (host, host_backend, _) = node("PC", true).await;
        let (client, client_backend, _) = node("Portable", false).await;
        client.add_addr(host.addr());
        let host_id = host.id().to_string();
        let client_id = client.id().to_string();
        let code = host.open_pairing(AccessLevel::Full).unwrap();
        let wrong = if code.code == "000000" { "111111" } else { "000000" };
        for _ in 0..2 {
            assert!(client.pair(&host_id, wrong, DeviceKind::Desktop).await.is_err());
        }
        assert!(host.pairing().is_some(), "two failures leave one last attempt");
        assert_eq!(client.pair(&host_id, &code.code, DeviceKind::Desktop).await.unwrap(), "PC");
        assert!(host.pairing().is_none());
        assert_eq!(lock(&host_backend.clients).get(&client_id), Some(&AccessLevel::Full));
        assert_eq!(lock(&client_backend.hosts).get(&host_id).map(String::as_str), Some("PC"));
        client.shutdown().await;
        host.shutdown().await;
    }

    #[tokio::test]
    async fn disconnecting_after_reply_counts_against_max_attempts() {
        let (host, _, _) = node("PC", true).await;
        let (client, _, _) = node("Portable", false).await;
        client.add_addr(host.addr());
        let host_id = host.id();
        let code = host.open_pairing(AccessLevel::Chat).unwrap();
        let wrong = if code.code == "000000" { "111111" } else { "000000" };

        // Simulate an attacker that checks the host's confirmation locally and drops the connection without
        // sending `PairConfirm`: each oracle reply must still consume one attempt.
        for attempt in 0..super::super::pairing::MAX_ATTEMPTS {
            let conn = client.endpoint.connect(host_id, PAIR_ALPN).await.unwrap();
            let (mut send, mut recv) = conn.open_bi().await.unwrap();
            let (_exchange, msg) = Exchange::start(Role::Client, wrong, *client.id().as_bytes(), *host_id.as_bytes());
            write_frame(&mut send, &PairHello { name: "Attacker".into(), spake: msg, kind: DeviceKind::Desktop })
                .await
                .unwrap();
            let reply: PairReply = read_frame_bounded(&mut recv, MAX_PAIR_MESSAGE).await.unwrap();
            assert!(matches!(reply, PairReply::Continue { .. }), "attempt {attempt} should receive Continue");
            conn.close(0u32.into(), b"abort before confirm");
        }

        // Wait briefly for the last server task to observe the close and drop its guard.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(host.pairing().is_none(), "aborted attempts must close the window");
        assert!(
            client.pair(&host_id.to_string(), &code.code, DeviceKind::Desktop).await.is_err(),
            "the right code must no longer work after MAX_ATTEMPTS aborted exchanges"
        );
        client.shutdown().await;
        host.shutdown().await;
    }

    #[tokio::test]
    async fn parallel_pairing_attempts_never_exceed_max_attempts() {
        let (host, _, _) = node("PC", true).await;
        let (client, _, _) = node("Portable", false).await;
        client.add_addr(host.addr());
        let host_id = host.id();
        let code = host.open_pairing(AccessLevel::Chat).unwrap();
        let wrong = if code.code == "000000" { "111111" } else { "000000" };

        let mut tasks = Vec::new();
        for _ in 0..12 {
            let endpoint = client.endpoint.clone();
            let client_id = client.id();
            let wrong = wrong.to_string();
            tasks.push(tokio::spawn(async move {
                let conn = endpoint.connect(host_id, PAIR_ALPN).await.unwrap();
                let (mut send, mut recv) = conn.open_bi().await.unwrap();
                let (_exchange, msg) =
                    Exchange::start(Role::Client, &wrong, *client_id.as_bytes(), *host_id.as_bytes());
                write_frame(&mut send, &PairHello { name: "Burst".into(), spake: msg, kind: DeviceKind::Desktop })
                    .await
                    .unwrap();
                let reply: PairReply = read_frame_bounded(&mut recv, MAX_PAIR_MESSAGE).await.unwrap();
                let got_oracle = matches!(reply, PairReply::Continue { .. });
                conn.close(0u32.into(), b"done");
                got_oracle
            }));
        }

        let mut oracles = 0usize;
        for task in tasks {
            if task.await.unwrap() {
                oracles += 1;
            }
        }
        assert_eq!(oracles, usize::from(super::super::pairing::MAX_ATTEMPTS));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(host.pairing().is_none());
        assert!(client.pair(&host_id.to_string(), &code.code, DeviceKind::Desktop).await.is_err());
        client.shutdown().await;
        host.shutdown().await;
    }

    #[tokio::test]
    async fn rogue_host_cannot_pair_without_knowing_the_code() {
        let rogue_endpoint = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .secret_key(SecretKey::generate())
            .alpns(vec![PAIR_ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let rogue_id = rogue_endpoint.id();
        let rogue_addr = rogue_endpoint.addr();

        let rogue_server = tokio::spawn({
            let endpoint = rogue_endpoint.clone();
            async move {
                let incoming = endpoint.accept().await.unwrap();
                let conn = incoming.await.unwrap();
                let peer = conn.remote_id();
                let (mut send, mut recv) = conn.accept_bi().await.unwrap();
                let hello: PairHello = read_frame_bounded(&mut recv, MAX_PAIR_MESSAGE).await.unwrap();
                // Rogue host does not know the client's code ("123456"): runs SPAKE2 with a wrong guess,
                // sends an invalid confirmation, and lies with `PairOutcome { ok: true }`.
                let (exchange, msg) = Exchange::start(Role::Host, "999999", *peer.as_bytes(), *rogue_id.as_bytes());
                let keys = exchange.finish(&hello.spake).unwrap();
                write_frame(
                    &mut send,
                    &PairReply::Continue { name: "Fake PC".into(), spake: msg, confirm: keys.own_confirmation() },
                )
                .await
                .unwrap();
                let _confirm: PairConfirm = read_frame_bounded(&mut recv, MAX_PAIR_MESSAGE).await.unwrap();
                write_frame(&mut send, &PairOutcome { ok: true, reason: None }).await.unwrap();
                let _ = send.finish();
                let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
            }
        });

        let (client, client_backend, _) = node("Portable", false).await;
        client.add_addr(rogue_addr);
        let result = client.pair(&rogue_id.to_string(), "123456", DeviceKind::Desktop).await;
        assert!(result.is_err(), "client must reject a host whose key confirmation failed");
        assert!(
            !lock(&client_backend.hosts).contains_key(&rogue_id.to_string()),
            "rogue host must never be persisted as paired"
        );

        let _ = rogue_server.await;
        client.shutdown().await;
        rogue_endpoint.close().await;
    }

    #[tokio::test]
    async fn concurrent_valid_clients_pair_at_most_one_device() {
        let (host, host_backend, _) = node("PC", true).await;
        let (client_a, _, _) = node("Laptop A", false).await;
        let (client_b, _, _) = node("Laptop B", false).await;
        client_a.add_addr(host.addr());
        client_b.add_addr(host.addr());
        let host_id = host.id().to_string();
        let code = host.open_pairing(AccessLevel::Chat).unwrap();

        let (res_a, res_b) = tokio::join!(
            client_a.pair(&host_id, &code.code, DeviceKind::Desktop),
            client_b.pair(&host_id, &code.code, DeviceKind::Desktop)
        );
        assert_eq!(usize::from(res_a.is_ok()) + usize::from(res_b.is_ok()), 1);
        assert_eq!(lock(&host_backend.clients).len(), 1);
        assert!(host.pairing().is_none());

        client_a.shutdown().await;
        client_b.shutdown().await;
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_node_that_does_not_host_refuses_everything() {
        let (host, _, _) = node("PC", false).await;
        let (client, _, _) = node("Portable", false).await;
        client.add_addr(host.addr());
        assert!(host.open_pairing(AccessLevel::Chat).is_err());
        assert!(client.pair(&host.id().to_string(), "123456", DeviceKind::Desktop).await.is_err());
        client.shutdown().await;
        host.shutdown().await;
    }

    #[test]
    fn event_filter_predicate() {
        let delta = |thread_id: &str| WireEvent {
            channel: AGENT_EVENT_CHANNEL.into(),
            payload: json!({
                "threadId": thread_id,
                "ts": 1,
                "event": { "kind": "MessageDelta", "messageId": "m1", "channel": "text", "text": "hi" }
            }),
        };
        let status = |thread_id: &str| WireEvent {
            channel: AGENT_EVENT_CHANNEL.into(),
            payload: json!({
                "threadId": thread_id,
                "ts": 2,
                "event": { "kind": "ThreadStatusChanged", "status": "done", "detail": null }
            }),
        };
        let memory = WireEvent { channel: "memory://changed".into(), payload: Value::Null };
        let resync = WireEvent { channel: RESYNC_CHANNEL.into(), payload: Value::Null };

        // Default (`all`) forwards everything.
        let all = EventFilter::default();
        assert!(all.allows(&delta("t1")));
        assert!(all.allows(&status("t1")));
        assert!(all.allows(&memory));
        assert!(all.allows(&resync));

        // `summary` drops MessageDelta for non-focused threads, keeps focused deltas and all other events.
        let summary = EventFilter { mode: EventFilterMode::Summary, focus: HashSet::from(["t1".to_string()]) };
        assert!(summary.allows(&delta("t1")));
        assert!(!summary.allows(&delta("t2")));
        assert!(summary.allows(&status("t2")));
        assert!(summary.allows(&memory));
        assert!(summary.allows(&resync));

        // Deserializing missing `focus` defaults to empty set.
        let parsed: EventFilter = serde_json::from_value(json!({ "mode": "summary" })).unwrap();
        assert!(!parsed.allows(&delta("t1")));
        assert!(parsed.allows(&status("t1")));
    }

    #[tokio::test]
    async fn phone_pairing_and_subscribe_events_filter() {
        let (host, host_backend, host_events) = node("PC", true).await;
        let (phone, phone_backend, _) = node("Pixel", false).await;
        phone.add_addr(host.addr());
        let host_id = host.id().to_string();
        let phone_id = phone.id().to_string();

        let code = host.open_pairing(AccessLevel::Chat).unwrap();
        assert_eq!(phone.pair(&host_id, &code.code, DeviceKind::Phone).await.unwrap(), "PC");
        assert_eq!(lock(&host_backend.clients).get(&phone_id), Some(&AccessLevel::Chat));
        assert_eq!(lock(&host_backend.client_kinds).get(&phone_id), Some(&DeviceKind::Phone));

        // Even a Read-only client may call `subscribe_events`.
        lock(&host_backend.clients).insert(phone_id.clone(), AccessLevel::Read);

        let (tx, mut rx) = mpsc::unbounded_channel();
        *lock(&phone_backend.events) = Some(tx);

        // Enable summary mode focused only on thread `t1`.
        phone
            .call(
                &host_id,
                RpcRequest { method: "subscribe_events".into(), args: json!({ "mode": "summary", "focus": ["t1"] }) },
            )
            .await
            .unwrap();

        let dropped_delta = WireEvent {
            channel: AGENT_EVENT_CHANNEL.into(),
            payload: json!({
                "threadId": "t2",
                "ts": 1,
                "event": { "kind": "MessageDelta", "messageId": "m", "channel": "text", "text": "skip" }
            }),
        };
        let focused_delta = WireEvent {
            channel: AGENT_EVENT_CHANNEL.into(),
            payload: json!({
                "threadId": "t1",
                "ts": 2,
                "event": { "kind": "MessageDelta", "messageId": "m", "channel": "text", "text": "keep" }
            }),
        };
        let unfocused_status = WireEvent {
            channel: AGENT_EVENT_CHANNEL.into(),
            payload: json!({
                "threadId": "t2",
                "ts": 3,
                "event": { "kind": "ThreadStatusChanged", "status": "done", "detail": null }
            }),
        };

        host_events.send(dropped_delta).unwrap();
        host_events.send(focused_delta.clone()).unwrap();
        host_events.send(unfocused_status.clone()).unwrap();

        let first = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
        let second = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
        assert_eq!(first, focused_delta);
        assert_eq!(second, unfocused_status);

        phone.shutdown().await;
        host.shutdown().await;
    }

    #[tokio::test]
    async fn reconnecting_to_a_host_emits_resync() {
        let (host, host_backend, _) = node("PC", true).await;
        let (client, client_backend, _) = node("Phone", false).await;
        client.add_addr(host.addr());
        let host_id = host.id().to_string();
        let client_id = client.id().to_string();

        let code = host.open_pairing(AccessLevel::Chat).unwrap();
        assert_eq!(client.pair(&host_id, &code.code, DeviceKind::Phone).await.unwrap(), "PC");

        let (tx, mut rx) = mpsc::unbounded_channel();
        *lock(&client_backend.events) = Some(tx);

        // Initial connection must not emit a spurious resync.
        client.connect_host(&host_id).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(150), rx.recv()).await.is_err());

        // Host drops the connection (simulating sleep / network loss), then client reconnects while still paired.
        host.drop_client(&client_id);
        // Wait until the client observes the closed connection.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while client.connected_hosts().contains(&host_id) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!client.connected_hosts().contains(&host_id));
        // Keep client paired on host so reconnect succeeds.
        assert!(lock(&host_backend.clients).contains_key(&client_id));

        client.connect_host(&host_id).await.unwrap();
        let resync = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
        assert_eq!(resync.channel, RESYNC_CHANNEL);

        client.shutdown().await;
        host.shutdown().await;
    }

    #[tokio::test]
    async fn hosting_node_prefers_fixed_port_and_falls_back_when_busy() {
        let start_fixed = || async {
            let backend = Arc::new(Mock::default());
            let (events, _) = broadcast::channel(16);
            let config = NodeConfig {
                secret: SecretKey::generate(),
                name: "Host".into(),
                hosting: true,
                mdns: false,
                fixed_port: true,
                internet: false,
            };
            Node::start(config, backend, events).await.unwrap()
        };
        let first = start_fixed().await;
        let second = start_fixed().await;
        let first_port = first.port().expect("first host bound a port");
        let second_port = second.port().expect("second host bound a port");
        // If DEFAULT_HOST_PORT was free, the first took it and the second fell back cleanly to another port.
        assert_ne!(first_port, second_port);
        second.shutdown().await;
        first.shutdown().await;
    }

    #[test]
    fn is_local_ip_filters_private_and_rejects_public_addresses() {
        use std::net::IpAddr;
        assert!(is_local_ip("127.0.0.1".parse::<IpAddr>().unwrap()));
        assert!(is_local_ip("192.168.1.42".parse::<IpAddr>().unwrap()));
        assert!(is_local_ip("10.0.0.5".parse::<IpAddr>().unwrap()));
        assert!(is_local_ip("169.254.1.2".parse::<IpAddr>().unwrap()));
        assert!(is_local_ip("::1".parse::<IpAddr>().unwrap()));
        assert!(is_local_ip("fe80::1".parse::<IpAddr>().unwrap()));
        assert!(is_local_ip("fd12:3456:789a::1".parse::<IpAddr>().unwrap()));
        assert!(!is_local_ip("8.8.8.8".parse::<IpAddr>().unwrap()));
        assert!(!is_local_ip("2001:db8::1".parse::<IpAddr>().unwrap()));
    }
}
