//! A running collaboration session: one project, one iroh endpoint (its own key, so a person's
//! projects cannot be linked to each other by their network identity).
//!
//! Who connects to whom follows the sync mode the host chose (see `roster.rs`): everyone with
//! everyone (mesh, the default; works while the host is offline), through the host and co-hosts,
//! or through the host only. Every document update is passed on to the other connected members,
//! so it also reaches members that are not connected to its author. Each member records and signs
//! its own operations; the records are merged.
//!
//! This file holds the session's state and the operations the app calls; `net.rs` the connections.

use super::core::{ChangeKind, Core, Effects, Written, ORIGIN_DISK, ORIGIN_INIT, ORIGIN_LOCAL};
use super::crypto::{self, Keys};
use super::files;
use super::proto::{Msg, RelayChoice, Ticket, ViewerView, ALPN, PROTOCOL_VERSION};
use super::roster::{self, role_label, CoHostPerms, MemberRole, Role, Roster, SignedRoster, SyncMode, ViewerPerms};
use super::store::{self, ActivityLog, Entry, Op, Secrets, SessionConfig, SignedEntry};
use iroh::endpoint::{presets, BindOpts, Connection, VarInt};
use iroh::{Endpoint, EndpointAddr, RelayMap, RelayMode, RelayUrl, SecretKey};
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch, Notify, Semaphore};

/// Name of the hybrid post-quantum key exchange every peer connection must use.
pub const KEY_EXCHANGE: &str = "X25519MLKEM768";
/// A member counts as online this long after its last cursor update reached this computer.
const PRESENCE: Duration = Duration::from_secs(45);
/// A grouped edit entry is re-sent at most this often (the anti-entropy round sends the rest).
const REPUBLISH_EDIT_MS: i64 = 15_000;
/// Local history takes a version of a shared file at most this often while it keeps changing
/// (and once more when it stops).
const HISTORY_EVERY: Duration = Duration::from_secs(5);

pub(super) const CLOSE_NORMAL: u32 = 0;
pub(super) const CLOSE_REMOVED: u32 = 1;
pub(super) const CLOSE_DUPLICATE: u32 = 3;
/// The dialer's first frame failed authentication with the project's handshake key.
pub(super) const CLOSE_BAD_KEY: u32 = 4;
pub(super) const CLOSE_NOT_SERVED: u32 = 5;
/// The connection did not use the hybrid post-quantum key exchange.
pub(super) const CLOSE_NOT_PQ: u32 = 6;

/// Where a session reports what happened (the app forwards these to the window).
pub trait Events: Send + Sync {
    /// A document update the editor has not seen yet.
    fn doc_update(&self, root: &str, update: &[u8]);
    /// Connection state, members or permissions changed: ask for the status again.
    fn changed(&self, root: &str);
    fn activity(&self, root: &str, entries: &[Entry]);
    /// Files written to disk because of collaborators.
    fn files_written(&self, root: &str, paths: &[String]);
    /// A y-protocols awareness update (remote cursors) from another member.
    fn awareness(&self, root: &str, update: &[u8]);
    /// A shared text file was written (for local history).
    fn text_written(&self, root: &str, written: &Written);
    /// The host removed this member and had its copy deleted: close the project (unsaved changes
    /// are dropped, nothing may be written there any more). Sent again with `done` once deleted.
    fn wiped(&self, root: &str, detail: &str, done: bool);
    /// Files on this computer that are not shared because the project has the same name in another
    /// spelling (letter case or accents; one file on Windows and macOS): (file, the shared name).
    fn not_shared(&self, _root: &str, _files: &[(String, String)]) {}
}

pub struct NoEvents;
impl Events for NoEvents {
    fn doc_update(&self, _: &str, _: &[u8]) {}
    fn changed(&self, _: &str) {}
    fn activity(&self, _: &str, _: &[Entry]) {}
    fn files_written(&self, _: &str, _: &[String]) {}
    fn awareness(&self, _: &str, _: &[u8]) {}
    fn text_written(&self, _: &str, _: &Written) {}
    fn wiped(&self, _: &str, _: &str, _: bool) {}
}

/// How the app runs sessions.
#[derive(Clone)]
pub struct SessionOpts {
    /// Move files deleted by collaborators to the trash (off in tests).
    pub use_trash: bool,
    /// Where removals from projects are recorded (`store::removals_file`).
    pub removals: PathBuf,
    /// Tests: act like a modified app that skips the member-list check (`ListCheck`).
    #[cfg(test)]
    pub skips_list_check: bool,
}

/// Since the session started, has the member list been compared with the host's or a co-host's
/// (`Session::list_check`)?
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ListCheck {
    /// Not yet, and someone else can remove members or change roles: content (the document,
    /// activity, cursors and files) goes only to and from the host and co-hosts, and nobody new
    /// is admitted, so a member removed while this computer was away gets nothing through it.
    Waiting,
    /// Compared with the host or a co-host, or nobody else can change the list.
    Confirmed,
    /// None of them answered within `LIST_WAIT`: content goes to everyone the list names.
    Unconfirmed,
}

/// How long a member waits for the host or a co-host before syncing with the others anyway (longer
/// in tests, so a busy test machine does not give up before the host is back).
pub(super) const LIST_WAIT: Duration = Duration::from_secs(if cfg!(test) { 15 } else { 10 });

/// What this computer knows about the project's members.
pub(super) enum Membership {
    /// Has an invite, not admitted yet.
    Joining,
    /// Host, co-host or editor: the whole signed member list.
    Member(Vec<SignedRoster>),
    /// Read-only member: what the host and co-hosts tell it.
    Viewer(ViewerView),
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Link {
    /// Connected to at least one member (or hosting).
    Online,
    Connecting,
    Offline { detail: String },
    /// Removed, the host stopped sharing, or the invite was refused: no more connections.
    Removed { detail: String },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberStatus {
    pub id: String,
    pub short_id: String,
    pub name: String,
    pub role: &'static str,
    pub perms: CoHostPerms,
    pub online: bool,
    pub added: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub root: String,
    pub share_id: String,
    pub project_name: String,
    pub my_name: String,
    pub my_id: String,
    pub my_role: &'static str,
    /// Effective permissions (host: all; editors and read-only members: none).
    pub my_perms: CoHostPerms,
    pub host_id: String,
    pub host_name: String,
    pub mode: SyncMode,
    pub relay: RelayChoice,
    pub link: Link,
    /// Members currently connected to this computer.
    pub peers_online: usize,
    /// `None` when the host hides the member list from read-only members.
    pub members: Option<Vec<MemberStatus>>,
    pub viewer_perms: ViewerPerms,
    pub can_see_activity: bool,
    /// Files deleted on this computer while the project was closed, awaiting a decision.
    pub pending_deletions: Vec<String>,
    pub key_exchange: &'static str,
    pub key_epoch: u64,
    pub roster_version: u64,
    /// UDP port of this project's endpoint (kept across restarts; to forward with the relay off).
    pub port: Option<u16>,
}

pub(super) const PEER_QUEUE_CAP: usize = 512;

#[derive(Clone)]
pub(super) struct PeerTx {
    tx: mpsc::Sender<Msg>,
    conn: Connection,
}

impl PeerTx {
    pub fn new(tx: mpsc::Sender<Msg>, conn: Connection) -> Self {
        Self { tx, conn }
    }

    pub fn send(&self, msg: Msg) -> Result<(), ()> {
        let ephemeral = matches!(msg, Msg::Awareness { .. });
        match self.tx.try_send(msg) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) if ephemeral => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.conn.close(VarInt::from_u32(CLOSE_NORMAL), b"slow peer");
                Err(())
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Err(()),
        }
    }
}

pub(super) struct Peer {
    pub tx: PeerTx,
    /// Outgoing binary requests on this connection. The serving side enforces
    /// its own independent limit even when an older peer does not queue.
    pub fetch_slots: Arc<Semaphore>,
    pub conn: Connection,
    pub generation: u64,
    /// Endpoint id of whoever opened the connection (to drop duplicates the same way on both ends).
    pub dialer: String,
    /// When this connection was registered (for simultaneous-dial tie-breaks).
    pub connected_at: Instant,
    /// Newest content key epoch the peer has, as far as this computer knows.
    pub key_epoch: u64,
    /// Known only to the two ends of this connection (TLS exporter); seals secrets handed over.
    pub session_key: [u8; 32],
}

impl Drop for Peer {
    fn drop(&mut self) {
        // Wake requests waiting for a connection that closed or was replaced.
        self.fetch_slots.close();
    }
}

pub(super) struct DialState {
    pub next: Instant,
    pub failures: u32,
    pub inflight: bool,
}

pub struct Session {
    pub root: String,
    pub(super) dir: PathBuf,
    pub(super) account: String,
    pub(super) cfg: Mutex<SessionConfig>,
    pub(super) share_id: [u8; 16],
    pub(super) sk: SecretKey,
    pub(super) me: String,
    pub(super) keys: RwLock<Keys>,
    /// Invite secrets (editor, read-only), held by the host and co-hosts who may invite.
    pub(super) invites: Mutex<Option<([u8; 32], [u8; 32])>>,
    /// Until admitted: the invite secret to present.
    pub(super) join_invite: Mutex<Option<[u8; 32]>>,
    pub(super) membership: Mutex<Membership>,
    /// Content keys received before the member-list version that names them.
    pub(super) pending_keys: Mutex<Vec<(u64, [u8; 32])>>,
    pub core: Mutex<Core>,
    pub(super) endpoint: Endpoint,
    pub(super) peers: Mutex<HashMap<String, Peer>>,
    pub(super) activity: Mutex<ActivityLog>,
    /// Last time a grouped edit entry was sent, per sequence number.
    published: Mutex<HashMap<u64, i64>>,
    /// Per shared file: when local history last took a version, and whether a newer one waits.
    history: Mutex<HashMap<String, (Instant, bool)>>,
    pub(super) addrbook: Mutex<HashMap<String, EndpointAddr>>,
    pub(super) addr_dirty: AtomicBool,
    /// Awareness origin → (last counter, when).
    pub(super) presence: Mutex<HashMap<String, (u64, Instant)>>,
    aw_counter: AtomicU64,
    pub(super) events: Arc<dyn Events>,
    pub(super) stop_tx: watch::Sender<bool>,
    link: Mutex<Link>,
    /// Set once a first full exchange has been applied with a content key (joining).
    pub synced: watch::Sender<bool>,
    pub(super) inflight: Mutex<HashSet<[u8; 32]>>,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    pub(super) generation: AtomicU64,
    pub(super) rt: tokio::runtime::Handle,
    pub(super) dialing: Mutex<HashMap<String, DialState>>,
    pub(super) kick: Notify,
    pub(super) ever_connected: AtomicBool,
    pub(super) last_error: Mutex<Option<String>>,
    pub(super) started: Instant,
    removals: PathBuf,
    /// A read-only member was handed the host's order to delete its copy.
    pub(super) wipe_ordered: AtomicBool,
    /// The copy is being deleted: nothing may be written to the folder or the session any more.
    wiping: AtomicBool,
    /// Has the member list been compared since the session started (`content_with`)?
    pub(super) list_check: Mutex<ListCheck>,
    /// Peers' sync requests (state vectors) held back until then.
    pub(super) held_sync: Mutex<HashMap<String, Vec<u8>>>,
}

