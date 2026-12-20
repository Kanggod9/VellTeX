//! Wire protocol: invite tickets, messages, and sealed length-prefixed frames on QUIC streams.

use super::crypto::{Keys, KEY_LEN};
use super::roster::{Member, SignedRoster, SyncMode, ViewerPerms, WipeOrder};
use super::store::SignedEntry;
use base64::Engine;
use iroh::endpoint::{RecvStream, SendStream};
use iroh::EndpointAddr;
use serde::{Deserialize, Serialize};

/// Version of the wire format (tickets, messages, frames). Builds with different versions refuse
/// each other (`Hello`, the ALPN and the frames' associated data all carry it) instead of
/// misreading each other. `wire_format_is_frozen_per_version` fails when the format changes
/// without a new version.
pub const PROTOCOL_VERSION: u32 = 3;
/// QUIC application protocol of VellTeX live collaboration (follows `PROTOCOL_VERSION`).
pub const ALPN: &[u8] = b"velltex/collab/3";
/// Largest sealed frame accepted (a binary file is sent in one frame).
pub const MAX_FRAME: usize = 120 * 1024 * 1024;
/// Largest pre-authentication handshake frame (Hello/Welcome/Reject/Rosters).
pub const MAX_HANDSHAKE_FRAME: usize = 2 * 1024 * 1024;
/// Largest blob request frame (one 32-byte hash + envelope).
pub const MAX_BLOB_REQ_FRAME: usize = 4 * 1024;
/// Largest frame on the main control/sync stream.
pub const MAX_STREAM_FRAME: usize = 32 * 1024 * 1024;
const TICKET_PREFIX: &str = "velltex-collab:";

/// Which relay servers an endpoint may use (chosen by the host per project; members follow it).
/// Serialized externally tagged (`"public"`, `{"custom":"https://…"}`, `"off"`): postcard, used for
/// tickets, cannot decode internally or adjacently tagged enums.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RelayChoice {
    /// n0's public relays and address lookup: works across almost any network.
    Public,
    /// A self-hosted iroh-relay (`https://…`).
    Custom(String),
    /// No relay and no address lookup: direct connections only (LAN, VPN/Tailscale, port forwarding).
    Off,
}

/// Everything needed to join, shared out of band (copy & paste). It does not contain the content
/// key: that is handed over only after a host or co-host has admitted the new member.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ticket {
    pub v: u32,
    pub share_id: [u8; 16],
    pub project_name: String,
    /// The host's endpoint id: the member list must start with a version signed by it.
    pub host_id: String,
    /// Who can admit: the host and co-hosts allowed to invite (addresses when the link was made).
    pub entry: Vec<EndpointAddr>,
    pub handshake: [u8; KEY_LEN],
    pub invite: [u8; 32],
    pub relay: RelayChoice,
}

impl Ticket {
    pub fn encode(&self) -> String {
        let bytes = postcard::to_allocvec(self).expect("ticket serializes");
        format!("{TICKET_PREFIX}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
    }

    pub fn decode(s: &str) -> anyhow::Result<Ticket> {
        let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        let body = s
            .strip_prefix(TICKET_PREFIX)
            .ok_or_else(|| anyhow::anyhow!("this is not a VellTeX invite link (it should start with \"{TICKET_PREFIX}\")"))?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| anyhow::anyhow!("the invite link is damaged (was it copied completely?)"))?;
        let t: Ticket = postcard::from_bytes(&bytes).map_err(|_| anyhow::anyhow!("the invite link is damaged or from another VellTeX version"))?;
        if t.v != PROTOCOL_VERSION {
            anyhow::bail!("the invite link is for a different VellTeX collaboration version ({})", t.v);
        }
        Ok(t)
    }
}

