//! Pairing code: 6 digits shown on the host, typed on the client. Exchanged with SPAKE2, bound to both endpoint
//! ids (themselves authenticated by QUIC/TLS), then confirmed both ways: a wrong code never pairs, and a device
//! that listens or impersonates the host can test at most one guess per attempt (no offline brute force).

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};

use qrcode::QrCode;
use qrcode::render::{svg, unicode};
use serde::{Deserialize, Serialize};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use ts_rs::TS;

use crate::db::remote::AccessLevel;
use crate::error::{AppError, AppResult};

/// How long a code stays valid.
pub const CODE_TTL_MS: i64 = 2 * 60 * 1000;
/// Attempts tolerated before the pairing window closes.
pub const MAX_ATTEMPTS: u8 = 3;

static NEXT_WINDOW_ID: AtomicU64 = AtomicU64::new(1);

fn default_pairing_level() -> AccessLevel {
    AccessLevel::Chat
}

/// The pairing window opened on the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PairingCode {
    pub code: String,
    #[ts(type = "number")]
    pub expires_at: i64,
    /// Access level the host chose to grant to the next paired device.
    #[serde(default = "default_pairing_level")]
    pub level: AccessLevel,
}

#[derive(Debug, Clone)]
pub struct PairingWindow {
    /// Monotonic id distinguishing this window from cancelled or reopened ones.
    pub id: u64,
    pub code: PairingCode,
    /// Attempts already started on this window (counted before replying so disconnecting mid-exchange cannot
    /// bypass [`MAX_ATTEMPTS`]).
    pub attempts: u8,
    /// Pairing exchanges currently in progress on this window.
    pub in_flight: u8,
    /// Opened while this device is reachable from the internet: a device outside the local network may pair (with
    /// the invitation). Otherwise pairing stays a local-network gesture.
    pub internet: bool,
    /// Access level chosen by the host user when opening this window (never trusted from the client).
    pub level: AccessLevel,
}

impl PairingWindow {
    pub fn open(now: i64, internet: bool, level: AccessLevel) -> Self {
        Self {
            id: NEXT_WINDOW_ID.fetch_add(1, Ordering::Relaxed),
            code: PairingCode { code: new_code(), expires_at: now + CODE_TTL_MS, level },
            attempts: 0,
            in_flight: 0,
            internet,
            level,
        }
    }

    /// Whether a new attempt may still be started on this window.
    pub fn is_open(&self, now: i64) -> bool {
        now < self.code.expires_at && self.attempts < MAX_ATTEMPTS
    }

    /// Whether an already-started attempt may still complete on this window.
    pub fn can_complete(&self, now: i64) -> bool {
        now < self.code.expires_at && self.in_flight > 0
    }
}

/// 6 random digits (UUID v4 randomness; the modulo bias on 2³² is negligible).
fn new_code() -> String {
    let bytes = uuid::Uuid::new_v4().into_bytes();
    let n = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) % 1_000_000;
    format!("{n:06}")
}

/// Digits only: « 123 456 » and « 123-456 » are accepted.
pub fn normalize(code: &str) -> String {
    code.chars().filter(char::is_ascii_digit).collect()
}

const INVITE_PREFIX: &str = "neuron-pair:";

/// Invitation to pair from anywhere (or without mDNS when direct addresses are included): the host's id,
/// the 6-digit code, and an optional comma-separated suffix of direct socket addresses (`@<addr>,<addr>`).
pub fn invite(node_id: &str, code: &str, addrs: &[SocketAddr]) -> String {
    let base = format!("{INVITE_PREFIX}{node_id}:{}", normalize(code));
    if addrs.is_empty() {
        return base;
    }
    let list: Vec<String> = addrs.iter().map(SocketAddr::to_string).collect();
    format!("{base}@{}", list.join(","))
}

/// `(node id, code, direct addresses)` of an invitation (spaces and line breaks around it are ignored).
/// Accepts both the legacy format (`neuron-pair:<id>:<code>`) and the extended format with `@<addr>,<addr>`,
/// silently ignoring malformed address entries.
pub fn parse_invite(invite: &str) -> AppResult<(String, String, Vec<SocketAddr>)> {
    let invalid = || AppError::Invalid(crate::tr!("invitation invalide", "invalid invitation"));
    let compact: String = invite.chars().filter(|c| !c.is_whitespace()).collect();
    let rest = compact.strip_prefix(INVITE_PREFIX).ok_or_else(invalid)?;
    let (head, raw_addrs) = match rest.split_once('@') {
        Some((head, addrs)) => (head, Some(addrs)),
        None => (rest, None),
    };
    let (id, code) = head.split_once(':').ok_or_else(invalid)?;
    let code = normalize(code);
    let id = id.to_lowercase();
    if id.len() != 64 || !id.chars().all(|c| c.is_ascii_hexdigit()) || code.len() != 6 {
        return Err(invalid());
    }
    let addrs = raw_addrs
        .map(|list| list.split(',').filter_map(|entry| entry.parse::<SocketAddr>().ok()).collect())
        .unwrap_or_default();
    Ok((id, code, addrs))
}

