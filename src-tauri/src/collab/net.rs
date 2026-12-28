//! Connections of a collaboration session: admitting members, the handshake, the per-connection
//! message loop, dialing whom the sync mode says, and binary file transfers.
//!
//! Handshake (control frames, sealed with the project's handshake key from the invite): the
//! dialer sends `Hello`; the acceptor answers `Welcome` or `Reject`. Before answering, the
//! acceptor may ask for member-list versions it lacks (`RosterRequest`), admit a new member whose
//! invite is current, and send member-list versions or a read-only view along with a refusal so
//! the dialer learns why (a removal is proven by the signed version that removed it).

use super::core::ORIGIN_LOCAL;
use super::crypto;
use super::proto::{self, Msg, ALPN, PROTOCOL_VERSION};
use super::roster::{MemberRole, Role, SignedRoster};
use super::session::*;
use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use iroh::EndpointAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Semaphore};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
const BLOB_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_CONCURRENT_HANDSHAKES: usize = 64;
const MAX_CONCURRENT_BLOBS_PER_PEER: usize = 4;

/// Why a dial attempt ended.
pub(super) enum Refusal {
    /// Removed (`removed`), ended, or an invalid invite: do not try again.
    Permanent { reason: String, removed: bool, wipe: bool },
    /// This peer does not sync with us now (mode, cannot admit): try later or others.
    NotServed(String),
    Failed(anyhow::Error),
}

fn fail<E: Into<anyhow::Error>>(e: E) -> Refusal {
    Refusal::Failed(e.into())
}

enum Admit {
    Yes,
    No { reason: String, permanent: bool, removed: bool, proof: Vec<Msg> },
}

fn no(reason: &str, permanent: bool) -> Admit {
    Admit::No { reason: reason.to_string(), permanent, removed: false, proof: Vec::new() }
}

fn permanent(reason: &str) -> Refusal {
    Refusal::Permanent { reason: reason.to_string(), removed: false, wipe: false }
}

const ENDED: &str = "The host stopped sharing this project.";
const REMOVED: &str = "You were removed from this project.";

impl Session {
    fn open_control(&self, frame: &[u8]) -> Option<Msg> {
        let (epoch, plain) = self.keys.read().open(frame).ok()?;
        if epoch != 0 {
            return None;
        }
        proto::decode(0, &plain).ok()
    }

    async fn send_direct(&self, send: &mut SendStream, msg: &Msg) -> anyhow::Result<()> {
        let sealed = {
            let k = self.keys.read();
            proto::seal(&k, msg)
        };
        let sealed = sealed.ok_or_else(|| anyhow::anyhow!("no key to send this message"))?;
        tokio::time::timeout(HANDSHAKE_TIMEOUT, proto::write_frame(send, &sealed))
            .await
            .map_err(|_| anyhow::anyhow!("timed out sending frame"))??;
        Ok(())
    }

    // ------------------------------------------------------------------ accepting