pub fn clean_name(s: &str) -> String {
    let n: String = s.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(60).collect();
    if n.is_empty() { "Anonymous".into() } else { n }
}

pub(super) fn short(id: &str) -> String {
    id.chars().take(10).collect()
}

pub(super) fn mode_label(m: SyncMode) -> &'static str {
    match m {
        SyncMode::Mesh => "mesh",
        SyncMode::CoHosts => "coHosts",
        SyncMode::HostOnly => "hostOnly",
    }
}

fn viewer_perms_label(p: ViewerPerms) -> String {
    let v: Vec<&str> = [(p.activity, "activity"), (p.members, "members")].into_iter().filter_map(|(on, n)| on.then_some(n)).collect();
    if v.is_empty() { "none".into() } else { v.join(",") }
}

pub(super) fn key_label(epoch: u64) -> Vec<u8> {
    let mut l = b"velltex-collab content key ".to_vec();
    l.extend_from_slice(&epoch.to_be_bytes());
    l
}
pub(super) const INVITES_LABEL: &[u8] = b"velltex-collab invite secrets";

/// What a read-only member is told about a member-list version.
pub(super) fn view_of(r: &Roster) -> ViewerView {
    let mut servers = vec![r.host.clone()];
    servers.extend(r.members.iter().filter(|m| m.role == MemberRole::CoHost).map(|m| m.id.clone()));
    ViewerView {
        version: r.version,
        host: r.host.clone(),
        host_name: r.host_name.clone(),
        mode: r.mode,
        servers,
        members: r.viewer_perms.members.then(|| r.members.clone()),
        viewer_perms: r.viewer_perms,
        key_epoch: r.key_epoch,
        key_hash: r.key_hash,
        ended: r.ended,
    }
}

/// Check a whole chain: version 1 from the host, then every version allowed by the one before.
pub(super) fn validate_chain(list: &[SignedRoster], host: &str, share_id: &[u8; 16]) -> anyhow::Result<()> {
    let first = list.first().ok_or_else(|| anyhow::anyhow!("empty member list"))?;
    first.check_genesis(host, share_id)?;
    for w in list.windows(2) {
        w[1].check_transition(&w[0])?;
    }
    Ok(())
}

fn endpoint_builder(secret: &[u8; 32], relay: &RelayChoice) -> anyhow::Result<iroh::endpoint::Builder> {
    let builder = match relay {
        RelayChoice::Public => Endpoint::builder(presets::N0),
        RelayChoice::Custom(url) => {
            if !url.starts_with("https://") {
                anyhow::bail!("the relay address must start with https://");
            }
            let u: RelayUrl = url.parse().map_err(|_| anyhow::anyhow!("not a valid relay address: {url}"))?;
            Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Custom(RelayMap::from(u)))
        }
        RelayChoice::Off => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled),
    };
    Ok(builder.crypto_provider(crypto::pq_crypto_provider()).secret_key(SecretKey::from_bytes(secret)).alpns(vec![ALPN.to_vec()]))
}

/// Bind the project's endpoint on the port it had before (so members that saved its address
/// still reach it, which matters with the relay off), or on a new one if that port is taken.
/// Endpoints of stopped sessions still closing, by endpoint id. Closing waits until peers
/// acknowledge, which a peer that is gone (or a connection attempt to it) never does, for up to
/// about 3 s; so it happens in the background, and the same project opened again waits for it
/// (its port is free again, and relays never see the same key twice).
static CLOSING: Mutex<Vec<(iroh::PublicKey, tokio::task::JoinHandle<()>)>> = Mutex::new(Vec::new());

fn close_in_background(rt: &tokio::runtime::Handle, ep: Endpoint) {
    let id = ep.id();
    let h = rt.spawn(async move { ep.close().await });
    CLOSING.lock().push((id, h));
}

/// Wait (at most `limit`) until the endpoint with this id, if one is closing, has closed.
/// Returns `true` if there was a closing endpoint to wait for.
pub(super) async fn wait_closed(id: iroh::PublicKey, limit: Duration) -> bool {
    let pending: Vec<_> = {
        let mut all = CLOSING.lock();
        all.retain(|(_, h)| !h.is_finished());
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *all).into_iter().partition(|(i, _)| *i == id);
        *all = rest;
        mine
    };
    let waited = !pending.is_empty();
    for (_, h) in pending {
        let _ = tokio::time::timeout(limit, h).await;
    }
    waited
}

async fn bind_endpoint(secret: &[u8; 32], relay: &RelayChoice, port: Option<u16>) -> anyhow::Result<Endpoint> {
    let waited = wait_closed(SecretKey::from_bytes(secret).public(), Duration::from_secs(5)).await;
    if let Some(p) = port.filter(|p| *p != 0) {
        // Closed is not quite let go: the project's previous endpoint can hold the port a moment
        // longer (on Linux until its last tasks end), so retry briefly when a previous endpoint was closing.
        let until = Instant::now() + Duration::from_millis(if waited { 2000 } else { 250 });
        loop {
            let fixed = endpoint_builder(secret, relay)?
                .bind_addr((Ipv4Addr::UNSPECIFIED, p))?
                .bind_addr_with_opts((Ipv6Addr::UNSPECIFIED, p), BindOpts::default().set_is_required(false))?;
            match fixed.bind().await {
                Ok(ep) => return Ok(ep),
                Err(_) if Instant::now() < until => tokio::time::sleep(Duration::from_millis(50)).await,
                Err(e) => {
                    eprintln!("collab: port {p} is not free ({e}); using another one");
                    break;
                }
            }
        }
    }
    Ok(endpoint_builder(secret, relay)?.bind().await?)
}

fn ipv4_port(ep: &Endpoint) -> Option<u16> {
    let addrs = ep.bound_sockets();
    addrs.iter().find(|a| a.is_ipv4()).or_else(|| addrs.first()).map(|a| a.port())
}

impl Session {
    /// Start a session from its saved state. A host with no saved document takes in the folder;
    /// anyone with a saved document takes in what changed on disk while the project was closed;
    /// a new member starts empty and waits to be admitted.
    pub async fn start(mut cfg: SessionConfig, secrets: Secrets, events: Arc<dyn Events>, opts: SessionOpts) -> anyhow::Result<Arc<Session>> {
        let dir = cfg.dir();
        let account = cfg.account();
        let root = PathBuf::from(&cfg.root);
        let saved_doc = store::load_doc(&dir);
        let manifest = store::load_manifest(&dir);
        let chain = store::load_rosters(&dir);
        let membership = if !chain.is_empty() {
            Membership::Member(chain)
        } else if let Some(v) = store::load_view(&dir) {
            Membership::Viewer(v)
        } else {
            Membership::Joining
        };
        let share_id: [u8; 16] = files::hex_decode(&cfg.share_id).and_then(|b| b.try_into().ok()).ok_or_else(|| anyhow::anyhow!("damaged share id"))?;
        let mut core = Core::new(&root, saved_doc.as_deref())?;
        core.use_trash = opts.use_trash;
        if matches!(membership, Membership::Viewer(_)) {
            core.set_read_only(true);
        }
        let sk = SecretKey::from_bytes(&secrets.endpoint);
        let me = sk.public().to_string();
        // Someone else may have removed a member or changed a role while this computer was away.
        let others_change_list = match &membership {
            Membership::Member(chain) => chain.last().is_some_and(|l| {
                let r = &l.roster;
                r.host != me || r.members.iter().any(|m| m.id != me && r.role(&m.id).is_some_and(|x| x.is_server() && (x.perms().remove || x.perms().roles)))
            }),
            _ => false,
        };
        #[allow(unused_mut)]
        let mut list_check = if others_change_list { ListCheck::Waiting } else { ListCheck::Confirmed };
        #[cfg(test)]
        if opts.skips_list_check {
            list_check = ListCheck::Confirmed;
        }
        let endpoint = bind_endpoint(&secrets.endpoint, &cfg.relay, cfg.port).await?;
        let port = ipv4_port(&endpoint);
        if port.is_some() && port != cfg.port {
            cfg.port = port;
            cfg.save()?;
        }
        let is_host = cfg.host_id == me;
        let gone = cfg.gone.clone();
        let (stop_tx, _) = watch::channel(false);
        let (synced, _) = watch::channel(false);
        let s = Arc::new(Session {
            root: cfg.root.clone(),
            dir: dir.clone(),
            account,
            share_id,
            keys: RwLock::new(Keys::new(&share_id, secrets.handshake, &secrets.content)),
            invites: Mutex::new(secrets.invites),
            join_invite: Mutex::new(secrets.join_invite),
            membership: Mutex::new(membership),
            pending_keys: Mutex::new(Vec::new()),
            core: Mutex::new(core),
            endpoint,
            peers: Mutex::new(HashMap::new()),
            activity: Mutex::new(ActivityLog::load(&dir, &me)),
            published: Mutex::new(HashMap::new()),
            history: Mutex::new(HashMap::new()),
            addrbook: Mutex::new(store::load_addrbook(&dir)),
            addr_dirty: AtomicBool::new(false),
            presence: Mutex::new(HashMap::new()),
            aw_counter: AtomicU64::new(store::now_ms() as u64 * 1000),
            events,
            stop_tx,
            link: Mutex::new(match &gone {
                Some(g) => Link::Removed { detail: g.clone() },
                None if is_host => Link::Online,
                None => Link::Connecting,
            }),
            synced,
            inflight: Mutex::new(HashSet::new()),
            watcher: Mutex::new(None),
            generation: AtomicU64::new(1),
            rt: tokio::runtime::Handle::current(),
            dialing: Mutex::new(HashMap::new()),
            kick: Notify::new(),
            ever_connected: AtomicBool::new(false),
            last_error: Mutex::new(None),
            started: Instant::now(),
            removals: opts.removals,
            wipe_ordered: AtomicBool::new(false),
            wiping: AtomicBool::new(false),
            list_check: Mutex::new(list_check),
            held_sync: Mutex::new(HashMap::new()),
            sk,
            me,
            cfg: Mutex::new(cfg),
        });
        let origin = if saved_doc.is_some() {
            Some(ORIGIN_DISK)
        } else if is_host {
            Some(ORIGIN_INIT)
        } else {
            None
        };
        if let Some(origin) = origin {
            let fx = s.core.lock().import_folder(origin, manifest.as_ref());
            s.after(fx, None, origin, None);
        }
        s.start_watcher()?;
        s.rt.spawn(s.clone().tick_loop());
        // Even when no longer a member: a member whose list is out of date is told why it is
        // refused (see `admit_decision`), and drops this one from its list.
        s.rt.spawn(s.clone().accept_loop());
        if gone.is_none() {
            s.rt.spawn(s.clone().dial_loop());
        }
        Ok(s)
    }

