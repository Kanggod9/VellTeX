//! The roster: who belongs to a shared project, with which role and permissions, in which sync
//! mode, and which key protects its content.
//!
//! Every change is a new version signed with the endpoint key of the member who made it. Members
//! keep the whole chain from version 1 (signed by the host) and accept a new version only if the
//! signer was allowed to make that change in the version before it, so nobody can grant
//! themselves rights, and a removed member stays banned on every computer that has seen it.
//!
//! Rights:
//! * host: everything; the only one who can change the sync mode, nominate or demote co-hosts,
//!   grant co-host permissions and stop sharing for everyone;
//! * co-host: relays and records like the host; may invite (`invite`), remove editors and
//!   read-only members (`remove`), and switch members between editor and read-only and decide
//!   what read-only members see (`roles`) only if the host granted it;
//! * editor: edits;
//! * viewer (read-only): reads; its document updates are never accepted.

use iroh::{PublicKey, SecretKey, Signature};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncMode {
    /// Every member connects to every other member it can reach; works while the host is offline.
    Mesh,
    /// Members connect to the host and the co-hosts, which relay and record for everyone.
    CoHosts,
    /// Members connect to the host only.
    HostOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemberRole {
    CoHost,
    Editor,
    Viewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CoHostPerms {
    pub invite: bool,
    pub remove: bool,
    pub roles: bool,
}

impl CoHostPerms {
    pub const ALL: CoHostPerms = CoHostPerms { invite: true, remove: true, roles: true };

    pub fn describe(&self) -> String {
        let v: Vec<&str> = [(self.invite, "invite"), (self.remove, "remove"), (self.roles, "roles")]
            .into_iter()
            .filter_map(|(on, n)| on.then_some(n))
            .collect();
        if v.is_empty() { "none".into() } else { v.join(",") }
    }
}

/// What read-only members may see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ViewerPerms {
    pub activity: bool,
    pub members: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Member {
    /// Endpoint id (public key) of the member's endpoint for this project.
    pub id: String,
    pub name: String,
    pub role: MemberRole,
    /// Only meaningful for co-hosts.
    pub perms: CoHostPerms,
    pub added: i64,
}

/// The host's signed order to delete a removed member's copy of the project. Only the host can
/// make one (co-hosts' later versions carry it on); the removed member's app checks it before
/// deleting anything.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WipeOrder {
    pub id: String,
    pub ts: i64,
    pub sig: Vec<u8>,
}

impl WipeOrder {
    fn payload(share_id: &[u8; 16], id: &str, ts: i64) -> Vec<u8> {
        postcard::to_allocvec(&("velltex-collab delete copy", share_id, id, ts)).expect("order serializes")
    }

    pub fn new(host: &SecretKey, share_id: &[u8; 16], id: &str) -> WipeOrder {
        let ts = super::store::now_ms();
        let sig = host.sign(&Self::payload(share_id, id, ts)).to_bytes().to_vec();
        WipeOrder { id: id.to_string(), ts, sig }
    }

    /// Made by this host, for this project?
    pub fn verify(&self, host: &str, share_id: &[u8; 16]) -> bool {
        let Ok(pk) = host.parse::<PublicKey>() else { return false };
        let Ok(sig) = <[u8; 64]>::try_from(self.sig.as_slice()) else { return false };
        pk.verify(&Self::payload(share_id, &self.id, self.ts), &Signature::from_bytes(&sig)).is_ok()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Roster {
    pub share_id: [u8; 16],
    pub version: u64,
    pub host: String,
    pub host_name: String,
    pub mode: SyncMode,
    /// Everyone but the host.
    pub members: Vec<Member>,
    /// Removed members: never accepted again.
    pub banned: Vec<String>,
    /// Removed members whose copy the host asked to be deleted.
    pub wipe: Vec<WipeOrder>,
    pub viewer_perms: ViewerPerms,
    /// BLAKE3 of the current editor invite secret and read-only invite secret.
    pub invite_hash: [u8; 32],
    pub viewer_invite_hash: [u8; 32],
    /// Current content key: its number and BLAKE3 (the key itself travels only to members).
    pub key_epoch: u64,
    pub key_hash: [u8; 32],
    /// The host stopped sharing: no version may follow.
    pub ended: bool,
    /// BLAKE3 of the previous signed version (zeros for version 1), so a chain cannot be spliced.
    pub prev: [u8; 32],
    pub signer: String,
    pub ts: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignedRoster {
    pub roster: Roster,
    pub sig: Vec<u8>,
}

/// A member's role including the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Host,
    CoHost(CoHostPerms),
    Editor,
    Viewer,
}

impl Role {
    pub fn perms(&self) -> CoHostPerms {
        match self {
            Role::Host => CoHostPerms::ALL,
            Role::CoHost(p) => *p,
            _ => CoHostPerms::default(),
        }
    }
    pub fn is_server(&self) -> bool {
        matches!(self, Role::Host | Role::CoHost(_))
    }
    pub fn can_edit(&self) -> bool {
        !matches!(self, Role::Viewer)
    }
    pub fn label(&self) -> &'static str {
        match self {
            Role::Host => "host",
            Role::CoHost(_) => "coHost",
            Role::Editor => "editor",
            Role::Viewer => "viewer",
        }
    }
}

pub fn role_label(r: MemberRole) -> &'static str {
    match r {
        MemberRole::CoHost => "coHost",
        MemberRole::Editor => "editor",
        MemberRole::Viewer => "viewer",
    }
}

/// BLAKE3 of secrets and keys (what the member list stores instead of them).
pub fn hash(b: &[u8]) -> [u8; 32] {
    *blake3::hash(b).as_bytes()
}

impl Roster {
    /// Version 1, made by the host when sharing starts.
    pub fn genesis(share_id: [u8; 16], host: &str, host_name: &str, mode: SyncMode, invite: &[u8; 32], viewer_invite: &[u8; 32], key: &[u8; 32]) -> Roster {
        Roster {
            share_id,
            version: 1,
            host: host.to_string(),
            host_name: host_name.to_string(),
            mode,
            members: Vec::new(),
            banned: Vec::new(),
            wipe: Vec::new(),
            viewer_perms: ViewerPerms::default(),
            invite_hash: hash(invite),
            viewer_invite_hash: hash(viewer_invite),
            key_epoch: 1,
            key_hash: hash(key),
            ended: false,
            prev: [0; 32],
            signer: host.to_string(),
            ts: super::store::now_ms(),
        }
    }

    pub fn role(&self, id: &str) -> Option<Role> {
        if id == self.host {
            return Some(Role::Host);
        }
        if self.banned.iter().any(|b| b == id) {
            return None;
        }
        self.members.iter().find(|m| m.id == id).map(|m| match m.role {
            MemberRole::CoHost => Role::CoHost(m.perms),
            MemberRole::Editor => Role::Editor,
            MemberRole::Viewer => Role::Viewer,
        })
    }

    pub fn name(&self, id: &str) -> Option<String> {
        if id == self.host {
            return Some(self.host_name.clone());
        }
        self.members.iter().find(|m| m.id == id).map(|m| m.name.clone())
    }

    pub fn is_banned(&self, id: &str) -> bool {
        self.banned.iter().any(|b| b == id)
    }

    /// The host's valid order to delete this removed member's copy, if any.
    pub fn wipe_order(&self, id: &str) -> Option<&WipeOrder> {
        self.wipe.iter().find(|o| o.id == id && self.is_banned(id) && o.verify(&self.host, &self.share_id))
    }

    /// Which role a presented invite secret grants, if it is current.
    pub fn invite_role(&self, secret: &[u8; 32]) -> Option<MemberRole> {
        let h = hash(secret);
        if super::crypto::ct_eq(&h, &self.invite_hash) {
            Some(MemberRole::Editor)
        } else if super::crypto::ct_eq(&h, &self.viewer_invite_hash) {
            Some(MemberRole::Viewer)
        } else {
            None
        }
    }

    pub fn key_matches(&self, epoch: u64, key: &[u8; 32]) -> bool {
        epoch == self.key_epoch && super::crypto::ct_eq(&hash(key), &self.key_hash)
    }

    /// Should `me` accept a connection from `other` (both members) in this roster's mode?
    pub fn serves(&self, me: &str, other: &str) -> bool {
        let (Some(rm), Some(ro)) = (self.role(me), self.role(other)) else { return false };
        match self.mode {
            SyncMode::HostOnly => rm == Role::Host,
            SyncMode::CoHosts => rm.is_server(),
            // Read-only members are served by the host and co-hosts only.
            SyncMode::Mesh => rm.can_edit() && (ro.can_edit() || rm.is_server()),
        }
    }

    /// Members `me` should connect to in this roster's mode: whoever serves it, and whom it
    /// serves (so a member whose address changed is found from either side).
    pub fn dial_targets(&self, me: &str) -> Vec<String> {
        let mut all: Vec<String> = vec![self.host.clone()];
        all.extend(self.members.iter().map(|m| m.id.clone()));
        all.into_iter().filter(|o| o != me && !self.is_banned(o) && (self.serves(o, me) || self.serves(me, o))).collect()
    }

    pub fn sign(self, sk: &SecretKey) -> SignedRoster {
        let mut r = self;
        r.signer = sk.public().to_string();
        let sig = sk.sign(&postcard::to_allocvec(&r).expect("roster serializes")).to_bytes().to_vec();
        SignedRoster { roster: r, sig }
    }
}

impl SignedRoster {
    /// BLAKE3 of this signed version (what the next version names as `prev`).
    pub fn digest(&self) -> [u8; 32] {
        hash(&postcard::to_allocvec(self).expect("roster serializes"))
    }

    /// A copy of this version to edit into the next one (to be signed).
    pub fn successor(&self) -> Roster {
        let mut r = self.roster.clone();
        r.version += 1;
        r.prev = self.digest();
        r.ts = super::store::now_ms();
        r
    }

    pub fn verify_signature(&self) -> anyhow::Result<()> {
        let pk: PublicKey = self.roster.signer.parse().map_err(|_| anyhow::anyhow!("bad signer id"))?;
        let sig_bytes: [u8; 64] = self.sig.as_slice().try_into().map_err(|_| anyhow::anyhow!("bad signature length"))?;
        let sig = Signature::from_bytes(&sig_bytes);
        let bytes = postcard::to_allocvec(&self.roster)?;
        pk.verify(&bytes, &sig).map_err(|_| anyhow::anyhow!("roster signature is invalid"))
    }

    /// Check the first version of a chain: signed by the host the invite named.
    pub fn check_genesis(&self, host: &str, share_id: &[u8; 16]) -> anyhow::Result<()> {
        let r = &self.roster;
        if r.version != 1 || r.host != host || r.signer != host || &r.share_id != share_id {
            anyhow::bail!("the first member list is not from the host");
        }
        self.verify_signature()
    }

    /// May `self` follow `prev_signed`? The signer must have had the right to make every change.
    pub fn check_transition(&self, prev_signed: &SignedRoster) -> anyhow::Result<()> {
        let (n, prev) = (&self.roster, &prev_signed.roster);
        if n.share_id != prev.share_id || n.host != prev.host {
            anyhow::bail!("member list for another project");
        }
        if prev.version.checked_add(1) != Some(n.version) || n.prev != prev_signed.digest() {
            anyhow::bail!("member list version {} does not follow {}", n.version, prev.version);
        }
        if prev.ended {
            anyhow::bail!("the host stopped sharing this project");
        }
        if n.is_banned(&n.host) {
            anyhow::bail!("the host cannot be removed");
        }
        {
            let mut seen_members = std::collections::HashSet::with_capacity(n.members.len());
            for m in &n.members {
                if m.id == n.host || !seen_members.insert(m.id.as_str()) {
                    anyhow::bail!("duplicate or invalid member in member list");
                }
            }
            let mut seen_banned = std::collections::HashSet::with_capacity(n.banned.len());
            for b in &n.banned {
                if !seen_banned.insert(b.as_str()) {
                    anyhow::bail!("duplicate removed member in member list");
                }
            }
        }
        self.verify_signature()?;
        // Orders to delete a copy: kept for good, only for removed members, only from the host.
        if n.wipe.len() < prev.wipe.len() || n.wipe[..prev.wipe.len()] != prev.wipe[..] {
            anyhow::bail!("an order to delete a removed member's copy was dropped");
        }
        for o in &n.wipe[prev.wipe.len()..] {
            if !n.is_banned(&o.id) || !o.verify(&n.host, &n.share_id) {
                anyhow::bail!("only the host can have a removed member's copy deleted");
            }
        }
        if n.signer == prev.host {
            return Ok(());
        }
        let p = match prev.role(&n.signer) {
            Some(Role::CoHost(p)) => p,
            _ => anyhow::bail!("only the host and co-hosts can change the member list"),
        };
        let deny = |what: &str| -> anyhow::Result<()> { anyhow::bail!("a co-host without permission tried to {what}") };
        if n.mode != prev.mode || n.host_name != prev.host_name || n.ended {
            return deny("change host settings");
        }
        for b in &prev.banned {
            if !n.banned.contains(b) {
                return deny("readmit a removed member");
            }
        }
        for b in &n.banned {
            if !prev.banned.contains(b)
                && (!p.remove || b == &prev.host || prev.role(b).is_some_and(|r| r.is_server()) || n.members.iter().any(|m| m.id == *b))
            {
                return deny("remove members");
            }
        }
        for m in &prev.members {
            match n.members.iter().find(|x| x.id == m.id) {
                None => {
                    // (Without a ban when the member left on their own.)
                    if !p.remove || m.role == MemberRole::CoHost {
                        return deny("remove a member");
                    }
                }
                Some(x) => {
                    if m.name != x.name || m.added != x.added {
                        return deny("change member details");
                    }
                    let cohost_change = (m.role == MemberRole::CoHost) != (x.role == MemberRole::CoHost)
                        || (m.role == MemberRole::CoHost && m.perms != x.perms);
                    if cohost_change {
                        return deny("change co-hosts");
                    }
                    if m.role != x.role && !p.roles {
                        return deny("change roles");
                    }
                }
            }
        }
        for x in &n.members {
            if !prev.members.iter().any(|m| m.id == x.id) {
                if !p.invite || x.role == MemberRole::CoHost {
                    return deny("admit members");
                }
                if prev.is_banned(&x.id) {
                    return deny("admit a removed member");
                }
            }
        }
        if n.viewer_perms != prev.viewer_perms && !p.roles {
            return deny("change what read-only members see");
        }
        if (n.invite_hash != prev.invite_hash || n.viewer_invite_hash != prev.viewer_invite_hash) && !(p.invite || p.remove) {
            return deny("renew invites");
        }
        let key_changed = n.key_epoch != prev.key_epoch || n.key_hash != prev.key_hash;
        if key_changed && (!p.remove || prev.key_epoch.checked_add(1) != Some(n.key_epoch)) {
            return deny("change the project key");
        }
        Ok(())
    }

    /// Of two different versions with the same number (made concurrently, e.g. while the host
    /// and a co-host were not connected): the host's wins, then the lower signer id, the earlier
    /// time and finally the lower signature, so every computer picks the same one.
    pub fn wins_over(&self, other: &SignedRoster) -> bool {
        let rank = |s: &SignedRoster| (s.roster.signer != s.roster.host, s.roster.signer.clone(), s.roster.ts, s.sig.clone());
        rank(self) < rank(other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> (SecretKey, SecretKey, SecretKey, SecretKey) {
        (SecretKey::generate(), SecretKey::generate(), SecretKey::generate(), SecretKey::generate())
    }

    fn base(host: &SecretKey) -> Roster {
        Roster::genesis([1; 16], &host.public().to_string(), "Host", SyncMode::Mesh, &[1; 32], &[2; 32], &[3; 32])
    }

    fn add(r: &mut Roster, id: &SecretKey, role: MemberRole, perms: CoHostPerms) {
        r.members.push(Member { id: id.public().to_string(), name: "m".into(), role, perms, added: 0 });
    }

    fn next(prev: &SignedRoster, f: impl FnOnce(&mut Roster)) -> Roster {
        let mut r = prev.successor();
        f(&mut r);
        r
    }

    /// Version 2 (signed by the host) with a co-host `c` (perms) and an editor `e`.
    fn with_members(h: &SecretKey, c: &SecretKey, perms: CoHostPerms, e: &SecretKey) -> SignedRoster {
        let g = base(h).sign(h);
        next(&g, |r| {
            add(r, c, MemberRole::CoHost, perms);
            add(r, e, MemberRole::Editor, CoHostPerms::default());
        })
        .sign(h)
    }

    #[test]
    fn genesis_and_signatures() {
        let (h, a, _, _) = keys();
        let g = base(&h).sign(&h);
        g.check_genesis(&h.public().to_string(), &[1; 16]).unwrap();
        assert!(g.check_genesis(&a.public().to_string(), &[1; 16]).is_err());
        let mut forged = g.clone();
        forged.roster.mode = SyncMode::HostOnly;
        assert!(forged.verify_signature().is_err());
        // Signed by someone else than the host: not a valid start.
        assert!(base(&h).sign(&a).check_genesis(&h.public().to_string(), &[1; 16]).is_err());
    }

    #[test]
    fn cohost_rights_follow_the_host_grants() {
        let (h, c, e, v) = keys();
        let r1 = with_members(&h, &c, CoHostPerms { invite: true, remove: false, roles: false }, &e);

        // Co-host may admit an editor or viewer (invite) ...
        let ok = next(&r1, |r| add(r, &v, MemberRole::Viewer, CoHostPerms::default())).sign(&c);
        ok.check_transition(&r1).unwrap();
        // ... but not a co-host, not remove (no `remove`), not change roles (no `roles`), not the mode.
        let x = next(&r1, |r| add(r, &v, MemberRole::CoHost, CoHostPerms::ALL)).sign(&c);
        assert!(x.check_transition(&r1).is_err());
        let x = next(&r1, |r| {
            r.members.retain(|m| m.id != e.public().to_string());
            r.banned.push(e.public().to_string());
        })
        .sign(&c);
        assert!(x.check_transition(&r1).is_err());
        let x = next(&r1, |r| r.members[1].role = MemberRole::Viewer).sign(&c);
        assert!(x.check_transition(&r1).is_err());
        let x = next(&r1, |r| r.mode = SyncMode::HostOnly).sign(&c);
        assert!(x.check_transition(&r1).is_err());
        let x = next(&r1, |r| r.ended = true).sign(&c);
        assert!(x.check_transition(&r1).is_err());
        // Cannot raise its own permissions.
        let x = next(&r1, |r| r.members[0].perms = CoHostPerms::ALL).sign(&c);
        assert!(x.check_transition(&r1).is_err());
        // An editor can change nothing.
        let x = next(&r1, |r| r.viewer_perms.activity = true).sign(&e);
        assert!(x.check_transition(&r1).is_err());
        // The host can do anything; versions must be consecutive and name their predecessor.
        next(&r1, |r| r.mode = SyncMode::CoHosts).sign(&h).check_transition(&r1).unwrap();
        let mut skip = next(&r1, |_| {});
        skip.version += 1;
        assert!(skip.sign(&h).check_transition(&r1).is_err());
        let spliced = next(&r1, |r| r.prev = [7; 32]).sign(&h);
        assert!(spliced.check_transition(&r1).is_err());
        // Nothing follows the end of sharing.
        let end = next(&r1, |r| r.ended = true).sign(&h);
        end.check_transition(&r1).unwrap();
        assert!(next(&end, |r| r.ended = false).sign(&h).check_transition(&end).is_err());
    }

    #[test]
    fn removal_bans_and_rotates_key() {
        let (h, c, e, _) = keys();
        let r1 = with_members(&h, &c, CoHostPerms { invite: false, remove: true, roles: false }, &e);
        let eid = e.public().to_string();
        let r2 = next(&r1, |r| {
            r.members.retain(|m| m.id != eid);
            r.banned.push(eid.clone());
            r.key_epoch += 1;
            r.key_hash = [9; 32];
            r.invite_hash = [8; 32];
        })
        .sign(&c);
        r2.check_transition(&r1).unwrap();
        assert!(r2.roster.role(&eid).is_none());
        assert!(!r2.roster.serves(&h.public().to_string(), &eid));
        // Nobody but the host can lift a ban; a banned id can never be admitted.
        let r3 = next(&r2, |r| r.banned.clear()).sign(&c);
        assert!(r3.check_transition(&r2).is_err());
        let r3 = next(&r2, |r| add(r, &e, MemberRole::Editor, CoHostPerms::default())).sign(&c);
        assert!(r3.check_transition(&r2).is_err());
        assert!(r2.roster.role(&eid).is_none(), "banned even if listed");
        // A co-host cannot remove another co-host; the key epoch only moves by one.
        let x = next(&r1, |r| r.members.retain(|m| m.role != MemberRole::CoHost)).sign(&c);
        assert!(x.check_transition(&r1).is_err());
        let x = next(&r1, |r| r.key_epoch += 2).sign(&c);
        assert!(x.check_transition(&r1).is_err());
    }

    #[test]
    fn only_the_host_orders_a_copy_deleted() {
        let (h, c, e, _) = keys();
        let r1 = with_members(&h, &c, CoHostPerms::ALL, &e);
        let eid = e.public().to_string();
        let ban = |r: &mut Roster| {
            r.members.retain(|m| m.id != eid);
            r.banned.push(eid.clone());
        };
        // The host removes Bo and orders the copy deleted.
        let by_host = next(&r1, |r| {
            ban(r);
            r.wipe.push(WipeOrder::new(&h, &r.share_id, &eid));
        })
        .sign(&h);
        by_host.check_transition(&r1).unwrap();
        assert!(by_host.roster.wipe_order(&eid).is_some());
        // A co-host who may remove members still cannot order a deletion, not even with an order
        // it signed itself.
        let x = next(&r1, |r| {
            ban(r);
            r.wipe.push(WipeOrder::new(&c, &r.share_id, &eid));
        })
        .sign(&c);
        assert!(x.check_transition(&r1).is_err());
        // An order is only for removed members, and is never dropped later.
        let x = next(&r1, |r| r.wipe.push(WipeOrder::new(&h, &r.share_id, &eid))).sign(&h);
        assert!(x.check_transition(&r1).is_err());
        let x = next(&by_host, |r| r.wipe.clear()).sign(&c);
        assert!(x.check_transition(&by_host).is_err());
        next(&by_host, |r| r.viewer_perms.members = true).sign(&c).check_transition(&by_host).unwrap();
        // An order for another project does not count.
        let other = WipeOrder::new(&h, &[9; 16], &eid);
        assert!(!other.verify(&h.public().to_string(), &[1; 16]));
    }

    #[test]
    fn modes_decide_who_connects_to_whom() {
        let (h, c, e, v) = keys();
        let mut r = base(&h);
        add(&mut r, &c, MemberRole::CoHost, CoHostPerms::default());
        add(&mut r, &e, MemberRole::Editor, CoHostPerms::default());
        add(&mut r, &v, MemberRole::Viewer, CoHostPerms::default());
        let [hs, cs, es, vs] = [&h, &c, &e, &v].map(|k| k.public().to_string());
        let sorted = |mut x: Vec<String>| {
            x.sort();
            x
        };
        // Mesh: editors dial everyone who edits; viewers only host and co-hosts.
        assert_eq!(sorted(r.dial_targets(&es)), sorted(vec![hs.clone(), cs.clone()]));
        assert_eq!(sorted(r.dial_targets(&vs)), sorted(vec![hs.clone(), cs.clone()]));
        assert!(r.serves(&es, &cs) && !r.serves(&es, &vs));
        r.mode = SyncMode::CoHosts;
        assert_eq!(sorted(r.dial_targets(&es)), sorted(vec![hs.clone(), cs.clone()]));
        assert!(!r.serves(&es, &cs));
        r.mode = SyncMode::HostOnly;
        assert_eq!(r.dial_targets(&es), vec![hs.clone()]);
        assert_eq!(r.dial_targets(&cs), vec![hs.clone()]);
        assert_eq!(sorted(r.dial_targets(&hs)), sorted(vec![cs.clone(), es.clone(), vs.clone()]));
    }

    #[test]
    fn host_version_wins_a_conflict() {
        let (h, c, e, _) = keys();
        let r1 = with_members(&h, &c, CoHostPerms::ALL, &e);
        let by_host = next(&r1, |r| r.viewer_perms.members = true).sign(&h);
        let by_cohost = next(&r1, |r| r.viewer_perms.activity = true).sign(&c);
        assert!(by_host.wins_over(&by_cohost));
        assert!(!by_cohost.wins_over(&by_host));
    }

    #[test]
    fn cohost_cannot_ban_host_or_cohost_or_duplicate_members() {
        let (h, c, c2, e) = keys();
        let g = base(&h).sign(&h);
        let r1 = next(&g, |r| {
            add(r, &c, MemberRole::CoHost, CoHostPerms::ALL);
            add(r, &c2, MemberRole::CoHost, CoHostPerms::default());
            add(r, &e, MemberRole::Editor, CoHostPerms::default());
        })
        .sign(&h);
        // Co-host trying to add host to banned (while leaving members intact) must fail.
        let ban_host = next(&r1, |r| r.banned.push(h.public().to_string())).sign(&c);
        assert!(ban_host.check_transition(&r1).is_err());
        assert_eq!(ban_host.roster.role(&h.public().to_string()), Some(Role::Host));
        // Co-host trying to ban another co-host must fail.
        let ban_cohost = next(&r1, |r| r.banned.push(c2.public().to_string())).sign(&c);
        assert!(ban_cohost.check_transition(&r1).is_err());
        // Co-host banning an editor while leaving them in `members` must fail.
        let half_ban = next(&r1, |r| r.banned.push(e.public().to_string())).sign(&c);
        assert!(half_ban.check_transition(&r1).is_err());
        // Duplicate member IDs or mutating an existing member's name must fail.
        let dup = next(&r1, |r| add(r, &e, MemberRole::Editor, CoHostPerms::default())).sign(&c);
        assert!(dup.check_transition(&r1).is_err());
        let rename = next(&r1, |r| r.members.iter_mut().find(|m| m.id == e.public().to_string()).unwrap().name = "spoof".into()).sign(&c);
        assert!(rename.check_transition(&r1).is_err());
    }
}