/// What a read-only member is told about the project (instead of the signed member list).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewerView {
    pub version: u64,
    pub host: String,
    pub host_name: String,
    pub mode: SyncMode,
    /// The host and co-hosts: whom a read-only member connects to.
    pub servers: Vec<String>,
    /// All members, only if the host lets read-only members see the list.
    pub members: Option<Vec<Member>>,
    pub viewer_perms: ViewerPerms,
    pub key_epoch: u64,
    pub key_hash: [u8; 32],
    pub ended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Msg {
    /// Dialer → acceptor, first frame on the control stream (handshake key).
    Hello { version: u32, share_id: [u8; 16], invite: Option<[u8; 32]>, name: String, roster_version: u64, key_epoch: u64, addr: EndpointAddr },
    /// Acceptor → dialer: accepted.
    Welcome { roster_version: u64, key_epoch: u64, addr: EndpointAddr },
    /// Refused. `permanent`: removed, ended or invalid invite (do not retry); otherwise the
    /// acceptor just does not serve this member in the current mode. `removed`: the dialer was
    /// removed from the project.
    Reject { reason: String, permanent: bool, removed: bool },
    /// The host's order to delete the receiver's copy (sent to a removed read-only member, who
    /// never sees the member list that carries it).
    Wipe(WipeOrder),
    /// Member-list versions the receiver lacks, oldest first.
    Rosters(Vec<SignedRoster>),
    /// Ask for member-list versions after this one.
    RosterRequest { after: u64 },
    ViewerView(ViewerView),
    /// A content key, sealed with the TLS session key of this connection.
    KeyUpdate { epoch: u64, sealed: Vec<u8> },
    /// The invite secrets (editor ‖ read-only), sealed with the TLS session key; only for members
    /// who may invite.
    InviteSecrets { sealed: Vec<u8> },
    /// Yjs sync step 1: the sender's state vector (v1 encoding).
    SyncStep1(Vec<u8>),
    /// Yjs sync step 2: the updates the receiver is missing (v1 encoding).
    SyncStep2(Vec<u8>),
    /// A live document update (v1 encoding).
    Update(Vec<u8>),
    /// Signed activity entries (new ones, or newer copies of grouped edits).
    Activity(Vec<SignedEntry>),
    /// What activity the sender has: per actor, the highest sequence number and latest time.
    ActivityHave(Vec<(String, u64, i64)>),
    /// The sender leaves the project (a host or co-host who may remove members takes it off the list).
    Leave,
    /// A y-protocols awareness update (cursors), relayed once per (origin, counter).
    Awareness { origin: String, counter: u64, data: Vec<u8> },
    /// Known addresses of members (for direct connections without address lookup).
    AddrBook(Vec<(String, EndpointAddr)>),
    /// On a separate stream: ask for a binary file by its BLAKE3 hash.
    BlobRequest { hash: [u8; 32] },
    BlobData { hash: [u8; 32], data: Vec<u8> },
    BlobMissing { hash: [u8; 32] },
}

impl Msg {
    /// Sent with the handshake key (epoch 0): readable by anyone with an invite, so never content.
    pub fn is_control(&self) -> bool {
        matches!(
            self,
            Msg::Hello { .. }
                | Msg::Welcome { .. }
                | Msg::Reject { .. }
                | Msg::Wipe(_)
                | Msg::Rosters(_)
                | Msg::RosterRequest { .. }
                | Msg::ViewerView(_)
                | Msg::KeyUpdate { .. }
                | Msg::InviteSecrets { .. }
                | Msg::AddrBook(_)
                | Msg::Leave
        )
    }
}

/// Seal a message: control messages with the handshake key (epoch 0), everything else with the
/// current content key. `None` if there is no content key yet.
pub fn seal(keys: &Keys, msg: &Msg) -> Option<Vec<u8>> {
    let epoch = if msg.is_control() { 0 } else { keys.current() };
    if epoch == 0 && !msg.is_control() {
        return None;
    }
    keys.seal(epoch, &postcard::to_allocvec(msg).ok()?).ok()
}

pub async fn write_frame(send: &mut SendStream, sealed: &[u8]) -> anyhow::Result<()> {
    if sealed.len() > MAX_FRAME {
        anyhow::bail!("message too large ({} bytes)", sealed.len());
    }
    send.write_all(&(sealed.len() as u32).to_be_bytes()).await?;
    send.write_all(sealed).await?;
    Ok(())
}

/// Read one raw sealed frame up to `max_len`, growing the buffer only as bytes arrive so a peer
/// cannot trigger a large allocation with a 4-byte length prefix alone.
pub async fn read_frame_capped(recv: &mut RecvStream, max_len: usize) -> anyhow::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    recv.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > max_len {
        anyhow::bail!("frame too large ({len} bytes)");
    }
    let mut buf = Vec::with_capacity(len.min(64 * 1024));
    let mut chunk = [0u8; 16 * 1024];
    while buf.len() < len {
        let want = (len - buf.len()).min(chunk.len());
        match recv.read(&mut chunk[..want]).await? {
            Some(0) => continue,
            Some(n) => buf.extend_from_slice(&chunk[..n]),
            None => anyhow::bail!("unexpected end of stream while reading frame"),
        }
    }
    Ok(buf)
}