    pub fn my_id(&self) -> &str {
        &self.me
    }

    pub fn is_host(&self) -> bool {
        self.cfg.lock().host_id == self.me
    }

    pub(super) fn stopped(&self) -> bool {
        *self.stop_tx.borrow()
    }

    pub(super) fn gone(&self) -> Option<String> {
        self.cfg.lock().gone.clone()
    }

    pub(super) fn latest_signed(&self) -> Option<SignedRoster> {
        match &*self.membership.lock() {
            Membership::Member(c) => c.last().cloned(),
            _ => None,
        }
    }

    pub(super) fn latest(&self) -> Option<Roster> {
        match &*self.membership.lock() {
            Membership::Member(c) => c.last().map(|s| s.roster.clone()),
            _ => None,
        }
    }

    /// Member-list versions after `after`.
    pub(super) fn rosters_after(&self, after: u64) -> Vec<SignedRoster> {
        match &*self.membership.lock() {
            Membership::Member(c) => c.iter().skip(after as usize).cloned().collect(),
            _ => Vec::new(),
        }
    }

    pub(super) fn roster_version(&self) -> u64 {
        match &*self.membership.lock() {
            Membership::Member(c) => c.last().map(|s| s.roster.version).unwrap_or(0),
            // Read-only members and new members get the whole list if they become editors.
            _ => 0,
        }
    }

    pub(super) fn is_joining(&self) -> bool {
        matches!(*self.membership.lock(), Membership::Joining)
    }

    pub(super) fn my_role(&self) -> Option<Role> {
        match &*self.membership.lock() {
            Membership::Member(c) => c.last().and_then(|s| s.roster.role(&self.me)),
            Membership::Viewer(_) => Some(Role::Viewer),
            Membership::Joining => None,
        }
    }

    /// Another member's role as this computer knows it. A read-only member knows only the
    /// host and co-hosts; a new member only who can admit it.
    pub(super) fn peer_role(&self, id: &str) -> Option<Role> {
        let (host_id, entry): (String, Vec<String>) = {
            let cfg = self.cfg.lock();
            (cfg.host_id.clone(), cfg.entry.iter().map(|a| a.id.to_string()).collect())
        };
        match &*self.membership.lock() {
            Membership::Member(c) => c.last().and_then(|s| s.roster.role(id)),
            Membership::Viewer(v) => {
                if id == v.host {
                    Some(Role::Host)
                } else if v.servers.iter().any(|x| x == id) {
                    Some(Role::CoHost(CoHostPerms::default()))
                } else {
                    None
                }
            }
            Membership::Joining => {
                if id == host_id {
                    Some(Role::Host)
                } else if entry.iter().any(|x| x == id) {
                    Some(Role::CoHost(CoHostPerms { invite: true, ..Default::default() }))
                } else {
                    None
                }
            }
        }
    }

    /// May content (the document, activity, cursors and files) go to and come from this peer?
    /// Until the member list is confirmed (`ListCheck::Waiting`), only the host and co-hosts.
    pub(super) fn content_with(&self, id: &str) -> bool {
        self.peer_role(id).is_some_and(|r| r.is_server() || *self.list_check.lock() != ListCheck::Waiting)
    }

    /// A host or co-host has shown its member list (`their_version` is the newest it had when the
    /// connection opened): once this computer has caught up with it, the list is confirmed.
    pub(super) fn check_list_with(self: &Arc<Self>, id: &str, their_version: u64) {
        if *self.list_check.lock() == ListCheck::Waiting && self.peer_role(id).is_some_and(|r| r.is_server()) && self.roster_version() >= their_version {
            self.open_content(ListCheck::Confirmed);
        }
    }

    /// Nobody to confirm the member list with in time: sync with everyone it names.
    fn list_wait_over(self: &Arc<Self>) {
        if *self.list_check.lock() == ListCheck::Waiting && self.started.elapsed() >= LIST_WAIT {
            self.open_content(ListCheck::Unconfirmed);
        }
    }

    /// Stop holding content back: sync with the members it was held from.
    fn open_content(self: &Arc<Self>, to: ListCheck) {
        {
            let mut c = self.list_check.lock();
            if *c != ListCheck::Waiting {
                return;
            }
            *c = to;
        }
        let held = std::mem::take(&mut *self.held_sync.lock());
        let sv = self.core.lock().state_vector();
        let visible = self.activity_entries_visible();
        for (id, tx) in self.peer_senders() {
            if !self.content_with(&id) || self.peer_role(&id).is_some_and(|r| r.is_server()) {
                continue;
            }
            if let Some(Ok(d)) = held.get(&id).map(|theirs| self.core.lock().diff(theirs)) {
                let _ = tx.send(Msg::SyncStep2(d));
            }
            let _ = tx.send(Msg::SyncStep1(sv.clone()));
            if visible && self.may_see_activity(&id) {
                let have = self.activity.lock().have();
                let _ = tx.send(Msg::ActivityHave(have));
            }
        }
        self.events.changed(&self.root);
    }

    fn viewer_perms(&self) -> ViewerPerms {
        match &*self.membership.lock() {
            Membership::Member(c) => c.last().map(|s| s.roster.viewer_perms).unwrap_or_default(),
            Membership::Viewer(v) => v.viewer_perms,
            Membership::Joining => ViewerPerms::default(),
        }
    }

    /// May this peer receive activity entries?
    pub(super) fn may_see_activity(&self, id: &str) -> bool {
        match self.peer_role(id) {
            Some(Role::Viewer) => self.viewer_perms().activity,
            Some(_) => true,
            None => false,
        }
    }

    /// May this peer learn who the members are (names in cursors, addresses)?
    pub(super) fn may_see_members(&self, id: &str) -> bool {
        match self.peer_role(id) {
            Some(Role::Viewer) => self.viewer_perms().members,
            Some(_) => true,
            None => false,
        }
    }

    /// Ids this computer would hand a content key to (members in good standing it knows).
    pub(super) fn good_standing(&self) -> HashSet<String> {
        match &*self.membership.lock() {
            Membership::Member(c) => {
                let r = &c.last().expect("chain").roster;
                let mut s: HashSet<String> = r.members.iter().map(|m| m.id.clone()).collect();
                s.insert(r.host.clone());
                s.retain(|x| !r.is_banned(x));
                s
            }
            Membership::Viewer(v) => v.servers.iter().cloned().collect(),
            Membership::Joining => HashSet::new(),
        }
    }

    pub(super) fn peer_senders(&self) -> Vec<(String, PeerTx)> {
        self.peers.lock().iter().map(|(id, p)| (id.clone(), p.tx.clone())).collect()
    }

    /// Send to every connected peer but `except` for whom `to` says yes.
    pub(super) fn broadcast(&self, msg: Msg, except: Option<&str>, to: impl Fn(&str) -> bool) {
        for (id, tx) in self.peer_senders() {
            if Some(id.as_str()) != except && to(&id) {
                let _ = tx.send(msg.clone());
            }
        }
    }

    pub(super) fn save_secrets(&self) {
        let s = {
            let k = self.keys.read();
            Secrets { endpoint: self.sk.to_bytes(), handshake: k.handshake(), content: k.content(), invites: *self.invites.lock(), join_invite: *self.join_invite.lock() }
        };
        if let Err(e) = s.save(&self.dir, &self.account) {
            eprintln!("collab: could not store keys: {e:#}");
        }
    }

    pub(super) fn set_link(&self, l: Link) {
        let changed = {
            let mut cur = self.link.lock();
            let c = *cur != l;
            *cur = l;
            c
        };
        if changed {
            self.events.changed(&self.root);
        }
    }

    pub(super) fn update_link(&self) {
        if let Some(g) = self.gone() {
            self.set_link(Link::Removed { detail: g });
            return;
        }
        let n = self.peers.lock().len();
        let l = if self.is_host() || n > 0 {
            Link::Online
        } else if !self.ever_connected.load(Ordering::SeqCst) && self.started.elapsed() < Duration::from_secs(20) {
            Link::Connecting
        } else if self.is_joining() {
            let e = self.last_error.lock().clone();
            Link::Offline { detail: e.unwrap_or_else(|| "Cannot reach whoever sent the invite.".into()) }
        } else if self.dial_targets().is_empty() {
            Link::Offline { detail: "Nobody to sync with right now in this sync mode.".into() }
        } else {
            Link::Offline { detail: "No other member is reachable right now.".into() }
        };
        self.set_link(l);
    }

