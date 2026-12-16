//! Wire protocol: invite tickets, messages, and sealed length-prefixed frames on QUIC streams.

use super::crypto::{Keys, KEY_LEN};
use super::roster::{Member, SignedRoster, SyncMode, ViewerPerms, WipeOrder};
use super::store::SignedEntry;
use base64::Engine;
use iroh::endpoint::{RecvStream, SendStream};
use iroh::EndpointAddr;
use serde::{Deserialize, Serialize};

/// QUIC application protocol of VellTeX live collaboration.
pub const ALPN: &[u8] = b"velltex/collab/2";
pub const PROTOCOL_VERSION: u32 = 2;
/// Largest sealed frame accepted (a binary file is sent in one frame).
pub const MAX_FRAME: usize = 120 * 1024 * 1024;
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

/// Read one raw sealed frame.
pub async fn read_frame(recv: &mut RecvStream) -> anyhow::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    recv.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        anyhow::bail!("frame too large ({len} bytes)");
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf).await?;
    Ok(buf)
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
}