/// Renders `content` as an SVG QR code (dark modules on a white background, ~180 px).
pub fn qr_svg(content: &str) -> AppResult<String> {
    let code = QrCode::new(content.as_bytes()).map_err(|e| AppError::Invalid(format!("qr: {e}")))?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(180, 180)
        .dark_color(svg::Color("#111111"))
        .light_color(svg::Color("#ffffff"))
        .build())
}

/// Renders `content` as a compact Unicode QR code (`Dense1x2`) suitable for terminals.
pub fn qr_unicode(content: &str) -> AppResult<String> {
    let code = QrCode::new(content.as_bytes()).map_err(|e| AppError::Invalid(format!("qr: {e}")))?;
    Ok(code
        .render::<unicode::Dense1x2>()
        .dark_color(unicode::Dense1x2::Light)
        .light_color(unicode::Dense1x2::Dark)
        .build())
}

/// Side of the exchange.
#[derive(Debug, Clone, Copy)]
pub enum Role {
    /// The device that will control (types the code).
    Client,
    /// The device that will be controlled (shows the code).
    Host,
}

/// SPAKE2 state of one side. `client_id` / `host_id`: the two endpoint ids.
pub struct Exchange {
    spake: Spake2<Ed25519Group>,
    role: Role,
    client_id: [u8; 32],
    host_id: [u8; 32],
}

impl Exchange {
    /// Starts the exchange; returns the message to send to the other side.
    pub fn start(role: Role, code: &str, client_id: [u8; 32], host_id: [u8; 32]) -> (Self, Vec<u8>) {
        let password = Password::new(normalize(code).as_bytes());
        let (a, b) = (Identity::new(&client_id), Identity::new(&host_id));
        let (spake, message) = match role {
            Role::Client => Spake2::<Ed25519Group>::start_a(&password, &a, &b),
            Role::Host => Spake2::<Ed25519Group>::start_b(&password, &a, &b),
        };
        (Self { spake, role, client_id, host_id }, message)
    }

    /// Finishes with the other side's message; returns the shared key (identical on both sides only when both
    /// typed the same code).
    pub fn finish(self, other: &[u8]) -> AppResult<Keys> {
        let key = self.spake.finish(other).map_err(|_| AppError::Invalid(wrong_code()))?;
        let key: [u8; 32] = key.try_into().map_err(|_| AppError::Invalid(wrong_code()))?;
        Ok(Keys { key, role: self.role, client_id: self.client_id, host_id: self.host_id })
    }
}

/// Shared key of a finished exchange.
pub struct Keys {
    key: [u8; 32],
    role: Role,
    client_id: [u8; 32],
    host_id: [u8; 32],
}

impl Keys {
    fn confirmation(&self, of: Role) -> blake3::Hash {
        let label: &[u8] = match of {
            Role::Client => b"neuron pairing v1: client",
            Role::Host => b"neuron pairing v1: host",
        };
        let mut hasher = blake3::Hasher::new_keyed(&self.key);
        hasher.update(label).update(&self.client_id).update(&self.host_id);
        hasher.finalize()
    }

    /// Proof that this side derived the key.
    pub fn own_confirmation(&self) -> Vec<u8> {
        self.confirmation(self.role).as_bytes().to_vec()
    }

    /// Checks the other side's proof (constant-time comparison).
    pub fn verify(&self, theirs: &[u8]) -> bool {
        let other = match self.role {
            Role::Client => Role::Host,
            Role::Host => Role::Client,
        };
        let Ok(bytes) = <[u8; 32]>::try_from(theirs) else { return false };
        self.confirmation(other) == blake3::Hash::from_bytes(bytes)
    }
}