    /// Removed, ended or refused: stop all connections (local editing goes on).
    pub(super) fn set_gone(&self, reason: String) {
        {
            let mut cfg = self.cfg.lock();
            if cfg.gone.is_some() {
                return;
            }
            cfg.gone = Some(reason.clone());
            let _ = cfg.save();
        }
        // (A moment later, so what was just queued for them still goes out.)
        let peers: Vec<Peer> = self.peers.lock().drain().map(|(_, p)| p).collect();
        self.rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(800)).await;
            for p in peers {
                p.conn.close(VarInt::from_u32(CLOSE_NORMAL), b"left");
            }
        });
        self.set_link(Link::Removed { detail: reason });
        self.kick.notify_one();
        self.events.changed(&self.root);
    }

    /// No longer a member (removed, left, or sharing ended), learned from `added`: pass those
    /// versions on to the editors still connected here, whose list may be out of date, so they
    /// drop this member too instead of syncing with it.
    fn tell_before_going(&self, old: &Roster, added: &[SignedRoster], from: Option<&str>) {
        for (id, tx) in self.peer_senders() {
            if Some(id.as_str()) != from && old.role(&id).is_some_and(|r| r.can_edit()) {
                let _ = tx.send(Msg::Rosters(added.to_vec()));
            }
        }
    }

    /// The folder that may be deleted when the host asks: a member's copy, still where VellTeX
    /// made it when joining (never the host's own project, never a folder moved elsewhere).
    fn wipe_target(&self) -> Option<PathBuf> {
        let cfg = self.cfg.lock();
        let parent = cfg.joined_into.as_deref()?;
        let root = Path::new(&cfg.root);
        let in_place = root.file_name().is_some()
            && root.parent().is_some_and(|p| crate::util::normalize_for_compare(p) == crate::util::normalize_for_compare(Path::new(parent)));
        (in_place && cfg.host_id != self.me).then(|| root.to_path_buf())
    }

    /// Removed from the project (`headline` says by whom). Recorded, so this copy never syncs
    /// again and only a link made after the removal brings this computer back (as a new member);
    /// with the host's order, the copy is deleted.
    pub(super) fn removed(self: &Arc<Self>, headline: &str, wipe: bool) {
        if self.gone().is_some() && !wipe {
            return;
        }
        let target = if wipe { self.wipe_target() } else { None };
        // Invite links of the versions this member was in: links made then are refused later.
        let old_invites: Vec<[u8; 32]> = match &*self.membership.lock() {
            Membership::Member(chain) => {
                let mut v: Vec<[u8; 32]> = Vec::new();
                for r in chain.iter().map(|s| &s.roster).take_while(|r| !r.is_banned(&self.me)) {
                    for h in [r.invite_hash, r.viewer_invite_hash] {
                        if !v.contains(&h) {
                            v.push(h);
                        }
                    }
                }
                v
            }
            _ => Vec::new(),
        };
        let rec = {
            let cfg = self.cfg.lock();
            store::RemovalRecord {
                share_id: cfg.share_id.clone(),
                project_name: cfg.project_name.clone(),
                old_invites,
                root: cfg.root.clone(),
                at: store::now_ms(),
                wipe: target.as_ref().map(|t| t.to_string_lossy().to_string()),
                wiped: false,
                readmitted: false,
            }
        };
        if let Err(e) = store::note_removal(&self.removals, rec) {
            eprintln!("collab: could not record the removal: {e:#}");
        }
        let detail = if target.is_some() {
            format!("{headline} The host had your copy of the project deleted from this computer.")
        } else {
            format!("{headline} Your copy of the files stays on this computer.")
        };
        self.set_gone(detail.clone());
        if let Some(t) = target {
            self.start_wipe(t, detail);
        }
    }

    pub fn is_wiping(&self) -> bool {
        self.wiping.load(Ordering::SeqCst)
    }

    /// Delete this member's copy for good: stop everything, let the window close the project,
    /// then delete the folder and the session (document, keys, history). If the folder cannot be
    /// deleted yet, the next start of the app finishes it (`finish_pending_wipes`).
    fn start_wipe(self: &Arc<Self>, target: PathBuf, detail: String) {
        if self.wiping.swap(true, Ordering::SeqCst) {
            return;
        }
        let s = self.clone();
        self.rt.spawn(async move {
            s.stop_tx.send_replace(true);
            *s.watcher.lock() = None;
            let peers: Vec<Peer> = s.peers.lock().drain().map(|(_, p)| p).collect();
            for p in peers {
                p.conn.close(VarInt::from_u32(CLOSE_NORMAL), b"wiped");
            }
            // Tell the window immediately so it closes the project and releases file handles.
            s.events.wiped(&s.root, &detail, false);
            close_in_background(&s.rt, s.endpoint.clone());
            // Give the window a moment to close the project and let go of its files.
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let cfg = s.cfg.lock().clone();
            let mut done = false;
            for _ in 0..20 {
                if store::delete_copy(&target).is_ok() {
                    done = true;
                    break;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Secrets::delete(&s.dir, &s.account);
            let _ = std::fs::remove_dir_all(&s.dir);
            if done {
                store::mark_wiped(&s.removals, &cfg.share_id, &cfg.root);
            } else {
                eprintln!("collab: could not delete {} yet; trying again at the next start", target.display());
            }
            s.events.wiped(&s.root, &detail, true);
        });
    }

    /// Whom to connect to.
    pub(super) fn dial_targets(&self) -> Vec<String> {
        if self.gone().is_some() {
            return Vec::new();
        }
        let entry: Vec<String> = self.cfg.lock().entry.iter().map(|a| a.id.to_string()).collect();
        match &*self.membership.lock() {
            Membership::Joining => entry,
            Membership::Member(c) => c.last().map(|s| s.roster.dial_targets(&self.me)).unwrap_or_default(),
            Membership::Viewer(v) => {
                if v.mode == SyncMode::HostOnly {
                    vec![v.host.clone()]
                } else {
                    v.servers.iter().filter(|x| **x != self.me).cloned().collect()
                }
            }
        }
    }

    pub async fn stop(self: &Arc<Self>) {
        if self.is_wiping() {
            return;
        }
        self.stop_tx.send_replace(true);
        *self.watcher.lock() = None;
        let peers: Vec<Peer> = self.peers.lock().drain().map(|(_, p)| p).collect();
        for p in peers {
            p.conn.close(VarInt::from_u32(CLOSE_NORMAL), b"session stopped");
        }
        self.flush();
        self.history_round(true);
        self.persist();
        // The peers were told above; the endpoint finishes closing in the background.
        close_in_background(&self.rt, self.endpoint.clone());
    }

    // ------------------------------------------------------------------ status

    pub fn status(&self) -> Status {
        let cfg = self.cfg.lock().clone();
        let connected: HashSet<String> = self.peers.lock().keys().cloned().collect();
        let present: HashSet<String> = self.presence.lock().iter().filter(|(_, (_, t))| t.elapsed() < PRESENCE).map(|(k, _)| k.clone()).collect();
        let online = |id: &str| id == self.me || connected.contains(id) || present.contains(id);
        let row = |id: &str, name: &str, role: &'static str, perms: CoHostPerms, added: i64| MemberStatus {
            id: id.to_string(),
            short_id: short(id),
            name: name.to_string(),
            role,
            perms,
            online: online(id),
            added,
        };
        let (my_role, my_perms, host_name, mode, members, viewer_perms, version) = match &*self.membership.lock() {
            Membership::Member(c) => {
                let r = &c.last().expect("chain").roster;
                let role = r.role(&self.me);
                let mut list = vec![row(&r.host, &r.host_name, "host", CoHostPerms::ALL, c[0].roster.ts)];
                list.extend(r.members.iter().map(|m| row(&m.id, &m.name, role_label(m.role), m.perms, m.added)));
                (role.map(|x| x.label()).unwrap_or("editor"), role.map(|x| x.perms()).unwrap_or_default(), r.host_name.clone(), r.mode, Some(list), r.viewer_perms, r.version)
            }
            Membership::Viewer(v) => {
                let members = v.members.as_ref().map(|ms| {
                    let mut list = vec![row(&v.host, &v.host_name, "host", CoHostPerms::ALL, 0)];
                    list.extend(ms.iter().map(|m| row(&m.id, &m.name, role_label(m.role), m.perms, m.added)));
                    list
                });
                ("viewer", CoHostPerms::default(), v.host_name.clone(), v.mode, members, v.viewer_perms, v.version)
            }
            Membership::Joining => ("editor", CoHostPerms::default(), String::new(), SyncMode::Mesh, None, ViewerPerms::default(), 0),
        };
        Status {
            root: cfg.root,
            share_id: cfg.share_id,
            project_name: cfg.project_name,
            my_name: cfg.my_name,
            my_id: self.me.clone(),
            my_role,
            my_perms,
            host_id: cfg.host_id,
            host_name,
            mode,
            relay: cfg.relay,
            link: self.link.lock().clone(),
            peers_online: connected.len(),
            members,
            viewer_perms,
            can_see_activity: my_role != "viewer" || viewer_perms.activity,
            pending_deletions: self.core.lock().held(),
            key_exchange: KEY_EXCHANGE,
            key_epoch: self.keys.read().current(),
            roster_version: version,
            port: cfg.port,
        }
    }

    // ------------------------------------------------------------------ activity

    /// The activity record, if this member may see it.
    pub fn activity_entries(&self) -> Vec<Entry> {
        if self.my_role() == Some(Role::Viewer) && !self.viewer_perms().activity {
            return Vec::new();
        }
        self.activity.lock().all().into_iter().map(|e| e.entry).collect()
    }

    /// Record and sign an operation of this member (read-only members record nothing).
    pub(super) fn record(&self, op: Op) {
        if self.gone().is_some() || !self.my_role().is_some_and(|r| r.can_edit()) {
            return;
        }
        let name = self.cfg.lock().my_name.clone();
        let e = self.activity.lock().record(&self.sk, &name, op);
        // A grouped edit entry changes with every keystroke: pass it on now and then only.
        if e.entry.until != e.entry.ts {
            let mut p = self.published.lock();
            let last = p.get(&e.entry.seq).copied().unwrap_or(e.entry.ts);
            if e.entry.until - last < REPUBLISH_EDIT_MS {
                return;
            }
            p.insert(e.entry.seq, e.entry.until);
        }
        self.publish_activity(vec![e], None);
    }

    pub(super) fn publish_activity(&self, entries: Vec<SignedEntry>, except: Option<&str>) {
        if entries.is_empty() {
            return;
        }
        let plain: Vec<Entry> = entries.iter().map(|e| e.entry.clone()).collect();
        self.events.activity(&self.root, &plain);
        self.broadcast(Msg::Activity(entries), except, |id| self.may_see_activity(id));
    }

    // ------------------------------------------------------------------ local changes

    /// An update from this computer's editor.
    pub fn push_local(self: &Arc<Self>, update: &[u8]) -> anyhow::Result<()> {
        // The role is checked too: it changes a moment before the document is made read-only.
        let viewer = matches!(*self.membership.lock(), Membership::Viewer(_));
        if viewer || self.core.lock().is_read_only() {
            anyhow::bail!("You have read-only access to this project.");
        }
        let fx = self.core.lock().apply_update(update, ORIGIN_LOCAL)?;
        self.after(fx, Some(update), ORIGIN_LOCAL, None);
        Ok(())
    }

    /// Write pending files now (before a compile reads them).
    pub fn flush(self: &Arc<Self>) {
        if self.is_wiping() {
            return;
        }
        let flushed = self.core.lock().flush_writes();
        // Saves made here that the folder watcher had not taken in yet were merged first.
        for fx in flushed.merged {
            self.after(fx, None, ORIGIN_DISK, None);
        }
        let written = flushed.written;
        if written.is_empty() {
            return;
        }
        for w in &written {
            let due = {
                let mut h = self.history.lock();
                match h.get_mut(&w.path) {
                    Some((last, waiting)) if last.elapsed() < HISTORY_EVERY => {
                        *waiting = true;
                        false
                    }
                    _ => {
                        h.insert(w.path.clone(), (Instant::now(), false));
                        true
                    }
                }
            };
            if due {
                self.events.text_written(&self.root, w);
            }
        }
        let paths: Vec<String> = written.into_iter().map(|w| w.path).collect();
        self.events.files_written(&self.root, &paths);
    }

    /// Give local history the versions that waited (`all`: regardless of time, when stopping).
    fn history_round(&self, all: bool) {
        if self.is_wiping() {
            return;
        }
        let due: Vec<String> = {
            let mut h = self.history.lock();
            h.iter_mut()
                .filter(|(_, (last, waiting))| *waiting && (all || last.elapsed() >= HISTORY_EVERY))
                .map(|(p, (last, waiting))| {
                    *last = Instant::now();
                    *waiting = false;
                    p.clone()
                })
                .collect()
        };
        for path in due {
            let text = self.core.lock().text(&path);
            if let Some(new) = text {
                self.events.text_written(&self.root, &Written { path, old: None, new });
            }
        }
    }

    pub fn set_meta(self: &Arc<Self>, pairs: &[(&str, &str)]) {
        let fx = self.core.lock().set_meta(pairs);
        self.after(fx, None, ORIGIN_LOCAL, None);
    }

    /// Something changed on disk (folder watcher).
    fn ingest_disk(self: &Arc<Self>, rel: &str) {
        if rel.is_empty() || rel.split('/').any(|seg| matches!(seg.to_lowercase().as_str(), ".velltex" | ".git" | ".svn" | ".hg" | "node_modules" | "__pycache__" | ".vscode" | ".idea" | "_minted")) {
            return;
        }
        let abs = Path::new(&self.root).join(rel);
        let mut targets: Vec<String> = Vec::new();
        match std::fs::symlink_metadata(&abs) {
            Ok(md) if md.file_type().is_symlink() => return,
            Ok(md) if md.is_dir() => {
                // A folder was moved or copied in: take in everything below it.
                targets.extend(files::scan(&abs).into_iter().map(|f| format!("{rel}/{f}")));
            }
            Ok(_) => {
                targets.push(rel.to_string());
            }
            Err(_) => {
                targets.push(rel.to_string());
                // A deleted folder: everything the document has below it is gone too.
                let prefix = format!("{rel}/");
                targets.extend(self.core.lock().file_paths().into_iter().filter(|p| p.starts_with(&prefix)));
            }
        }
        for t in targets {
            let fx = self.core.lock().ingest_path(&t);
            self.after(fx, None, ORIGIN_DISK, None);
        }
    }

    /// Spread the effects of a change: pass the update on, tell the editor, record this member's
    /// own operations, and fetch binary files this computer lacks.
    pub(super) fn after(self: &Arc<Self>, fx: Effects, received: Option<&[u8]>, origin: &str, from_peer: Option<&str>) {
        if !fx.not_shared.is_empty() {
            self.events.not_shared(&self.root, &fx.not_shared);
        }
        if fx.changed {
            let update = received.map(<[u8]>::to_vec).or_else(|| fx.update.clone());
            if let Some(u) = update {
                if origin != ORIGIN_INIT {
                    self.broadcast(Msg::Update(u.clone()), from_peer, |_| true);
                }
                if origin != ORIGIN_LOCAL {
                    self.events.doc_update(&self.root, &u);
                }
            }
        }
        if origin == ORIGIN_LOCAL || origin == ORIGIN_DISK {
            for c in &fx.changes {
                let action = match c.kind {
                    ChangeKind::Added => "added",
                    ChangeKind::Edited => "edited",
                    ChangeKind::Removed => "deleted",
                };
                self.record(Op { action, path: Some(&c.path), ..Default::default() });
            }
        }
        for (hash, path) in fx.need_blobs {
            self.spawn_fetch(hash, path, from_peer.map(str::to_string));
        }
    }

    pub(super) fn persist(&self) {
        if self.is_wiping() {
            return;
        }
        let (state, manifest) = {
            let mut core = self.core.lock();
            let st = if core.dirty {
                core.dirty = false;
                Some(core.full_state())
            } else {
                None
            };
            let mf = if core.manifest_dirty {
                core.manifest_dirty = false;
                Some(core.manifest())
            } else {
                None
            };
            (st, mf)
        };
        if let Some(st) = state {
            if store::save_doc(&self.dir, &st).is_err() {
                self.core.lock().dirty = true;
            }
        }
        if let Some(m) = manifest {
            if store::save_manifest(&self.dir, &m).is_err() {
                self.core.lock().manifest_dirty = true;
            }
        }
        self.activity.lock().save(&self.dir);
        if self.addr_dirty.swap(false, Ordering::SeqCst) {
            let b = self.addrbook.lock().clone();
            let _ = store::save_addrbook(&self.dir, &b);
        }
    }

    async fn tick_loop(self: Arc<Self>) {
        let mut stop = self.stop_tx.subscribe();
        let mut tick = 0u32;
        loop {
            tokio::select! {
                _ = stop.changed() => break,
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
            self.flush();
            self.list_wait_over();
            tick += 1;
            if tick.is_multiple_of(4) {
                self.history_round(false);
            }
            if tick.is_multiple_of(8) {
                self.persist();
            }
            if tick.is_multiple_of(120) {
                self.anti_entropy();
            }
        }
    }

    /// Every 30 s: compare documents, member lists and activity with every connected peer, so
    /// anything a lost message missed arrives anyway.
    fn anti_entropy(self: &Arc<Self>) {
        self.presence.lock().retain(|_, (_, t)| t.elapsed() < PRESENCE * 4);
        let sv = self.core.lock().state_vector();
        self.broadcast(Msg::SyncStep1(sv), None, |_| true);
        if let Some(latest) = self.latest_signed() {
            let view = view_of(&latest.roster);
            for (id, tx) in self.peer_senders() {
                let _ = tx.send(match self.peer_role(&id) {
                    Some(Role::Viewer) => Msg::ViewerView(view.clone()),
                    _ => Msg::Rosters(vec![latest.clone()]),
                });
            }
        }
        if self.activity_entries_visible() {
            let have = self.activity.lock().have();
            self.broadcast(Msg::ActivityHave(have), None, |id| self.may_see_activity(id));
        }
        for (id, tx) in self.peer_senders() {
            let _ = tx.send(Msg::AddrBook(self.addrs_for(&id)));
        }
        self.send_keys();
        self.update_link();
    }

    pub(super) fn activity_entries_visible(&self) -> bool {
        match self.my_role() {
            Some(Role::Viewer) => self.viewer_perms().activity,
            Some(_) => true,
            None => false,
        }
    }

    fn start_watcher(self: &Arc<Self>) -> anyhow::Result<()> {
        use notify::Watcher;
        let (tx, rx) = std::sync::mpsc::channel::<PathBuf>();
        let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res {
                // Opening or reading a file changes nothing (Linux reports those too).
                use notify::event::{AccessKind, AccessMode};
                if matches!(ev.kind, notify::EventKind::Access(kind) if kind != AccessKind::Close(AccessMode::Write)) {
                    return;
                }
                for p in ev.paths {
                    let _ = tx.send(p);
                }
            }
        })?;
        w.watch(Path::new(&self.root), notify::RecursiveMode::Recursive)?;
        *self.watcher.lock() = Some(w);
        let weak: Weak<Session> = Arc::downgrade(self);
        let root = PathBuf::from(&self.root);
        let canon_root = std::fs::canonicalize(&root).ok();
        let rt = self.rt.clone();
        std::thread::spawn(move || {
            let mut pending: Vec<PathBuf> = Vec::new();
            // Changes are taken in 300 ms after the first one, not once the folder has been quiet
            // that long: a program that keeps touching files would hold them back for good.
            let mut due: Option<Instant> = None;
            loop {
                if due.is_some_and(|d| Instant::now() >= d) {
                    due = None;
                    let Some(s) = weak.upgrade() else { return };
                    if s.stopped() {
                        return;
                    }
                    let _guard = rt.enter();
                    for p in pending.drain(..) {
                        let rel = crate::util::project_relative(&root, &p)
                            .or_else(|| canon_root.as_ref().and_then(|c| crate::util::project_relative(c, &p)));
                        let Some(rel) = rel else { continue };
                        s.ingest_disk(&rel);
                    }
                    continue;
                }
                let timeout = due.map_or(Duration::from_secs(3600), |d| d.saturating_duration_since(Instant::now()));
                match rx.recv_timeout(timeout) {
                    Ok(p) => {
                        due.get_or_insert_with(|| Instant::now() + Duration::from_millis(300));
                        if !pending.contains(&p) {
                            pending.push(p);
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Ok(())
    }

    // ------------------------------------------------------------------ member list

    /// Make, sign and adopt the next member-list version; `f` edits it, given this member's role.
    /// The same rules every member applies to accept it are checked here first.
    pub(super) fn change_roster<T>(self: &Arc<Self>, f: impl FnOnce(&mut Roster, Role) -> anyhow::Result<T>) -> anyhow::Result<T> {
        if let Some(g) = self.gone() {
            anyhow::bail!("{g}");
        }
        let (old, new, out) = {
            let mut m = self.membership.lock();
            let Membership::Member(chain) = &mut *m else { anyhow::bail!("Only the host and co-hosts can change this.") };
            let last = chain.last().expect("chain").clone();
            let my = last.roster.role(&self.me).ok_or_else(|| anyhow::anyhow!("You are no longer a member of this project."))?;
            let mut next = last.successor();
            let out = f(&mut next, my)?;
            let signed = next.sign(&self.sk);
            signed.check_transition(&last).map_err(|e| anyhow::anyhow!("Not allowed: {e}."))?;
            chain.push(signed.clone());
            if let Err(e) = store::save_rosters(&self.dir, chain) {
                eprintln!("collab: could not save the member list: {e:#}");
            }
            (last.roster, signed, out)
        };
        self.roster_changed(&old, std::slice::from_ref(&new), None);
        Ok(out)
    }

    /// Carry out a new member-list version (made here or received): this computer's own role,
    /// keys that were waiting for it, and the connections it changes.
    pub(super) fn roster_changed(self: &Arc<Self>, old: &Roster, added: &[SignedRoster], from: Option<&str>) {
        let Some(new) = added.last() else { return };
        let r = &new.roster;
        if r.ended && r.host != self.me {
            self.tell_before_going(old, added, from);
            self.set_gone("The host stopped sharing this project. Your copy of the files stays on this computer.".into());
            return;
        }
        if r.is_banned(&self.me) {
            self.tell_before_going(old, added, from);
            // Named after whoever made the version that removed this member.
            let by = added
                .iter()
                .find(|v| v.roster.is_banned(&self.me))
                .and_then(|v| old.name(&v.roster.signer))
                .unwrap_or_else(|| "The host".into());
            self.removed(&format!("{by} removed you from this project."), r.wipe_order(&self.me).is_some());
            return;
        }
        match r.role(&self.me) {
            None => {
                self.tell_before_going(old, added, from);
                self.set_gone("You left this project. Your copy of the files stays on this computer.".into());
                return;
            }
            Some(Role::Viewer) => {
                self.become_viewer(view_of(r));
            }
            Some(role) => {
                if !role.perms().invite && !role.perms().remove && self.invites.lock().take().is_some() {
                    self.save_secrets();
                }
            }
        }
        // If a losing concurrent fork stored a different key for this epoch, evict it so the
        // winning roster's key can be installed and peers will resend it.
        let evicted = {
            let mut k = self.keys.write();
            if k.get(r.key_epoch).is_some_and(|key| !r.key_matches(r.key_epoch, &key)) {
                k.remove(r.key_epoch)
            } else {
                false
            }
        };
        if evicted {
            self.save_secrets();
            for p in self.peers.lock().values_mut() {
                if p.key_epoch == r.key_epoch {
                    p.key_epoch = r.key_epoch.saturating_sub(1);
                }
            }
        }
        self.check_pending_keys();
        let i_am_viewer = r.role(&self.me) == Some(Role::Viewer);
        let view = view_of(r);
        for (id, tx) in self.peer_senders() {
            if r.is_banned(&id) {
                // A removed editor gets the version that removed it as proof; a read-only member,
                // who never sees the member list, the refusal and the host's order, if any.
                if !i_am_viewer && old.role(&id).is_some_and(|x| x.can_edit()) {
                    let _ = tx.send(Msg::Rosters(added.to_vec()));
                } else if let Some(o) = r.wipe_order(&id) {
                    let _ = tx.send(Msg::Wipe(o.clone()));
                }
                let _ = tx.send(Msg::Reject { reason: "You were removed from this project.".into(), permanent: true, removed: true });
                self.close_later(&id, CLOSE_REMOVED);
                continue;
            }
            let Some(pr) = r.role(&id) else {
                self.close_later(&id, CLOSE_NORMAL);
                continue;
            };
            if !(r.serves(&self.me, &id) || r.serves(&id, &self.me)) {
                let _ = tx.send(Msg::Reject { reason: "In this sync mode, these members do not sync directly.".into(), permanent: false, removed: false });
                self.close_later(&id, CLOSE_NOT_SERVED);
                continue;
            }
            if i_am_viewer || Some(id.as_str()) == from {
                continue;
            }
            if pr == Role::Viewer {
                // An editor/co-host just demoted to read-only must receive the signed version so
                // it verifies the demotion itself (unsigned ViewerView cannot overwrite Member).
                if old.role(&id).is_some_and(|x| x.can_edit()) {
                    let _ = tx.send(Msg::Rosters(added.to_vec()));
                } else {
                    let _ = tx.send(Msg::ViewerView(view.clone()));
                }
            } else if old.role(&id) == Some(Role::Viewer) {
                // No longer read-only: it has never seen the member list.
                let _ = tx.send(Msg::Rosters(self.rosters_after(0)));
            } else {
                let _ = tx.send(Msg::Rosters(added.to_vec()));
            }
            if pr.perms().invite && !old.role(&id).is_some_and(|x| x.perms().invite) {
                self.send_invites_to(&id);
            }
        }
        self.kick.notify_one();
        self.events.changed(&self.root);
    }

    pub(super) fn close_later(self: &Arc<Self>, id: &str, code: u32) {
        let conn = self.peers.lock().get(id).map(|p| p.conn.clone());
        if let Some(conn) = conn {
            self.rt.spawn(async move {
                tokio::time::sleep(Duration::from_millis(800)).await;
                conn.close(VarInt::from_u32(code), b"closed");
            });
        }
    }

    /// This member became read-only: keep only what read-only members are told.
    fn become_viewer(self: &Arc<Self>, view: ViewerView) {
        *self.membership.lock() = Membership::Viewer(view.clone());
        let _ = std::fs::remove_file(self.dir.join("rosters.json"));
        let _ = store::save_view(&self.dir, &view);
        *self.invites.lock() = None;
        self.save_secrets();
        let fx = self.core.lock().set_read_only(true);
        for (h, p) in fx.need_blobs {
            self.spawn_fetch(h, p, None);
        }
    }

    /// Member-list versions from a peer. Returns a reply for that peer, if any.
    pub(super) fn accept_rosters(self: &Arc<Self>, from: &str, mut list: Vec<SignedRoster>) -> Option<Msg> {
        if list.is_empty() {
            return None;
        }
        list.sort_by_key(|r| r.roster.version);
        let host_id = self.cfg.lock().host_id.clone();
        // (Before taking the member-list lock: `peer_role` takes it too.)
        let from_server = self.peer_role(from).is_some_and(|r| r.is_server());
        // A read-only member about to become an editor: let its folder take changes first, so a
        // file saved the moment the new role shows is not put back.
        let lifted = match &*self.membership.lock() {
            Membership::Viewer(cur) => {
                validate_chain(&list, &host_id, &self.share_id).is_ok()
                    && list.last().is_some_and(|l| l.roster.version > cur.version && l.roster.role(&self.me).is_some_and(|r| r.can_edit()))
            }
            _ => false,
        };
        if lifted {
            let _ = self.core.lock().set_read_only(false);
        }
        enum Outcome {
            None,
            Adopted { was_viewer: bool },
            Changed { old: Box<Roster>, added: Vec<SignedRoster>, reapply: Vec<(String, bool)> },
        }
        let mut reply = None;
        let outcome = {
            let mut m = self.membership.lock();
            match &mut *m {
                Membership::Joining | Membership::Viewer(_) => {
                    // A whole list from the host's first version: admitted, or no longer read-only.
                    let min_ver = match &*m {
                        Membership::Viewer(cur) => cur.version,
                        _ => 0,
                    };
                    let fits = validate_chain(&list, &host_id, &self.share_id).is_ok()
                        && list.last().is_some_and(|l| l.roster.version > min_ver && l.roster.role(&self.me).is_some_and(|r| r.can_edit()));
                    if fits {
                        let was_viewer = matches!(*m, Membership::Viewer(_));
                        *m = Membership::Member(list);
                        if let Membership::Member(c) = &*m {
                            let _ = store::save_rosters(&self.dir, c);
                        }
                        Outcome::Adopted { was_viewer }
                    } else {
                        if list[0].roster.version != 1 && from_server {
                            reply = Some(Msg::RosterRequest { after: 0 });
                        }
                        Outcome::None
                    }
                }
                Membership::Member(chain) => {
                    let old = chain.last().expect("chain").roster.clone();
                    let mut first_changed: Option<usize> = None;
                    let mut reapply = Vec::new();
                    for r in list {
                        let v = r.roster.version as usize;
                        let have = chain.len();
                        if v == 0 {
                            continue;
                        }
                        if v <= have {
                            if chain[v - 1].sig == r.sig || v == 1 {
                                continue;
                            }
                            // Built on a different earlier version (multi-step fork): compare full lists
                            // instead of endlessly bouncing conflicting tail versions.
                            if r.roster.prev != chain[v - 2].digest() {
                                reply = Some(Msg::RosterRequest { after: 0 });
                                break;
                            }
                            // A co-host fork must never roll back a suffix that contains a host-signed
                            // or ended version, and a signer cannot equivocate over its own version.
                            let suffix_has_host = chain[v - 1..].iter().any(|x| x.roster.signer == x.roster.host || x.roster.ended);
                            let cohost_blocks_host = r.roster.signer != r.roster.host && suffix_has_host;
                            let same_signer_equivocation = r.roster.signer == chain[v - 1].roster.signer && r.roster.signer != r.roster.host;
                            // Two versions with the same number (made while the host and a co-host
                            // were not connected): everyone keeps the same one.
                            if !cohost_blocks_host
                                && !same_signer_equivocation
                                && r.wins_over(&chain[v - 1])
                                && r.check_transition(&chain[v - 2]).is_ok()
                            {
                                for lost in &chain[v - 1..] {
                                    if lost.roster.signer == self.me {
                                        let r = &lost.roster;
                                        reapply.extend(r.banned.iter().map(|b| (b.clone(), r.wipe.iter().any(|o| &o.id == b))));
                                    }
                                }
                                chain.truncate(v - 1);
                                chain.push(r);
                                first_changed = Some(first_changed.map_or(v - 1, |f| f.min(v - 1)));
                            } else {
                                reply = Some(Msg::Rosters(chain[v - 1..].to_vec()));
                                break;
                            }
                        } else if v == have + 1 {
                            if r.check_transition(&chain[have - 1]).is_ok() {
                                chain.push(r);
                                first_changed.get_or_insert(have);
                            } else {
                                // Built on a different earlier version: compare the whole lists.
                                reply = Some(Msg::RosterRequest { after: 0 });
                                break;
                            }
                        } else {
                            reply = Some(Msg::RosterRequest { after: have as u64 });
                            break;
                        }
                    }
                    match first_changed {
                        Some(i) => {
                            let _ = store::save_rosters(&self.dir, chain);
                            Outcome::Changed { old: Box::new(old), added: chain[i..].to_vec(), reapply }
                        }
                        None => Outcome::None,
                    }
                }
            }
        };
        if lifted && matches!(*self.membership.lock(), Membership::Viewer(_)) {
            // (Not adopted after all.)
            let _ = self.core.lock().set_read_only(true);
        }
        match outcome {
            Outcome::None => {}
            Outcome::Adopted { was_viewer } => {
                let _ = std::fs::remove_file(self.dir.join("view.json"));
                *self.join_invite.lock() = None;
                self.save_secrets();
                if was_viewer {
                    let _ = self.core.lock().set_read_only(false);
                }
                self.check_pending_keys();
                self.kick.notify_one();
                self.events.changed(&self.root);
            }
            Outcome::Changed { old, added, reapply } => {
                self.roster_changed(&old, &added, Some(from));
                // A removal of ours lost to a concurrent version: do it again.
                for (id, delete_copy) in reapply {
                    if self.latest().is_some_and(|r| r.members.iter().any(|m| m.id == id)) {
                        let _ = self.remove_member(&id, delete_copy);
                    }
                }
            }
        }
        reply
    }

    /// What the host or a co-host tells this (read-only) member.
    /// Unsigned ViewerView can never overwrite a signed Member chain (Host, Co-Host, or Editor).
    pub(super) fn accept_view(self: &Arc<Self>, from: &str, v: ViewerView) {
        if !self.peer_role(from).is_some_and(|r| r.is_server()) || v.host != self.cfg.lock().host_id {
            return;
        }
        let saw_activity = self.activity_entries_visible();
        let became_viewer = {
            let mut m = self.membership.lock();
            match &*m {
                Membership::Member(_) => return,
                Membership::Viewer(cur) if v.version < cur.version => return,
                _ => {}
            }
            let was = !matches!(*m, Membership::Viewer(_));
            *m = Membership::Viewer(v.clone());
            was
        };
        let _ = store::save_view(&self.dir, &v);
        if became_viewer {
            let _ = std::fs::remove_file(self.dir.join("rosters.json"));
            *self.invites.lock() = None;
            *self.join_invite.lock() = None;
            self.save_secrets();
            let fx = self.core.lock().set_read_only(true);
            for (h, p) in fx.need_blobs {
                self.spawn_fetch(h, p, None);
            }
        }
        if v.ended {
            self.set_gone("The host stopped sharing this project. Your copy of the files stays on this computer.".into());
            return;
        }
        let evicted = {
            let mut k = self.keys.write();
            if k.get(v.key_epoch).is_some_and(|key| !crypto::ct_eq(&roster::hash(&key), &v.key_hash)) {
                k.remove(v.key_epoch)
            } else {
                false
            }
        };
        if evicted {
            self.save_secrets();
        }
        self.check_pending_keys();
        if !saw_activity && self.activity_entries_visible() {
            // Just allowed to see the activity record: ask for it.
            let have = self.activity.lock().have();
            self.broadcast(Msg::ActivityHave(have), None, |_| true);
        }
        self.kick.notify_one();
        self.events.changed(&self.root);
    }

    // ------------------------------------------------------------------ keys

    /// A content key handed over by a peer (sealed with that connection's session key).
    pub(super) fn receive_key(self: &Arc<Self>, session_key: &[u8; 32], epoch: u64, sealed: &[u8]) {
        if epoch == 0 {
            return;
        }
        let Ok(plain) = crypto::open_secret(session_key, &key_label(epoch), sealed) else { return };
        let Ok(key) = <[u8; 32]>::try_from(plain.as_slice()) else { return };
        if self.keys.read().get(epoch) == Some(key) {
            return;
        }
        {
            let mut pending = self.pending_keys.lock();
            if pending.len() >= 64 {
                pending.remove(0);
            }
            pending.push((epoch, key));
        }
        self.check_pending_keys();
    }

    /// Adopt received keys that the member list (or the read-only view) names.
    pub(super) fn check_pending_keys(self: &Arc<Self>) {
        let named = match &*self.membership.lock() {
            Membership::Member(c) => c.last().map(|s| (s.roster.key_epoch, s.roster.key_hash)),
            Membership::Viewer(v) => Some((v.key_epoch, v.key_hash)),
            Membership::Joining => None,
        };
        let Some((epoch, hash)) = named else { return };
        let pending = std::mem::take(&mut *self.pending_keys.lock());
        let mut got = false;
        let mut keep = Vec::new();
        for (e, k) in pending {
            if e == epoch && e != 0 && crypto::ct_eq(&roster::hash(&k), &hash) {
                let need = self.keys.read().get(e).is_none_or(|cur| !crypto::ct_eq(&roster::hash(&cur), &hash));
                if need {
                    self.keys.write().insert(e, k);
                    got = true;
                }
            } else if e > epoch {
                keep.push((e, k));
            }
        }
        if keep.len() > 64 {
            let drain = keep.len() - 64;
            keep.drain(..drain);
        }
        self.pending_keys.lock().extend(keep);
        if got {
            self.save_secrets();
            self.after_new_key();
        }
    }

    /// Catch up with everyone under the new key, and pass the key on.
    fn after_new_key(self: &Arc<Self>) {
        self.send_keys();
        let sv = self.core.lock().state_vector();
        self.broadcast(Msg::SyncStep1(sv), None, |_| true);
        if self.activity_entries_visible() {
            let have = self.activity.lock().have();
            self.broadcast(Msg::ActivityHave(have), None, |id| self.may_see_activity(id));
        }
        self.events.changed(&self.root);
    }

    /// Hand the current content key to connected members in good standing that lack it.
    pub(super) fn send_keys(&self) {
        let (cur, key) = {
            let k = self.keys.read();
            let cur = k.current();
            (cur, k.get(cur))
        };
        let Some(key) = key.filter(|_| cur > 0) else { return };
        let good = self.good_standing();
        let mut peers = self.peers.lock();
        for (id, p) in peers.iter_mut() {
            if p.key_epoch < cur && good.contains(id) {
                let sealed = crypto::seal_secret(&p.session_key, &key_label(cur), &key);
                if p.tx.send(Msg::KeyUpdate { epoch: cur, sealed }).is_ok() {
                    p.key_epoch = cur;
                }
            }
        }
    }

    pub(super) fn send_invites_to(&self, id: &str) {
        let Some((a, b)) = *self.invites.lock() else { return };
        let mut both = a.to_vec();
        both.extend_from_slice(&b);
        if let Some(p) = self.peers.lock().get(id) {
            let _ = p.tx.send(Msg::InviteSecrets { sealed: crypto::seal_secret(&p.session_key, INVITES_LABEL, &both) });
        }
    }

    fn send_invites_to_all(&self) {
        let Some(r) = self.latest() else { return };
        for (id, _) in self.peer_senders() {
            if r.role(&id).is_some_and(|x| x.perms().invite) {
                self.send_invites_to(&id);
            }
        }
    }

    pub(super) fn receive_invites(&self, session_key: &[u8; 32], sealed: &[u8]) {
        let Some(r) = self.latest() else { return };
        if !r.role(&self.me).is_some_and(|x| x.perms().invite) {
            return;
        }
        let Ok(plain) = crypto::open_secret(session_key, INVITES_LABEL, sealed) else { return };
        if plain.len() != 64 {
            return;
        }
        let a: [u8; 32] = plain[..32].try_into().expect("32 bytes");
        let b: [u8; 32] = plain[32..].try_into().expect("32 bytes");
        if r.invite_role(&a) == Some(MemberRole::Editor) && r.invite_role(&b) == Some(MemberRole::Viewer) && *self.invites.lock() != Some((a, b)) {
            *self.invites.lock() = Some((a, b));
            self.save_secrets();
        }
    }

    // ------------------------------------------------------------------ activity, cursors, addresses from peers

    pub(super) fn receive_activity(&self, from: &str, es: Vec<SignedEntry>) {
        if !self.activity_entries_visible() || !self.peer_role(from).is_some_and(|r| r.can_edit()) {
            return;
        }
        let max_ts = store::now_ms().saturating_add(24 * 60 * 60 * 1000);
        // Entries only from people who are or were editors/servers (signatures are checked in `merge`).
        let known: Option<HashSet<String>> = match &*self.membership.lock() {
            Membership::Member(c) => {
                let mut s = HashSet::new();
                for v in c {
                    s.insert(v.roster.host.clone());
                    s.extend(v.roster.members.iter().filter(|m| m.role != MemberRole::Viewer).map(|m| m.id.clone()));
                    s.extend(v.roster.banned.iter().cloned());
                }
                Some(s)
            }
            _ => None,
        };
        let es: Vec<SignedEntry> = es
            .into_iter()
            .take(1000)
            .filter(|e| e.entry.ts <= max_ts && e.entry.until <= max_ts && known.as_ref().is_none_or(|k| k.contains(&e.entry.actor)))
            .collect();
        let fresh = self.activity.lock().merge(&es);
        self.publish_activity(fresh, Some(from));
    }

    pub(super) fn receive_awareness(&self, from: &str, origin: String, counter: u64, data: Vec<u8>) {
        if origin == self.me {
            return;
        }
        if origin != from && !self.peer_role(from).is_some_and(|r| r.is_server()) {
            return;
        }
        if let Some(r) = self.latest() {
            if r.role(&origin).is_none() {
                return;
            }
        }
        {
            let mut p = self.presence.lock();
            if p.get(&origin).is_some_and(|(c, _)| *c >= counter) {
                return;
            }
            if p.len() >= 512 && !p.contains_key(&origin) {
                p.retain(|_, (_, t)| t.elapsed() < PRESENCE);
                if p.len() >= 512 {
                    return;
                }
            }
            p.insert(origin.clone(), (counter, Instant::now()));
        }
        self.events.awareness(&self.root, &data);
        self.broadcast(Msg::Awareness { origin, counter, data }, Some(from), |id| self.may_see_members(id));
    }

    /// Cursor and selection of this computer's editor, for the other members.
    pub fn push_awareness(&self, data: Vec<u8>) {
        if self.gone().is_some() {
            return;
        }
        let counter = self.aw_counter.fetch_add(1, Ordering::SeqCst);
        self.broadcast(Msg::Awareness { origin: self.me.clone(), counter, data }, None, |id| self.may_see_members(id));
    }

    pub(super) fn note_addr(&self, id: &str, addr: EndpointAddr) {
        if addr.id.to_string() != id || id == self.me {
            return;
        }
        let mut b = self.addrbook.lock();
        if b.get(id) != Some(&addr) {
            b.insert(id.to_string(), addr);
            self.addr_dirty.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn receive_addrs(&self, from: &str, list: Vec<(String, EndpointAddr)>) {
        let can_share_others = self.peer_role(from).is_some_and(|r| r.can_edit());
        for (id, addr) in list.into_iter().take(1000) {
            if (id == from || can_share_others) && self.peer_role(&id).is_some() {
                self.note_addr(&id, addr);
            }
        }
    }

    /// Addresses to tell a peer: all members' for members, the host's and co-hosts' for
    /// read-only members (who connect only to them).
    pub(super) fn addrs_for(&self, id: &str) -> Vec<(String, EndpointAddr)> {
        let mut out = vec![(self.me.clone(), self.endpoint.addr())];
        let servers_only = !self.may_see_members(id);
        let book = self.addrbook.lock().clone();
        for (k, a) in book {
            if k == id {
                continue;
            }
            let ok = match self.peer_role(&k) {
                Some(r) if servers_only => r.is_server(),
                Some(_) => true,
                None => false,
            };
            if ok {
                out.push((k, a));
            }
        }
        if servers_only && !self.my_role().is_some_and(|r| r.is_server()) {
            out.remove(0);
        }
        out
    }

    /// A member asked to leave: the host, or a co-host who may remove members, takes it off the
    /// list (without banning it).
    pub(super) fn receive_leave(self: &Arc<Self>, from: &str) {
        let Some(r) = self.latest() else { return };
        let can = match (r.role(&self.me), r.role(from)) {
            (Some(Role::Host), Some(t)) => t != Role::Host,
            (Some(Role::CoHost(p)), Some(Role::Editor | Role::Viewer)) => p.remove,
            _ => false,
        };
        if can {
            let _ = self.change_roster(|r, _| {
                r.members.retain(|m| m.id != from);
                Ok(())
            });
        }
    }

    // ------------------------------------------------------------------ operations

    /// An invite link for a new editor or read-only member (host, or co-host who may invite).
    pub async fn invite(&self, role: MemberRole) -> anyhow::Result<String> {
        if role == MemberRole::CoHost {
            anyhow::bail!("Invite as editor or read-only; the host can then make a member co-host.");
        }
        let r = self.latest().ok_or_else(|| anyhow::anyhow!("Only the host and co-hosts can invite."))?;
        if !r.role(&self.me).is_some_and(|x| x.perms().invite) {
            anyhow::bail!("You are not allowed to invite members.");
        }
        let (editor, viewer) = self
            .invites
            .lock()
            .ok_or_else(|| anyhow::anyhow!("The invite secrets have not reached this computer yet. Connect to the host, or renew the invite links."))?;
        let relay = self.cfg.lock().relay.clone();
        if relay != RelayChoice::Off {
            // Wait (briefly) for a home relay so the link also works across networks.
            let _ = tokio::time::timeout(Duration::from_secs(8), self.endpoint.online()).await;
        }
        let mut entry = vec![self.endpoint.addr()];
        let book = self.addrbook.lock().clone();
        let mut admitters: Vec<String> = vec![r.host.clone()];
        admitters.extend(r.members.iter().filter(|m| m.role == MemberRole::CoHost && m.perms.invite).map(|m| m.id.clone()));
        for id in admitters {
            if id == self.me {
                continue;
            }
            if let Some(a) = book.get(&id) {
                entry.push(a.clone());
            } else if let Ok(pk) = id.parse::<iroh::PublicKey>() {
                entry.push(EndpointAddr::new(pk));
            }
        }
        let cfg = self.cfg.lock().clone();
        Ok(Ticket {
            v: PROTOCOL_VERSION,
            share_id: self.share_id,
            project_name: cfg.project_name,
            host_id: cfg.host_id,
            entry,
            handshake: self.keys.read().handshake(),
            invite: if role == MemberRole::Editor { editor } else { viewer },
            relay,
        }
        .encode())
    }

    fn new_invites(self: &Arc<Self>, secrets: ([u8; 32], [u8; 32])) {
        *self.invites.lock() = Some(secrets);
        self.save_secrets();
        self.send_invites_to_all();
    }

    /// New invite links; the old ones stop working (people who already joined stay).
    pub fn renew_invites(self: &Arc<Self>) -> anyhow::Result<()> {
        let (a, b) = (crypto::random(), crypto::random());
        self.change_roster(|r, my| {
            if !(my.perms().invite || my.perms().remove) {
                anyhow::bail!("You are not allowed to renew the invite links.");
            }
            r.invite_hash = roster::hash(&a);
            r.viewer_invite_hash = roster::hash(&b);
            Ok(())
        })?;
        self.new_invites((a, b));
        self.record(Op { action: "invites-renewed", ..Default::default() });
        Ok(())
    }

    /// Admit a new member who presented a current invite. Re-checks ban, membership, and invite
    /// atomically under the membership lock so concurrent connections cannot create duplicates or
    /// race with revocations.
    pub(super) fn admit(self: &Arc<Self>, id: &str, name: &str, secret: &[u8; 32]) -> anyhow::Result<MemberRole> {
        let mut admitted_now = false;
        let role = self.change_roster(|r, my| {
            if !my.perms().invite {
                anyhow::bail!("not allowed to admit members");
            }
            if r.is_banned(id) {
                anyhow::bail!("You were removed from this project.");
            }
            if id == r.host {
                anyhow::bail!("The host is already a member.");
            }
            if let Some(existing) = r.members.iter().find(|m| m.id == id) {
                return Ok(existing.role);
            }
            let Some(role) = r.invite_role(secret) else {
                anyhow::bail!("This invite link is no longer valid. Ask for a new one.");
            };
            r.members.push(roster::Member { id: id.to_string(), name: name.to_string(), role, perms: CoHostPerms::default(), added: store::now_ms() });
            admitted_now = true;
            Ok(role)
        })?;
        if admitted_now {
            self.record(Op { action: "admitted", subject: Some(id), subject_name: Some(name), detail: Some(role_label(role)), ..Default::default() });
        }
        Ok(role)
    }

    /// Remove a member for good: it is banned (no member accepts it again), the project key is
    /// replaced (it cannot read anything sent from now on) and the invite links are renewed.
    /// With `delete_copy` (host only), the member's app also deletes its copy of the project.
    pub fn remove_member(self: &Arc<Self>, id: &str, delete_copy: bool) -> anyhow::Result<()> {
        let key: [u8; 32] = crypto::random();
        let invites = (crypto::random(), crypto::random());
        let (name, epoch) = self.change_roster(|r, my| {
            if id == r.host {
                anyhow::bail!("The host cannot be removed.");
            }
            let m = r.members.iter().find(|m| m.id == id).ok_or_else(|| anyhow::anyhow!("Not a member of this project."))?;
            if !my.perms().remove || (m.role == MemberRole::CoHost && my != Role::Host) {
                anyhow::bail!("You are not allowed to remove this member.");
            }
            if delete_copy && my != Role::Host {
                anyhow::bail!("Only the host can have a removed member's copy deleted.");
            }
            let name = m.name.clone();
            r.members.retain(|m| m.id != id);
            r.banned.push(id.to_string());
            if delete_copy {
                r.wipe.push(roster::WipeOrder::new(&self.sk, &r.share_id, id));
            }
            r.key_epoch += 1;
            r.key_hash = roster::hash(&key);
            r.invite_hash = roster::hash(&invites.0);
            r.viewer_invite_hash = roster::hash(&invites.1);
            Ok((name, r.key_epoch))
        })?;
        self.keys.write().insert(epoch, key);
        self.new_invites(invites);
        self.send_keys();
        let detail = delete_copy.then_some("copy-deleted");
        self.record(Op { action: "removed", subject: Some(id), subject_name: Some(&name), detail, ..Default::default() });
        Ok(())
    }

    /// Change a member's role. The host may make anyone co-host, editor or read-only; a co-host
    /// with the `roles` permission may switch editors and read-only members.
    pub fn set_role(self: &Arc<Self>, id: &str, role: MemberRole) -> anyhow::Result<()> {
        let cur = self.latest().and_then(|r| r.members.iter().find(|m| m.id == id).map(|m| m.role));
        if cur == Some(role) {
            return Ok(());
        }
        let invites = (crypto::random(), crypto::random());
        let (name, renewed) = self.change_roster(|r, my| {
            let i = r.members.iter().position(|m| m.id == id).ok_or_else(|| anyhow::anyhow!("Not a member of this project."))?;
            let cur = r.members[i].role;
            let allowed = match my {
                Role::Host => true,
                Role::CoHost(p) => p.roles && cur != MemberRole::CoHost && role != MemberRole::CoHost,
                _ => false,
            };
            if !allowed {
                anyhow::bail!("You are not allowed to change this member's role.");
            }
            // A co-host who could invite knows the invite secrets: renew them.
            let renew = cur == MemberRole::CoHost && r.members[i].perms.invite;
            r.members[i].role = role;
            r.members[i].perms = CoHostPerms::default();
            if renew {
                r.invite_hash = roster::hash(&invites.0);
                r.viewer_invite_hash = roster::hash(&invites.1);
            }
            Ok((r.members[i].name.clone(), renew))
        })?;
        if renewed {
            self.new_invites(invites);
        }
        self.record(Op { action: "role", subject: Some(id), subject_name: Some(&name), detail: Some(role_label(role)), ..Default::default() });
        Ok(())
    }

    /// Host: what a co-host may do.
    pub fn set_cohost_perms(self: &Arc<Self>, id: &str, perms: CoHostPerms) -> anyhow::Result<()> {
        let invites = (crypto::random(), crypto::random());
        let (name, renewed) = self.change_roster(|r, my| {
            if my != Role::Host {
                anyhow::bail!("Only the host can change co-host permissions.");
            }
            let m = r.members.iter_mut().find(|m| m.id == id && m.role == MemberRole::CoHost).ok_or_else(|| anyhow::anyhow!("Not a co-host."))?;
            let renew = m.perms.invite && !perms.invite;
            m.perms = perms;
            let name = m.name.clone();
            if renew {
                r.invite_hash = roster::hash(&invites.0);
                r.viewer_invite_hash = roster::hash(&invites.1);
            }
            Ok((name, renew))
        })?;
        if renewed {
            self.new_invites(invites);
        }
        self.record(Op { action: "cohost-perms", subject: Some(id), subject_name: Some(&name), detail: Some(&perms.describe()), ..Default::default() });
        Ok(())
    }

    /// What read-only members may see (host, or co-host with the `roles` permission).
    pub fn set_viewer_perms(self: &Arc<Self>, perms: ViewerPerms) -> anyhow::Result<()> {
        self.change_roster(|r, my| {
            if !my.perms().roles {
                anyhow::bail!("You are not allowed to change what read-only members see.");
            }
            r.viewer_perms = perms;
            Ok(())
        })?;
        self.record(Op { action: "viewer-perms", detail: Some(&viewer_perms_label(perms)), ..Default::default() });
        Ok(())
    }

    /// Host: who syncs with whom.
    pub fn set_mode(self: &Arc<Self>, mode: SyncMode) -> anyhow::Result<()> {
        self.change_roster(|r, my| {
            if my != Role::Host {
                anyhow::bail!("Only the host can change the sync mode.");
            }
            r.mode = mode;
            Ok(())
        })?;
        self.record(Op { action: "mode", detail: Some(mode_label(mode)), ..Default::default() });
        Ok(())
    }

    /// A file deleted here while the project was closed: restore it, or delete it for everyone.
    pub fn resolve_deletion(self: &Arc<Self>, file: &str, restore: bool) -> anyhow::Result<()> {
        if !restore && self.core.lock().is_read_only() {
            anyhow::bail!("You have read-only access to this project.");
        }
        let fx = self.core.lock().resolve_deletion(file, restore)?;
        self.after(fx, None, super::core::ORIGIN_RESOLVE, None);
        self.record(Op { action: if restore { "restored" } else { "deleted-offline" }, path: Some(file), ..Default::default() });
        self.flush();
        self.events.changed(&self.root);
        Ok(())
    }

    /// Host: stop sharing for everyone (members keep their copies).
    pub async fn end_sharing(self: &Arc<Self>) {
        self.record(Op { action: "stopped-sharing", ..Default::default() });
        let _ = self.change_roster(|r, my| {
            if my != Role::Host {
                anyhow::bail!("Only the host can stop sharing for everyone.");
            }
            r.ended = true;
            Ok(())
        });
        tokio::time::sleep(Duration::from_millis(1200)).await;
    }

    /// Leave the project: say so, and ask the host or a co-host to take this member off the list.
    pub async fn leave(self: &Arc<Self>) {
        if self.gone().is_some() {
            return;
        }
        self.record(Op { action: "left", ..Default::default() });
        self.broadcast(Msg::Leave, None, |_| true);
        tokio::time::sleep(Duration::from_millis(1200)).await;
    }
}