/// Read one raw sealed frame (up to `MAX_FRAME`).
pub async fn read_frame(recv: &mut RecvStream) -> anyhow::Result<Vec<u8>> {
    read_frame_capped(recv, MAX_FRAME).await
}

/// Decode an opened frame. Content messages must not arrive under the handshake key.
pub fn decode(epoch: u64, plain: &[u8]) -> anyhow::Result<Msg> {
    let m: Msg = postcard::from_bytes(plain)?;
    if epoch == 0 && !m.is_control() {
        anyhow::bail!("content sent with the handshake key");
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_roundtrip() {
        let sk = iroh::SecretKey::generate();
        let t = Ticket {
            v: PROTOCOL_VERSION,
            share_id: [7; 16],
            project_name: "Paper".into(),
            host_id: sk.public().to_string(),
            entry: vec![EndpointAddr::new(sk.public()).with_ip_addr("127.0.0.1:4433".parse().unwrap())],
            handshake: [1; 32],
            invite: [2; 32],
            relay: RelayChoice::Custom("https://relay.example.org".into()),
        };
        let s = t.encode();
        assert!(s.starts_with(TICKET_PREFIX));
        let back = Ticket::decode(&format!("  {}\n", s)).unwrap();
        assert_eq!(back.share_id, t.share_id);
        assert_eq!(back.entry, t.entry);
        assert_eq!(back.relay, t.relay);
        assert!(Ticket::decode("velltex-collab:AAAA").is_err());
        assert!(Ticket::decode("https://example.org").is_err());
    }

    #[test]
    fn content_never_travels_under_the_handshake_key() {
        let m = Msg::Update(vec![1, 2, 3]);
        let plain = postcard::to_allocvec(&m).unwrap();
        assert!(decode(0, &plain).is_err());
        assert!(decode(1, &plain).is_ok());
        let c = Msg::RosterRequest { after: 3 };
        assert!(decode(0, &postcard::to_allocvec(&c).unwrap()).is_ok());
        // Without a content key, content is not sent at all.
        let keys = Keys::new(b"s", [1; 32], &Default::default());
        assert!(seal(&keys, &m).is_none());
        assert_eq!(keys.open(&seal(&keys, &c).unwrap()).unwrap().0, 0);
    }

    /// Every message variant, so a new one cannot be left out of the fingerprint below.
    fn every_variant(m: &Msg) -> &'static str {
        match m {
            Msg::Hello { .. } => "Hello",
            Msg::Welcome { .. } => "Welcome",
            Msg::Reject { .. } => "Reject",
            Msg::Wipe(_) => "Wipe",
            Msg::Rosters(_) => "Rosters",
            Msg::RosterRequest { .. } => "RosterRequest",
            Msg::ViewerView(_) => "ViewerView",
            Msg::KeyUpdate { .. } => "KeyUpdate",
            Msg::InviteSecrets { .. } => "InviteSecrets",
            Msg::SyncStep1(_) => "SyncStep1",
            Msg::SyncStep2(_) => "SyncStep2",
            Msg::Update(_) => "Update",
            Msg::Activity(_) => "Activity",
            Msg::ActivityHave(_) => "ActivityHave",
            Msg::Leave => "Leave",
            Msg::Awareness { .. } => "Awareness",
            Msg::AddrBook(_) => "AddrBook",
            Msg::BlobRequest { .. } => "BlobRequest",
            Msg::BlobData { .. } => "BlobData",
            Msg::BlobMissing { .. } => "BlobMissing",
        }
    }

    /// The wire format is frozen per protocol version: a fixed sample of every message, the
    /// invite ticket and the signed member list, encoded. If this fails, the format changed:
    /// raise `PROTOCOL_VERSION` (and the ALPN with it) and put the new fingerprint here, so
    /// builds that disagree refuse each other instead of misreading each other.
    #[test]
    fn wire_format_is_frozen_per_version() {
        const WIRE_FINGERPRINT: &str = "8689c0634c2d14cce982508ce53d1778d5b6d070b3a4a2ba37a2a8097ace05ad";
        assert_eq!(ALPN, format!("velltex/collab/{PROTOCOL_VERSION}").as_bytes(), "the ALPN follows the version");

        use super::super::roster::{CoHostPerms, MemberRole, Roster};
        use super::super::store::Entry;
        let sk = iroh::SecretKey::from_bytes(&[7; 32]);
        let id = sk.public().to_string();
        let addr = EndpointAddr::new(sk.public());
        let member = Member { id: id.clone(), name: "Bo".into(), role: MemberRole::CoHost, perms: CoHostPerms { invite: true, remove: false, roles: true }, added: 5 };
        let wipe = WipeOrder { id: "gone".into(), ts: 6, sig: vec![9; 64] };
        let mut r = Roster::genesis([1; 16], &id, "Ann", SyncMode::CoHosts, &[2; 32], &[3; 32], &[4; 32]);
        r.ts = 1_700_000_000_000;
        r.members.push(member.clone());
        r.banned.push("gone".into());
        r.wipe.push(wipe.clone());
        r.viewer_perms = ViewerPerms { activity: true, members: false };
        let signed = r.sign(&sk);
        let entry = SignedEntry {
            entry: Entry {
                actor: id.clone(), seq: 2, ts: 10, until: 11, name: "Ann".into(), action: "edited".into(),
                path: Some("main.tex".into()), subject: None, subject_name: None, detail: Some("x".into()),
            },
            sig: vec![8; 64],
        };
        let view = ViewerView {
            version: 4, host: id.clone(), host_name: "Ann".into(), mode: SyncMode::HostOnly, servers: vec![id.clone()],
            members: Some(vec![member]), viewer_perms: ViewerPerms::default(), key_epoch: 2, key_hash: [5; 32], ended: false,
        };
        let msgs = vec![
            Msg::Hello { version: PROTOCOL_VERSION, share_id: [1; 16], invite: Some([2; 32]), name: "Bo".into(), roster_version: 3, key_epoch: 1, addr: addr.clone() },
            Msg::Welcome { roster_version: 3, key_epoch: 1, addr: addr.clone() },
            Msg::Reject { reason: "no".into(), permanent: true, removed: true },
            Msg::Wipe(wipe),
            Msg::Rosters(vec![signed]),
            Msg::RosterRequest { after: 2 },
            Msg::ViewerView(view),
            Msg::KeyUpdate { epoch: 2, sealed: vec![1, 2] },
            Msg::InviteSecrets { sealed: vec![3] },
            Msg::SyncStep1(vec![4]),
            Msg::SyncStep2(vec![5]),
            Msg::Update(vec![6]),
            Msg::Activity(vec![entry]),
            Msg::ActivityHave(vec![(id.clone(), 2, 11)]),
            Msg::Leave,
            Msg::Awareness { origin: id.clone(), counter: 7, data: vec![7] },
            Msg::AddrBook(vec![(id.clone(), addr.clone())]),
            Msg::BlobRequest { hash: [6; 32] },
            Msg::BlobData { hash: [6; 32], data: vec![8] },
            Msg::BlobMissing { hash: [6; 32] },
        ];
        let names: std::collections::BTreeSet<&str> = msgs.iter().map(every_variant).collect();
        assert_eq!(names.len(), msgs.len(), "one sample per variant");
        let mut bytes = Vec::new();
        for relay in [RelayChoice::Public, RelayChoice::Custom("https://relay.example.org".into()), RelayChoice::Off] {
            let t = Ticket {
                v: PROTOCOL_VERSION, share_id: [1; 16], project_name: "Paper".into(), host_id: id.clone(), entry: vec![addr.clone()],
                handshake: [2; KEY_LEN], invite: [3; 32], relay,
            };
            bytes.extend(postcard::to_allocvec(&t).unwrap());
        }
        for m in &msgs {
            bytes.extend(postcard::to_allocvec(m).unwrap());
        }
        let fp = blake3::hash(&bytes).to_hex().to_string();
        assert_eq!(fp, WIRE_FINGERPRINT, "the collaboration wire format changed: raise PROTOCOL_VERSION and set WIRE_FINGERPRINT to {fp}");
    }
}