    pub(super) async fn accept_loop(self: Arc<Self>) {
        let mut stop = self.stop_tx.subscribe();
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_HANDSHAKES));
        loop {
            let incoming = tokio::select! {
                _ = stop.changed() => break,
                i = self.endpoint.accept() => i,
            };
            let Some(incoming) = incoming else { break };
            let Ok(permit) = permits.clone().try_acquire_owned() else {
                eprintln!("collab: too many concurrent incoming handshakes; dropping connection");
                continue;
            };
            let s = self.clone();
            self.rt.spawn(async move {
                let _permit = permit;
                if let Err(e) = s.handle_incoming(incoming).await {
                    eprintln!("collab: incoming connection ended: {e:#}");
                }
            });
        }
    }

    async fn handle_incoming(self: Arc<Self>, incoming: iroh::endpoint::Incoming) -> anyhow::Result<()> {
        let conn = tokio::time::timeout(HANDSHAKE_TIMEOUT, incoming.accept()?).await??;
        if let Err(e) = crypto::require_pq(&conn) {
            conn.close(VarInt::from_u32(CLOSE_NOT_PQ), b"post-quantum key exchange required");
            return Err(e);
        }
        let id = conn.remote_id().to_string();
        let (mut send, mut recv) = tokio::time::timeout(HANDSHAKE_TIMEOUT, conn.accept_bi()).await??;
        let frame = tokio::time::timeout(HANDSHAKE_TIMEOUT, proto::read_frame_capped(&mut recv, proto::MAX_HANDSHAKE_FRAME)).await??;
        // Without the project's handshake key nobody can produce a valid Hello.
        let Some(hello) = self.open_control(&frame) else {
            conn.close(VarInt::from_u32(CLOSE_BAD_KEY), b"invalid invite");
            anyhow::bail!("a peer without this project's key");
        };
        let Msg::Hello { version, share_id, invite, name, roster_version, key_epoch, addr } = hello else { anyhow::bail!("expected Hello") };
        let name = clean_name(&name);
        let decision = self.admit_decision(&mut send, &mut recv, &id, version, share_id, invite, &name, roster_version).await?;
        if let Admit::No { reason, permanent, removed, proof } = decision {
            for m in proof {
                self.send_direct(&mut send, &m).await?;
            }
            self.send_direct(&mut send, &Msg::Reject { reason, permanent, removed }).await?;
            let _ = send.finish();
            tokio::time::sleep(Duration::from_millis(500)).await;
            conn.close(VarInt::from_u32(if permanent { CLOSE_REMOVED } else { CLOSE_NOT_SERVED }), b"rejected");
            return Ok(());
        }
        self.note_addr(&id, addr);
        let welcome = Msg::Welcome { roster_version: self.roster_version(), key_epoch: self.keys.read().current(), addr: self.endpoint.addr() };
        self.send_direct(&mut send, &welcome).await?;
        self.run_peer(conn, send, recv, id.clone(), id, roster_version, key_epoch).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn admit_decision(
        self: &Arc<Self>,
        send: &mut SendStream,
        recv: &mut RecvStream,
        id: &str,
        version: u32,
        share_id: [u8; 16],
        invite: Option<[u8; 32]>,
        name: &str,
        their_version: u64,
    ) -> anyhow::Result<Admit> {
        if version != PROTOCOL_VERSION {
            return Ok(no("This member runs a different VellTeX version. Update both to the same version.", false));
        }
        if share_id != self.share_id {
            return Ok(no("This invite is for a different project.", true));
        }
        if self.gone().is_some() {
            // No longer a member, but still asked by one whose list is out of date: hand it the
            // signed versions it lacks (they say why), so it drops this member from its list.
            let proof = match self.latest_signed() {
                Some(l) if l.roster.version > their_version && self.peer_role(id).is_some_and(|r| r.can_edit()) => {
                    vec![Msg::Rosters(self.rosters_after(their_version.saturating_sub(1)))]
                }
                _ => Vec::new(),
            };
            return Ok(Admit::No { reason: "This member is no longer part of the project.".into(), permanent: false, removed: false, proof });
        }
        // Read-only and new members do not accept connections.
        let Some(mut latest) = self.latest_signed() else { return Ok(no("This member does not accept connections.", false)) };
        if latest.roster.role(id).is_none() && !latest.roster.is_banned(id) && their_version >= latest.roster.version {
            // We may be behind (e.g. the dialer was admitted by a co-host, possibly at the same
            // version number on a winning fork): ask for what we lack, allowing one full-list retry.
            let mut after = latest.roster.version.saturating_sub(1);
            for _ in 0..2 {
                self.send_direct(send, &Msg::RosterRequest { after }).await?;
                let Ok(Ok(frame)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, proto::read_frame_capped(recv, proto::MAX_HANDSHAKE_FRAME)).await else { break };
                let Some(Msg::Rosters(list)) = self.open_control(&frame) else { break };
                match self.accept_rosters(id, list) {
                    Some(Msg::RosterRequest { after: next_after }) if next_after < after => after = next_after,
                    _ => break,
                }
            }
            match self.latest_signed() {
                Some(l) => latest = l,
                None => return Ok(no("This member does not accept connections.", false)),
            }
        }
        let r = &latest.roster;
        if r.ended {
            let proof = match r.role(id) {
                Some(role) if role.can_edit() => vec![Msg::Rosters(vec![latest.clone()])],
                Some(Role::Viewer) => vec![Msg::ViewerView(view_of(r))],
                None => Vec::new(),
                _ => Vec::new(),
            };
            return Ok(Admit::No { reason: ENDED.into(), permanent: true, removed: false, proof });
        }
        if r.is_banned(id) {
            return Ok(Admit::No { reason: REMOVED.into(), permanent: true, removed: true, proof: self.ban_proof(id, their_version) });
        }
        let role = match r.role(id) {
            Some(x) => x,
            None => match invite {
                None => return Ok(no("Not a member of this project.", false)),
                Some(secret) => {
                    if !r.role(&self.me).is_some_and(|m| m.perms().invite) {
                        return Ok(no("This member cannot admit new members.", false));
                    }
                    // A link renewed while this computer was away must not let anyone in or falsely
                    // permanently reject a valid renewed link before the member list is checked.
                    let lc = *self.list_check.lock();
                    if lc == ListCheck::Waiting {
                        return Ok(no("This member is still checking the member list. Trying again in a moment.", false));
                    }
                    if r.invite_role(&secret).is_none() {
                        let authoritative = self.is_host() || lc == ListCheck::Confirmed;
                        return Ok(no("This invite link is no longer valid. Ask for a new one.", authoritative));
                    }
                    let new_role = self.admit(id, name, &secret)?;
                    if new_role == MemberRole::Viewer { Role::Viewer } else { Role::Editor }
                }
            },
        };
        let latest = self.latest_signed().ok_or_else(|| anyhow::anyhow!("no member list"))?;
        if !latest.roster.serves(&self.me, id) {
            let proof = if role == Role::Viewer && their_version == 0 {
                vec![Msg::ViewerView(view_of(&latest.roster))]
            } else {
                vec![Msg::Rosters(self.rosters_after(their_version.saturating_sub(1)))]
            };
            return Ok(Admit::No { reason: "In this sync mode, these members do not sync directly.".into(), permanent: false, removed: false, proof });
        }
        Ok(Admit::Yes)
    }

    /// For a removed editor: the versions from its own up to the one that removed it, so it can
    /// check them. A read-only member never sees the member list: it gets only the host's order
    /// to delete its copy, if there is one.
    fn ban_proof(&self, id: &str, their_version: u64) -> Vec<Msg> {
        let chain = self.rosters_after(0);
        for (i, w) in chain.windows(2).enumerate() {
            if w[1].roster.is_banned(id) && !w[0].roster.is_banned(id) {
                // If `their_version > 0`, the peer still holds a Member chain (even if it was
                // downgraded to Viewer in an intermediate version before being banned) and needs
                // signed roster transitions to verify its removal and any WipeOrder.
                if their_version == 0 && !w[0].roster.role(id).is_some_and(|r| r.can_edit()) {
                    let order = chain.last().and_then(|l| l.roster.wipe_order(id).cloned());
                    return order.map(Msg::Wipe).into_iter().collect();
                }
                let from = (their_version as usize).clamp(1, i + 1);
                return vec![Msg::Rosters(chain[from..=i + 1].to_vec())];
            }
        }
        Vec::new()
    }

    // ------------------------------------------------------------------ dialing

    pub(super) async fn dial_loop(self: Arc<Self>) {
        let mut stop = self.stop_tx.subscribe();
        loop {
            if self.stopped() || self.gone().is_some() {
                break;
            }
            let targets = self.dial_targets();
            let joining = self.is_joining();
            let connected: std::collections::HashSet<String> = self.peers.lock().keys().cloned().collect();
            let mut start = Vec::new();
            {
                let mut dials = self.dialing.lock();
                dials.retain(|k, _| targets.contains(k));
                let mut busy = dials.values().any(|d| d.inflight);
                let now = Instant::now();
                for t in &targets {
                    if connected.contains(t) {
                        continue;
                    }
                    let d = dials.entry(t.clone()).or_insert_with(|| DialState { next: now, failures: 0, inflight: false });
                    if d.inflight || now < d.next {
                        continue;
                    }
                    // Give members with a lower id a moment to dial us first (fewer duplicates).
                    if !joining && t.as_str() < self.me.as_str() && self.started.elapsed() < Duration::from_secs(3) {
                        continue;
                    }
                    // While joining, knock on one door at a time (so only one admits us).
                    if joining && busy {
                        break;
                    }
                    d.inflight = true;
                    busy = true;
                    start.push(t.clone());
                }
            }
            for t in start {
                self.rt.spawn(self.clone().attempt(t));
            }
            self.update_link();
            tokio::select! {
                _ = stop.changed() => break,
                _ = self.kick.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }

    async fn attempt(self: Arc<Self>, target: String) {
        let started = Instant::now();
        let r = self.clone().dial_once(target.clone()).await;
        let now = Instant::now();
        let mut gone = None;
        {
            let mut dials = self.dialing.lock();
            if let Some(d) = dials.get_mut(&target) {
                d.inflight = false;
                match &r {
                    Ok(()) => {
                        if started.elapsed() >= Duration::from_secs(5) {
                            d.failures = 0;
                            d.next = now + Duration::from_secs(1);
                        } else {
                            d.failures = d.failures.saturating_add(1);
                            d.next = now + Duration::from_secs(2u64.pow(d.failures.min(4)));
                        }
                    }
                    Err(Refusal::NotServed(reason)) => {
                        // A new member knocks again soon (the door may open in a moment).
                        d.next = now + Duration::from_secs(if self.is_joining() { 3 } else { 60 });
                        *self.last_error.lock() = Some(reason.clone());
                    }
                    Err(Refusal::Permanent { reason, removed, wipe }) => {
                        d.next = now + Duration::from_secs(3600);
                        gone = Some((reason.clone(), *removed, *wipe));
                    }
                    Err(Refusal::Failed(e)) => {
                        d.failures += 1;
                        d.next = now + Duration::from_secs(2u64.pow(d.failures.min(5)));
                        *self.last_error.lock() = Some(format!("Cannot reach a member: {e}"));
                    }
                }
            }
        }
        match gone {
            Some((headline, true, wipe)) => self.removed(&headline, wipe || self.wipe_ordered.load(Ordering::SeqCst)),
            Some((reason, false, _)) => self.set_gone(reason),
            None => {}
        }
        self.update_link();
        self.kick.notify_one();
    }

    fn addr_for(&self, target: &str) -> Option<EndpointAddr> {
        if let Some(a) = self.addrbook.lock().get(target) {
            return Some(a.clone());
        }
        if let Some(a) = self.cfg.lock().entry.iter().find(|a| a.id.to_string() == target) {
            return Some(a.clone());
        }
        target.parse::<iroh::PublicKey>().ok().map(EndpointAddr::new)
    }

    async fn dial_once(self: Arc<Self>, target: String) -> Result<(), Refusal> {
        let addr = self.addr_for(&target).ok_or_else(|| fail(anyhow::anyhow!("no address")))?;
        let conn = tokio::time::timeout(CONNECT_TIMEOUT, self.endpoint.connect(addr, ALPN))
            .await
            .map_err(|_| fail(anyhow::anyhow!("timed out")))?
            .map_err(fail)?;
        if conn.remote_id().to_string() != target {
            return Err(fail(anyhow::anyhow!("connected to the wrong computer")));
        }
        if let Err(e) = crypto::require_pq(&conn) {
            conn.close(VarInt::from_u32(CLOSE_NOT_PQ), b"post-quantum key exchange required");
            return Err(fail(e));
        }
        let (mut send, mut recv) = tokio::time::timeout(HANDSHAKE_TIMEOUT, conn.open_bi())
            .await
            .map_err(|_| fail(anyhow::anyhow!("timed out opening stream")))?
            .map_err(fail)?;
        let hello = Msg::Hello {
            version: PROTOCOL_VERSION,
            share_id: self.share_id,
            invite: *self.join_invite.lock(),
            name: self.cfg.lock().my_name.clone(),
            roster_version: self.roster_version(),
            key_epoch: self.keys.read().current(),
            addr: self.endpoint.addr(),
        };
        self.send_direct(&mut send, &hello).await.map_err(fail)?;
        let mut proof: Vec<SignedRoster> = Vec::new();
        let mut welcome = None;
        for _ in 0..8 {
            let frame = match tokio::time::timeout(HANDSHAKE_TIMEOUT, proto::read_frame_capped(&mut recv, proto::MAX_HANDSHAKE_FRAME)).await {
                Ok(Ok(f)) => f,
                Ok(Err(e)) => {
                    if let Some(iroh::endpoint::ConnectionError::ApplicationClosed(c)) = conn.close_reason() {
                        if c.error_code == VarInt::from_u32(CLOSE_BAD_KEY) {
                            return Err(permanent("The invite link is not valid for this project (wrong key)."));
                        }
                    }
                    return Err(fail(e));
                }
                Err(_) => return Err(fail(anyhow::anyhow!("no answer"))),
            };
            let Some(msg) = self.open_control(&frame) else { continue };
            match msg {
                Msg::Welcome { roster_version, key_epoch, addr } => {
                    self.note_addr(&target, addr);
                    welcome = Some((roster_version, key_epoch));
                    break;
                }
                Msg::Reject { reason, permanent, removed } => {
                    conn.close(VarInt::from_u32(CLOSE_NORMAL), b"bye");
                    return Err(if permanent { self.permanent_refusal(&target, reason, removed, &proof) } else { Refusal::NotServed(reason) });
                }
                Msg::Wipe(order) => self.receive_wipe_order(&target, &order),
                Msg::Rosters(list) => {
                    proof.extend(list.iter().cloned());
                    let _ = self.accept_rosters(&target, list);
                }
                Msg::RosterRequest { after } => {
                    if self.peer_role(&target).is_some_and(|r| r.can_edit()) {
                        self.send_direct(&mut send, &Msg::Rosters(self.rosters_after(after))).await.map_err(fail)?;
                    }
                }
                Msg::ViewerView(v) => self.accept_view(&target, v),
                _ => {}
            }
        }
        let Some((their_version, their_epoch)) = welcome else { return Err(fail(anyhow::anyhow!("no Welcome"))) };
        self.run_peer(conn, send, recv, target, self.me.clone(), their_version, their_epoch).await.map_err(Refusal::Failed)
    }

    /// A refusal said to be final. Believed from the host or a co-host by new and read-only
    /// members; an editor believes it only with the signed version that removed it (or ended
    /// the sharing), so one member cannot cut it off by saying so.
    fn permanent_refusal(&self, from: &str, reason: String, removed: bool, proof: &[SignedRoster]) -> Refusal {
        let Some(latest) = self.latest() else {
            return if self.peer_role(from).is_some_and(|r| r.is_server()) {
                Refusal::Permanent { reason, removed, wipe: self.wipe_ordered.load(Ordering::SeqCst) }
            } else {
                Refusal::NotServed(reason)
            };
        };
        // The host can never be permanently refused/removed by any peer.
        if self.me == latest.host {
            return Refusal::NotServed(reason);
        }
        let i_am_server = latest.role(&self.me).is_some_and(|x| x.is_server());
        let ended_proof = proof.iter().any(|p| {
            let r = &p.roster;
            p.verify_signature().is_ok() && r.share_id == self.share_id && r.host == latest.host && r.version > latest.version && r.ended && r.signer == r.host
        });
        if ended_proof {
            return permanent(&format!("{ENDED} Your copy of the files stays on this computer."));
        }
        let ban_proof = proof.iter().find(|p| {
            let r = &p.roster;
            let authority = r.signer == latest.host || (!i_am_server && latest.role(&r.signer).is_some_and(|x| x.perms().remove));
            p.verify_signature().is_ok()
                && r.share_id == self.share_id
                && r.host == latest.host
                && r.version > latest.version
                && r.is_banned(&self.me)
                && authority
        });
        if let Some(p) = ban_proof {
            let wipe = p.roster.wipe_order(&self.me).is_some() || self.wipe_ordered.load(Ordering::SeqCst);
            Refusal::Permanent { reason: REMOVED.into(), removed: true, wipe }
        } else {
            Refusal::NotServed(reason)
        }
    }

    /// The host's order to delete this (read-only) member's copy, passed on by the host or a
    /// co-host. Only kept here; it takes effect with the removal it belongs to.
    fn receive_wipe_order(&self, from: &str, order: &super::roster::WipeOrder) {
        let host = self.cfg.lock().host_id.clone();
        if order.id == self.me && order.verify(&host, &self.share_id) && self.peer_role(from).is_some_and(|r| r.is_server()) {
            self.wipe_ordered.store(true, Ordering::SeqCst);
        }
    }

    // ------------------------------------------------------------------ one connection

    #[allow(clippy::too_many_arguments)]
    async fn run_peer(self: &Arc<Self>, conn: Connection, mut send: SendStream, mut recv: RecvStream, id: String, dialer: String, their_version: u64, their_epoch: u64) -> anyhow::Result<()> {
        let session_key = crypto::session_key(&conn, &self.share_id)?;
        let (raw_tx, mut rx) = mpsc::channel::<Msg>(PEER_QUEUE_CAP);
        let tx = PeerTx::new(raw_tx, conn.clone());
        let generation = self.generation.fetch_add(1, Ordering::SeqCst);
        {
            let mut peers = self.peers.lock();
            // Both ended up dialing each other simultaneously: keep the connection the lower id
            // opened, but never let a stale/dead connection reject a fresh reconnect.
            if let Some(old) = peers.get(&id) {
                if old.dialer != dialer
                    && old.dialer < dialer
                    && old.conn.close_reason().is_none()
                    && old.connected_at.elapsed() < Duration::from_secs(10)
                {
                    drop(peers);
                    conn.close(VarInt::from_u32(CLOSE_DUPLICATE), b"duplicate connection");
                    return Ok(());
                }
            }
            let peer = Peer {
                tx: tx.clone(),
                conn: conn.clone(),
                fetch_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_BLOBS_PER_PEER)),
                generation,
                dialer,
                connected_at: Instant::now(),
                key_epoch: their_epoch,
                session_key,
            };
            if let Some(old) = peers.insert(id.clone(), peer) {
                old.conn.close(VarInt::from_u32(CLOSE_DUPLICATE), b"duplicate connection");
            }
        }
        self.ever_connected.store(true, Ordering::SeqCst);
        let writer = {
            let (s, pid, c) = (self.clone(), id.clone(), conn.clone());
            self.rt.spawn(async move {
                while let Some(m) = rx.recv().await {
                    // Held back until the member list is confirmed (`ListCheck`).
                    if !m.is_control() && !s.content_with(&pid) {
                        continue;
                    }
                    let sealed = {
                        let k = s.keys.read();
                        proto::seal(&k, &m)
                    };
                    let Some(bytes) = sealed else { continue };
                    let write_ok = matches!(tokio::time::timeout(WRITE_TIMEOUT, proto::write_frame(&mut send, &bytes)).await, Ok(Ok(())));
                    if !write_ok {
                        // Close the connection so the reader loop exits instead of hanging as a zombie.
                        c.close(VarInt::from_u32(CLOSE_NORMAL), b"write failed");
                        break;
                    }
                }
                let _ = send.finish();
            })
        };
        let blob_server = {
            let (s, c, pid) = (self.clone(), conn.clone(), id.clone());
            let blob_permits = Arc::new(Semaphore::new(MAX_CONCURRENT_BLOBS_PER_PEER));
            self.rt.spawn(async move {
                while let Ok((bs, br)) = c.accept_bi().await {
                    if !s.content_with(&pid) {
                        continue;
                    }
                    let Ok(permit) = blob_permits.clone().try_acquire_owned() else {
                        continue;
                    };
                    let s2 = s.clone();
                    s.rt.spawn(async move {
                        let _permit = permit;
                        let _ = s2.serve_blob(bs, br).await;
                    });
                }
            })
        };
        self.greet(&id, &tx, their_version);
        if self.roster_version() > their_version {
            // Ahead of a host or co-host: it has nothing newer to show.
            self.check_list_with(&id, their_version);
        }
        self.update_link();
        self.events.changed(&self.root);
        let origin = format!("peer:{id}");
        let mut last_full_request: Option<Instant> = None;
        let result: anyhow::Result<()> = loop {
            let frame = match proto::read_frame_capped(&mut recv, proto::MAX_STREAM_FRAME).await {
                Ok(f) => f,
                Err(e) => break if conn.close_reason().is_some() { Ok(()) } else { Err(e) },
            };
            // A frame under a key this computer does not have yet is skipped: once the key
            // arrives, a new sync round brings everything.
            let opened = self.keys.read().open(&frame);
            let Ok((epoch, plain)) = opened else { continue };
            let Ok(msg) = proto::decode(epoch, &plain) else { continue };
            if !msg.is_control() && !self.content_with(&id) {
                // Held back until the member list is confirmed (`ListCheck`).
                if let Msg::SyncStep1(sv) = msg {
                    self.held_sync.lock().insert(id.clone(), sv);
                }
                continue;
            }
            let list = matches!(msg, Msg::Rosters(_));
            if !self.handle(&id, &tx, &session_key, &origin, msg, &mut last_full_request) {
                break Ok(());
            }
            if list {
                self.check_list_with(&id, their_version);
            }
        };
        writer.abort();
        blob_server.abort();
        self.held_sync.lock().remove(&id);
        {
            let mut peers = self.peers.lock();
            if peers.get(&id).map(|p| p.generation) == Some(generation) {
                peers.remove(&id);
            }
        }
        conn.close(VarInt::from_u32(CLOSE_NORMAL), b"bye");
        self.update_link();
        self.kick.notify_one();
        self.events.changed(&self.root);
        result
    }

    /// First messages on a new connection.
    fn greet(self: &Arc<Self>, id: &str, tx: &PeerTx, their_version: u64) {
        let role = self.peer_role(id);
        if let Some(latest) = self.latest_signed() {
            match role {
                Some(Role::Viewer) if their_version == 0 => {
                    let _ = tx.send(Msg::ViewerView(view_of(&latest.roster)));
                }
                Some(_) => {
                    // From their newest version on, so a different version with the same number
                    // (or a demotion from Editor to Viewer) is sent signed.
                    let list = self.rosters_after(their_version.saturating_sub(1));
                    if !list.is_empty() {
                        let _ = tx.send(Msg::Rosters(list));
                    }
                }
                None => {}
            }
        }
        self.send_keys();
        if role.is_some_and(|r| r.perms().invite) {
            self.send_invites_to(id);
        }
        let _ = tx.send(Msg::AddrBook(self.addrs_for(id)));
        let _ = tx.send(Msg::SyncStep1(self.core.lock().state_vector()));
        if self.activity_entries_visible() && self.may_see_activity(id) {
            let have = self.activity.lock().have();
            let _ = tx.send(Msg::ActivityHave(have));
        }
    }

    /// Does this computer take document updates from this peer? Never from read-only members.
    fn accepts_updates_from(&self, id: &str) -> bool {
        if self.is_joining() {
            return false;
        }
        self.peer_role(id).is_some_and(|r| r.can_edit())
    }

    /// One message on a connection. `false` ends the connection.
    fn handle(self: &Arc<Self>, id: &str, tx: &PeerTx, session_key: &[u8; 32], origin: &str, msg: Msg, last_full_request: &mut Option<Instant>) -> bool {
        match msg {
            Msg::SyncStep1(sv) => {
                let d = self.core.lock().diff(&sv);
                if let Ok(d) = d {
                    let _ = tx.send(Msg::SyncStep2(d));
                }
            }
            Msg::SyncStep2(u) => {
                if self.apply_from(id, &u, origin) && self.keys.read().current() > 0 {
                    self.synced.send_replace(true);
                    let missing = self.core.lock().missing_blobs();
                    for (h, p) in missing {
                        self.spawn_fetch(h, p, Some(id.to_string()));
                    }
                }
            }
            Msg::Update(u) => {
                self.apply_from(id, &u, origin);
            }
            Msg::Rosters(list) => {
                // Read-only viewers cannot submit roster updates or probe the member list via Rosters.
                if !self.peer_role(id).is_some_and(|r| r.can_edit()) {
                    return true;
                }
                if let Some(reply) = self.accept_rosters(id, list) {
                    let full = matches!(reply, Msg::RosterRequest { after: 0 });
                    if !full || last_full_request.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
                        if full {
                            *last_full_request = Some(Instant::now());
                        }
                        let _ = tx.send(reply);
                    }
                }
            }
            Msg::RosterRequest { after } => {
                if self.peer_role(id).is_some_and(|r| r.can_edit()) {
                    let list = self.rosters_after(after);
                    if !list.is_empty() {
                        let _ = tx.send(Msg::Rosters(list));
                    }
                }
            }
            Msg::ViewerView(v) => self.accept_view(id, v),
            Msg::KeyUpdate { epoch, sealed } => self.receive_key(session_key, epoch, &sealed),
            Msg::InviteSecrets { sealed } => self.receive_invites(session_key, &sealed),
            Msg::Activity(es) => self.receive_activity(id, es),
            Msg::ActivityHave(have) => {
                if self.may_see_activity(id) {
                    let missing = self.activity.lock().missing_for(&have);
                    for chunk in missing.chunks(500) {
                        let _ = tx.send(Msg::Activity(chunk.to_vec()));
                    }
                }
            }
            Msg::Awareness { origin: o, counter, data } => self.receive_awareness(id, o, counter, data),
            Msg::AddrBook(list) => self.receive_addrs(id, list),
            Msg::Leave => self.receive_leave(id),
            Msg::Reject { reason, permanent, removed } => {
                // A read-only member is told by the host or a co-host that it was removed (it
                // cannot check a member list); editors learn it from the signed version instead.
                if permanent && self.latest().is_none() && self.peer_role(id).is_some_and(|r| r.is_server()) {
                    if removed {
                        self.removed(&reason, self.wipe_ordered.load(Ordering::SeqCst));
                    } else {
                        self.set_gone(format!("{reason} Your copy of the files stays on this computer."));
                    }
                }
                return false;
            }
            Msg::Wipe(order) => self.receive_wipe_order(id, &order),
            _ => {}
        }
        true
    }

    /// Apply a document update from a peer (never from read-only members). Returns whether it
    /// was taken in.
    fn apply_from(self: &Arc<Self>, id: &str, u: &[u8], origin: &str) -> bool {
        if !self.accepts_updates_from(id) {
            return false;
        }
        let fx = self.core.lock().apply_update(u, origin);
        match fx {
            Ok(fx) => {
                debug_assert!(origin != ORIGIN_LOCAL);
                self.after(fx, Some(u), origin, Some(id));
                true
            }
            Err(e) => {
                eprintln!("collab: bad update from {}: {e:#}", short(id));
                false
            }
        }
    }

    // ------------------------------------------------------------------ binary files

    // Retire a superseded request while the document is still locked. A
    // subsequent update adding the same hash must be able to start a new one.
    fn fetch_still_wanted(&self, hash: &[u8; 32], path: &str) -> bool {
        let core = self.core.lock();
        if !self.stopped() && !self.is_wiping() && core.wants_blob(hash, path) {
            return true;
        }
        self.inflight.lock().remove(hash);
        false
    }

    pub(super) fn spawn_fetch(self: &Arc<Self>, hash: [u8; 32], path: String, prefer: Option<String>) {
        if !self.inflight.lock().insert(hash) {
            return;
        }
        let s = self.clone();
        self.rt.spawn(async move {
            let mut synced = s.synced.subscribe();
            let mut stop = s.stop_tx.subscribe();
            let mut attempt = 0u32;
            'fetch: while attempt < 10 {
                // A peer may have joined or become eligible while the last
                // snapshot was queued. Read the revision before taking a new one.
                synced.borrow_and_update();
                if !s.fetch_still_wanted(&hash, &path) {
                    return;
                }
                // Bursts on first sync must not overrun the peer's stream limit and
                // force otherwise healthy connections into exponential retry delays.
                let mut peers: Vec<_> = s.peers.lock().iter()
                    .map(|(id, p)| (id.clone(), p.generation, p.fetch_slots.clone()))
                    .collect();
                if let Some(i) = peers.iter().position(|(id, _, _)| Some(id) == prefer.as_ref()) {
                    peers[..=i].rotate_right(1);
                }
                // Do not let a slow peer block an idle one. Poll the preferred peer
                // first; dropping the other waiters releases any reserved slots.
                peers.retain(|(id, _, _)| s.content_with(id));
                let retry = Duration::from_millis(400 * 2u64.pow(attempt.min(5)));
                let mut tried = false;
                while !peers.is_empty() {
                    let slots = peers.iter().map(|(_, _, slots)| Box::pin(slots.clone().acquire_owned()));
                    let (permit, i, _) = tokio::select! {
                        biased;
                        _ = stop.changed() => break 'fetch,
                        result = futures_util::future::select_all(slots) => result,
                        // SyncStep2 for a newly available peer cannot start a
                        // second fetch of this hash. Refresh this one instead.
                        _ = synced.changed() => continue 'fetch,
                        // A peer that lacked the file may now have it. Retain
                        // the normal backoff and never exhaust the last attempt
                        // just because another peer's slots are busy.
                        _ = tokio::time::sleep(retry), if tried && attempt < 9 => {
                            attempt += 1;
                            continue 'fetch;
                        }
                    };
                    let (id, generation, _) = peers.remove(i);
                    let Ok(_permit) = permit else { continue 'fetch };
                    // Membership, the connection and the requested file may all have
                    // changed while queued. Never hold a project or peer lock across I/O.
                    if !s.fetch_still_wanted(&hash, &path) {
                        return;
                    }
                    let conn = s.peers.lock().get(&id)
                        .filter(|p| p.generation == generation)
                        .map(|p| p.conn.clone());
                    let Some(conn) = conn else { continue };
                    if !s.content_with(&id) {
                        continue;
                    }
                    tried = true;
                    if let Ok(Some(data)) = s.request_blob(&conn, hash).await {
                        let written = {
                            let mut core = s.core.lock();
                            if s.stopped() || s.is_wiping() {
                                break 'fetch;
                            }
                            let written = core.store_blob(&hash, &data);
                            // No paths added after this write will be covered
                            // by it. Release the hash before notifying the UI.
                            s.inflight.lock().remove(&hash);
                            written
                        };
                        if !written.is_empty() {
                            s.events.files_written(&s.root, &written);
                        }
                        return;
                    }
                }
                attempt += 1;
                if attempt < 10 {
                    tokio::select! {
                        _ = stop.changed() => break,
                        _ = synced.changed() => {},
                        _ = tokio::time::sleep(retry) => {},
                    }
                }
            }
            s.inflight.lock().remove(&hash);
        });
    }

    async fn request_blob(&self, conn: &Connection, hash: [u8; 32]) -> anyhow::Result<Option<Vec<u8>>> {
        let (mut send, mut recv) = tokio::time::timeout(HANDSHAKE_TIMEOUT, conn.open_bi()).await??;
        self.send_direct(&mut send, &Msg::BlobRequest { hash }).await?;
        send.finish()?;
        let frame = tokio::time::timeout(BLOB_TIMEOUT, proto::read_frame(&mut recv)).await??;
        let (epoch, plain) = self.keys.read().open(&frame)?;
        match proto::decode(epoch, &plain)? {
            Msg::BlobData { hash: h, data } if h == hash && blake3::hash(&data).as_bytes() == &hash => Ok(Some(data)),
            Msg::BlobMissing { .. } => Ok(None),
            _ => anyhow::bail!("unexpected reply to a file request"),
        }
    }

    async fn serve_blob(self: Arc<Self>, mut send: SendStream, mut recv: RecvStream) -> anyhow::Result<()> {
        let frame = tokio::time::timeout(HANDSHAKE_TIMEOUT, proto::read_frame_capped(&mut recv, proto::MAX_BLOB_REQ_FRAME)).await??;
        let (epoch, plain) = self.keys.read().open(&frame)?;
        let Msg::BlobRequest { hash } = proto::decode(epoch, &plain)? else { anyhow::bail!("expected a file request") };
        let data = self.core.lock().blob(&hash);
        let reply = match data {
            Some(data) => Msg::BlobData { hash, data },
            None => Msg::BlobMissing { hash },
        };
        let sealed = {
            let k = self.keys.read();
            proto::seal(&k, &reply)
        }
        .ok_or_else(|| anyhow::anyhow!("no key to send blob"))?;
        tokio::time::timeout(BLOB_TIMEOUT, proto::write_frame(&mut send, &sealed)).await??;
        send.finish()?;
        let _ = tokio::time::timeout(BLOB_TIMEOUT, send.stopped()).await;
        Ok(())
    }
}