pub fn wrong_code() -> String {
    crate::tr!("code incorrect ou expiré", "wrong or expired code")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invitation_round_trip_legacy() {
        let id = "ab".repeat(32);
        let text = invite(&id, "123 456", &[]);
        assert_eq!(text, format!("neuron-pair:{id}:123456"));
        assert_eq!(
            parse_invite(&format!(
                "  {text}
"
            ))
            .unwrap(),
            (id.clone(), "123456".into(), Vec::new())
        );
        assert_eq!(parse_invite(&text.to_uppercase().replace("NEURON-PAIR", "neuron-pair")).unwrap().0, id);
        assert!(parse_invite("123456").is_err());
        assert!(parse_invite(&format!("neuron-pair:{id}:12345")).is_err());
        assert!(parse_invite("neuron-pair:abcd:123456").is_err());
    }

    #[test]
    fn invitation_with_direct_addresses_ipv4_and_ipv6() {
        let id = "cd".repeat(32);
        let v4: SocketAddr = "192.168.1.42:47831".parse().unwrap();
        let v6: SocketAddr = "[2001:db8::1]:47831".parse().unwrap();
        let text = invite(&id, "654321", &[v4, v6]);
        assert_eq!(text, format!("neuron-pair:{id}:654321@192.168.1.42:47831,[2001:db8::1]:47831"));
        assert_eq!(parse_invite(&text).unwrap(), (id.clone(), "654321".into(), vec![v4, v6]));
    }

    #[test]
    fn invitation_ignores_malformed_addresses() {
        let id = "ef".repeat(32);
        let valid_v4: SocketAddr = "10.0.0.5:47831".parse().unwrap();
        let valid_v6: SocketAddr = "[fd00::2]:47831".parse().unwrap();
        let raw = format!("neuron-pair:{id}:001122@not-an-addr,10.0.0.5:47831,999.999.999.999:1,,[fd00::2]:47831,bad");
        assert_eq!(parse_invite(&raw).unwrap(), (id.clone(), "001122".into(), vec![valid_v4, valid_v6]));

        // Empty or all-malformed suffix still parses as a valid invitation with no addresses.
        let empty = format!("neuron-pair:{id}:001122@");
        assert_eq!(parse_invite(&empty).unwrap(), (id.clone(), "001122".into(), Vec::new()));
        let garbage = format!("neuron-pair:{id}:001122@bogus,also-bogus");
        assert_eq!(parse_invite(&garbage).unwrap(), (id, "001122".into(), Vec::new()));
    }

    #[test]
    fn qr_renders_svg_and_unicode() {
        let id = "12".repeat(32);
        let text = invite(&id, "123456", &["192.168.1.10:47831".parse().unwrap()]);
        let svg = qr_svg(&text).unwrap();
        assert!(svg.contains("<svg") && svg.contains("</svg>") && svg.contains("#ffffff") && svg.contains("#111111"));
        let term = qr_unicode(&text).unwrap();
        assert!(!term.is_empty() && term.contains('\n'));
    }

    fn run(client_code: &str, host_code: &str) -> (bool, bool) {
        let (c, h) = ([1u8; 32], [2u8; 32]);
        let (client, to_host) = Exchange::start(Role::Client, client_code, c, h);
        let (host, to_client) = Exchange::start(Role::Host, host_code, c, h);
        let host_keys = host.finish(&to_host).unwrap();
        let client_keys = client.finish(&to_client).unwrap();
        (client_keys.verify(&host_keys.own_confirmation()), host_keys.verify(&client_keys.own_confirmation()))
    }

    #[test]
    fn same_code_confirms_both_ways() {
        assert_eq!(run("123456", "123 456"), (true, true));
    }

    #[test]
    fn wrong_code_never_confirms() {
        assert_eq!(run("123456", "123457"), (false, false));
    }

    #[test]
    fn a_confirmation_is_not_reusable_as_the_other_side() {
        let (c, h) = ([1u8; 32], [2u8; 32]);
        let (client, to_host) = Exchange::start(Role::Client, "000000", c, h);
        let (host, to_client) = Exchange::start(Role::Host, "000000", c, h);
        let host_keys = host.finish(&to_host).unwrap();
        let client_keys = client.finish(&to_client).unwrap();
        // Reflecting the host's own proof back to it fails.
        assert!(!host_keys.verify(&host_keys.own_confirmation()));
        assert!(!client_keys.verify(&[0u8; 5]));
    }

    #[test]
    fn window_and_codes() {
        let w = PairingWindow::open(1000, false, AccessLevel::Chat);
        assert_eq!(w.code.code.len(), 6);
        assert_eq!(w.code.level, AccessLevel::Chat);
        assert_eq!(w.level, AccessLevel::Chat);
        assert!(w.code.code.chars().all(|c| c.is_ascii_digit()));
        assert!(w.is_open(1000) && !w.is_open(1000 + CODE_TTL_MS));
        let closed = PairingWindow { attempts: MAX_ATTEMPTS, ..w };
        assert!(!closed.is_open(1000));
    }
}
