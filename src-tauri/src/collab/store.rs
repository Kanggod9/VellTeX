//! What a collaboration session keeps between runs, and its activity record.
//!
//! `<local data>/collab/<share id>-<folder key>/` holds `session.json` (no secrets), `doc.bin`
//! (the shared document, so offline edits merge correctly later), `rosters.json` (the signed
//! member list, every version) or `view.json` (what a read-only member is told), `activity.json`,
//! `manifest.json` (which shared files were on disk, to tell files deleted while VellTeX was closed
//! from files never written) and `addrbook.json`. The secrets (endpoint key, handshake and content
//! keys, invite secrets) go to the system keychain, or to `secrets.json` for test profiles.

use super::proto::{RelayChoice, ViewerView};
use super::roster::SignedRoster;
use iroh::{EndpointAddr, PublicKey, SecretKey, Signature};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const KEYRING_SERVICE: &str = "VellTeX collaboration";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfig {
    /// 16 random bytes, hex.
    pub share_id: String,
    pub root: String,
    pub project_name: String,
    pub my_name: String,
    pub relay: RelayChoice,
    pub host_id: String,
    /// Where to knock first (from the invite), until the member list says more.
    pub entry: Vec<EndpointAddr>,
    pub created: i64,
    /// Removed from the project, or the host stopped sharing it: why (no more connections).
    #[serde(default)]
    pub gone: Option<String>,
    /// The UDP port this project's endpoint was given the first time; used again on every start
    /// so the address other members saved stays right (it matters when the relay is off).
    #[serde(default)]
    pub port: Option<u16>,
    /// A member's copy: the folder it was joined into (the projects folder at the time). Only a
    /// copy VellTeX made there can be deleted when the host removes this member and asks for it.
    #[serde(default)]
    pub joined_into: Option<String>,
}

#[derive(Clone)]
pub struct Secrets {
    pub endpoint: [u8; 32],
    pub handshake: [u8; 32],
    pub content: BTreeMap<u64, [u8; 32]>,
    /// Invite secrets (editor, read-only), known to the host and to co-hosts who may invite.
    pub invites: Option<([u8; 32], [u8; 32])>,
    /// Joining: the invite secret presented to the host or co-host.
    pub join_invite: Option<[u8; 32]>,
}

#[derive(Serialize, Deserialize)]
struct SecretsFile {
    endpoint: String,
    handshake: String,
    content: Vec<(u64, String)>,
    invites: Option<(String, String)>,
    join_invite: Option<String>,
}

pub fn collab_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(d) = TEST_DIR.lock().clone() {
        return d;
    }
    crate::util::local_dir().join("collab")
}

/// Tests keep their sessions in a temporary folder.
#[cfg(test)]
pub static TEST_DIR: parking_lot::Mutex<Option<PathBuf>> = parking_lot::Mutex::new(None);

pub fn session_dir(share_id: &str, root: &Path) -> PathBuf {
    collab_dir().join(format!("{share_id}-{}", crate::util::path_key(root)))
}

fn use_file_secrets() -> bool {
    cfg!(test) || std::env::var_os("VELLTEX_TEST_PROFILE").is_some()
}

fn hx(b: &[u8]) -> String {
    super::files::hex_encode(b)
}

fn unhx<const N: usize>(s: &str) -> Option<[u8; N]> {
    super::files::hex_decode(s)?.try_into().ok()
}

impl Secrets {
    fn encode(&self) -> String {
        serde_json::to_string(&SecretsFile {
            endpoint: hx(&self.endpoint),
            handshake: hx(&self.handshake),
            content: self.content.iter().map(|(e, k)| (*e, hx(k))).collect(),
            invites: self.invites.map(|(a, b)| (hx(&a), hx(&b))),
            join_invite: self.join_invite.map(|j| hx(&j)),
        })
        .expect("secrets serialize")
    }

    fn decode(s: &str) -> Option<Secrets> {
        let f: SecretsFile = serde_json::from_str(s).ok()?;
        Some(Secrets {
            endpoint: unhx(&f.endpoint)?,
            handshake: unhx(&f.handshake)?,
            content: f.content.iter().map(|(e, k)| Some((*e, unhx(k)?))).collect::<Option<_>>()?,
            invites: match f.invites {
                Some((a, b)) => Some((unhx(&a)?, unhx(&b)?)),
                None => None,
            },
            join_invite: match f.join_invite {
                Some(j) => Some(unhx(&j)?),
                None => None,
            },
        })
    }

    pub fn save(&self, dir: &Path, account: &str) -> anyhow::Result<()> {
        if use_file_secrets() {
            std::fs::create_dir_all(dir)?;
            return crate::util::write_atomic(&dir.join("secrets.json"), self.encode().as_bytes());
        }
        keyring::Entry::new(KEYRING_SERVICE, account)?
            .set_password(&self.encode())
            .map_err(|e| anyhow::anyhow!("could not store the collaboration keys in the system keychain: {e}"))
    }

    pub fn load(dir: &Path, account: &str) -> anyhow::Result<Secrets> {
        let s = if use_file_secrets() {
            std::fs::read_to_string(dir.join("secrets.json"))?
        } else {
            keyring::Entry::new(KEYRING_SERVICE, account)?
                .get_password()
                .map_err(|e| anyhow::anyhow!("the collaboration keys are missing from the system keychain: {e}"))?
        };
        Secrets::decode(&s).ok_or_else(|| anyhow::anyhow!("the stored collaboration keys are damaged"))
    }

    pub fn delete(dir: &Path, account: &str) {
        let _ = std::fs::remove_file(dir.join("secrets.json"));
        if !use_file_secrets() {
            if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, account) {
                let _ = e.delete_credential();
            }
        }
    }
}

impl SessionConfig {
    pub fn dir(&self) -> PathBuf {
        session_dir(&self.share_id, Path::new(&self.root))
    }

    /// Keychain account name of this session's secrets.
    pub fn account(&self) -> String {
        format!("{}-{}", self.share_id, crate::util::path_key(Path::new(&self.root)))
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let dir = self.dir();
        std::fs::create_dir_all(&dir)?;
        crate::util::write_atomic(&dir.join("session.json"), serde_json::to_string_pretty(self)?.as_bytes())
    }

    fn all() -> Vec<SessionConfig> {
        let Ok(rd) = std::fs::read_dir(collab_dir()) else { return Vec::new() };
        rd.flatten()
            .filter_map(|e| serde_json::from_str::<SessionConfig>(&std::fs::read_to_string(e.path().join("session.json")).ok()?).ok())
            .collect()
    }

    /// The saved session of a project folder, if it was shared or joined.
    pub fn find(root: &Path) -> Option<SessionConfig> {
        let want = crate::util::normalize_for_compare(root);
        Self::all().into_iter().find(|c| crate::util::normalize_for_compare(Path::new(&c.root)) == want)
    }

    /// Every saved session of this shared project on this computer.
    pub fn of_share(share_id: &str) -> Vec<SessionConfig> {
        Self::all().into_iter().filter(|c| c.share_id == share_id).collect()
    }

    /// A saved session of this shared project whose folder still exists (already joined).
    #[cfg_attr(test, allow(dead_code))]
    pub fn find_share(share_id: &str) -> Option<SessionConfig> {
        Self::all().into_iter().find(|c| c.share_id == share_id && Path::new(&c.root).is_dir())
    }
}

fn load_json<T: serde::de::DeserializeOwned>(path: PathBuf) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn save_json<T: Serialize>(path: PathBuf, v: &T) -> anyhow::Result<()> {
    crate::util::write_atomic(&path, serde_json::to_string(v)?.as_bytes())
}

pub fn load_doc(dir: &Path) -> Option<Vec<u8>> {
    std::fs::read(dir.join("doc.bin")).ok()
}

pub fn save_doc(dir: &Path, state: &[u8]) -> anyhow::Result<()> {
    crate::util::write_atomic(&dir.join("doc.bin"), state)
}

pub fn load_rosters(dir: &Path) -> Vec<SignedRoster> {
    load_json(dir.join("rosters.json")).unwrap_or_default()
}

pub fn save_rosters(dir: &Path, chain: &[SignedRoster]) -> anyhow::Result<()> {
    save_json(dir.join("rosters.json"), &chain)
}

pub fn load_view(dir: &Path) -> Option<ViewerView> {
    load_json(dir.join("view.json"))
}

pub fn save_view(dir: &Path, v: &ViewerView) -> anyhow::Result<()> {
    save_json(dir.join("view.json"), v)
}

pub fn load_manifest(dir: &Path) -> Option<BTreeSet<String>> {
    load_json(dir.join("manifest.json"))
}

pub fn save_manifest(dir: &Path, m: &BTreeSet<String>) -> anyhow::Result<()> {
    save_json(dir.join("manifest.json"), m)
}

pub fn load_addrbook(dir: &Path) -> HashMap<String, EndpointAddr> {
    load_json(dir.join("addrbook.json")).unwrap_or_default()
}

pub fn save_addrbook(dir: &Path, b: &HashMap<String, EndpointAddr>) -> anyhow::Result<()> {
    save_json(dir.join("addrbook.json"), b)
}

// ---------------------------------------------------------------------------------- removals

/// This computer was removed from a shared project. Kept apart from the session (which may be
/// deleted along with the copy), so the app never syncs that copy again and joins the project
/// again only through an invite link made after the removal (as a new member).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalRecord {
    pub share_id: String,
    pub project_name: String,
    /// BLAKE3 of every invite secret the member list named before the removal: links made then
    /// are refused here at once (they no longer work anyway; this also covers a co-host whose
    /// list is out of date). Unknown for read-only members, who never see the list.
    #[serde(default)]
    pub old_invites: Vec<[u8; 32]>,
    pub root: String,
    pub at: i64,
    /// The host asked for this computer's copy to be deleted, and this folder may be (the one
    /// VellTeX made when joining). Deleted for good once `wiped`.
    pub wipe: Option<String>,
    pub wiped: bool,
    /// Joined again since, through a new link (a deletion still pending goes on).
    #[serde(default)]
    pub readmitted: bool,
}

/// Where the removal records are kept (outside every session folder).
pub fn removals_file() -> PathBuf {
    collab_dir().join("removed.json")
}

static REMOVALS: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

pub fn load_removals(file: &Path) -> Vec<RemovalRecord> {
    load_json(file.to_path_buf()).unwrap_or_default()
}

/// Add a record, or update the one for the same copy (a deletion order is never taken back). A
/// copy joined again into the same folder and removed again gets a new record.
pub fn note_removal(file: &Path, rec: RemovalRecord) -> anyhow::Result<()> {
    let _g = REMOVALS.lock();
    let mut all = load_removals(file);
    let same = |r: &RemovalRecord| r.share_id == rec.share_id && r.root == rec.root;
    match all.iter_mut().find(|r| same(r)) {
        Some(r) if r.readmitted => *r = rec,
        Some(r) => {
            if r.wipe.is_none() {
                r.wipe = rec.wipe;
            }
        }
        None => all.push(rec),
    }
    if let Some(p) = file.parent() {
        std::fs::create_dir_all(p)?;
    }
    save_json(file.to_path_buf(), &all)
}

pub fn mark_wiped(file: &Path, share_id: &str, root: &str) {
    let _g = REMOVALS.lock();
    let mut all = load_removals(file);
    for r in all.iter_mut().filter(|r| r.share_id == share_id && r.root == root) {
        r.wiped = true;
    }
    let _ = save_json(file.to_path_buf(), &all);
}

/// Was this computer removed from that project (and not invited back since)?
pub fn removal(file: &Path, share_id: &str) -> Option<RemovalRecord> {
    load_removals(file).into_iter().find(|r| r.share_id == share_id && !r.readmitted)
}

/// Joined the project again through a new link.
pub fn mark_readmitted(file: &Path, share_id: &str) {
    let _g = REMOVALS.lock();
    let mut all = load_removals(file);
    for r in all.iter_mut().filter(|r| r.share_id == share_id) {
        r.readmitted = true;
    }
    let _ = save_json(file.to_path_buf(), &all);
}

/// Delete a removed member's copy for good. A link (symlink or junction) in its place is removed
/// itself, never what it points to; links inside are not followed either.
pub fn delete_copy(target: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(target) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.file_type().is_symlink() => std::fs::remove_dir(target).or_else(|_| std::fs::remove_file(target)),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(target),
        Ok(_) => Ok(()),
    }
}

// ---------------------------------------------------------------------------------- activity

/// Edits by the same person to the same file within this window form one entry.
const GROUP_EDITS_MS: i64 = 2 * 60 * 1000;
const MAX_ENTRIES: usize = 10_000;

/// One line of the activity record. Each member records and signs its own operations (and
/// what it decided, e.g. admitting or removing someone); entries are shared with every member
/// allowed to see them and merged, and an entry can never be made in someone else's name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Endpoint id of the member who did it (and signed the entry).
    pub actor: String,
    /// Per actor, increasing.
    pub seq: u64,
    /// Unix milliseconds of the first operation.
    pub ts: i64,
    /// Unix milliseconds of the last operation merged into this entry (edits are grouped).
    pub until: i64,
    pub name: String,
    pub action: String,
    pub path: Option<String>,
    /// The member an action was about (admitted, removed, role changed).
    pub subject: Option<String>,
    pub subject_name: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignedEntry {
    pub entry: Entry,
    pub sig: Vec<u8>,
}

impl SignedEntry {
    fn sign(entry: Entry, sk: &SecretKey) -> SignedEntry {
        let sig = sk.sign(&postcard::to_allocvec(&entry).expect("entry serializes")).to_bytes().to_vec();
        SignedEntry { entry, sig }
    }

    pub fn verify(&self) -> bool {
        let Ok(pk) = self.entry.actor.parse::<PublicKey>() else { return false };
        let Ok(sig) = <[u8; 64]>::try_from(self.sig.as_slice()) else { return false };
        let Ok(bytes) = postcard::to_allocvec(&self.entry) else { return false };
        pk.verify(&bytes, &Signature::from_bytes(&sig)).is_ok()
    }
}

/// An operation to record.
#[derive(Default)]
pub struct Op<'a> {
    pub action: &'a str,
    pub path: Option<&'a str>,
    pub subject: Option<&'a str>,
    pub subject_name: Option<&'a str>,
    pub detail: Option<&'a str>,
}

#[derive(Default)]
pub struct ActivityLog {
    entries: BTreeMap<(String, u64), SignedEntry>,
    next_seq: u64,
    pub dirty: bool,
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl ActivityLog {
    pub fn load(dir: &Path, me: &str) -> ActivityLog {
        let v: Vec<SignedEntry> = load_json(dir.join("activity.json")).unwrap_or_default();
        let next_seq = v.iter().filter(|e| e.entry.actor == me).map(|e| e.entry.seq).max().map(|m| m + 1).unwrap_or(1);
        let entries = v.into_iter().map(|e| ((e.entry.actor.clone(), e.entry.seq), e)).collect();
        ActivityLog { entries, next_seq, dirty: false }
    }

    pub fn save(&mut self, dir: &Path) {
        if self.dirty && save_json(dir.join("activity.json"), &self.all()).is_ok() {
            self.dirty = false;
        }
    }

    /// Record and sign an operation of this computer's member.
    pub fn record(&mut self, sk: &SecretKey, name: &str, op: Op) -> SignedEntry {
        let me = sk.public().to_string();
        let now = now_ms();
        self.dirty = true;
        if op.action == "edited" {
            let found = self
                .entries
                .range((me.clone(), 0)..=(me.clone(), u64::MAX))
                .rev()
                .take(50)
                .find(|(_, e)| e.entry.action == "edited" && e.entry.path.as_deref() == op.path && now - e.entry.until < GROUP_EDITS_MS)
                .map(|(k, _)| k.clone());
            if let Some(k) = found {
                let mut e = self.entries[&k].entry.clone();
                // Strictly later, so other computers take this copy over the one they have.
                e.until = now.max(e.until + 1);
                let s = SignedEntry::sign(e, sk);
                self.entries.insert(k, s.clone());
                return s;
            }
        }
        let e = Entry {
            actor: me.clone(),
            seq: self.next_seq,
            ts: now,
            until: now,
            name: name.to_string(),
            action: op.action.to_string(),
            path: op.path.map(str::to_string),
            subject: op.subject.map(str::to_string),
            subject_name: op.subject_name.map(str::to_string),
            detail: op.detail.map(str::to_string),
        };
        self.next_seq += 1;
        let s = SignedEntry::sign(e, sk);
        self.entries.insert((me, s.entry.seq), s.clone());
        self.trim();
        s
    }

    /// Take in entries from other members. Returns those that were new or newer (to pass on).
    pub fn merge(&mut self, incoming: &[SignedEntry]) -> Vec<SignedEntry> {
        let mut out = Vec::new();
        for e in incoming {
            let k = (e.entry.actor.clone(), e.entry.seq);
            let newer = match self.entries.get(&k) {
                Some(cur) => e.entry.until > cur.entry.until,
                None => true,
            };
            if newer && e.verify() {
                self.entries.insert(k, e.clone());
                out.push(e.clone());
            }
        }
        if !out.is_empty() {
            self.dirty = true;
            self.trim();
        }
        out
    }

    fn trim(&mut self) {
        while self.entries.len() > MAX_ENTRIES {
            let oldest = self.entries.iter().min_by_key(|(_, e)| e.entry.ts).map(|(k, _)| k.clone()).expect("not empty");
            self.entries.remove(&oldest);
        }
    }

    /// Per actor: the highest sequence number and the latest time this log has.
    pub fn have(&self) -> Vec<(String, u64, i64)> {
        let mut m: BTreeMap<&str, (u64, i64)> = BTreeMap::new();
        for ((actor, seq), e) in &self.entries {
            let x = m.entry(actor).or_insert((0, i64::MIN));
            x.0 = x.0.max(*seq);
            x.1 = x.1.max(e.entry.until);
        }
        m.into_iter().map(|(a, (s, u))| (a.to_string(), s, u)).collect()
    }

    /// Entries a log with summary `have` lacks (or has an older copy of).
    pub fn missing_for(&self, have: &[(String, u64, i64)]) -> Vec<SignedEntry> {
        let theirs: HashMap<&str, (u64, i64)> = have.iter().map(|(a, s, u)| (a.as_str(), (*s, *u))).collect();
        self.all()
            .into_iter()
            .filter(|e| match theirs.get(e.entry.actor.as_str()) {
                Some((s, u)) => e.entry.seq > *s || e.entry.until > *u,
                None => true,
            })
            .collect()
    }

    /// Every entry, oldest first.
    pub fn all(&self) -> Vec<SignedEntry> {
        let mut v: Vec<SignedEntry> = self.entries.values().cloned().collect();
        v.sort_by_key(|e| (e.entry.ts, e.entry.actor.clone(), e.entry.seq));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_signed_grouped_and_merged() {
        let (a, b) = (SecretKey::generate(), SecretKey::generate());
        let mut la = ActivityLog::default();
        let e1 = la.record(&a, "Ann", Op { action: "edited", path: Some("main.tex"), ..Default::default() });
        let e2 = la.record(&a, "Ann", Op { action: "edited", path: Some("main.tex"), ..Default::default() });
        assert_eq!(e1.entry.seq, e2.entry.seq, "edits to one file within two minutes are one entry");
        la.record(&a, "Ann", Op { action: "added", path: Some("fig/a.png"), ..Default::default() });
        assert_eq!(la.all().len(), 2);

        let mut lb = ActivityLog::default();
        lb.record(&b, "Bo", Op { action: "online", ..Default::default() });
        assert_eq!(lb.merge(&la.all()).len(), 2);
        assert!(lb.merge(&la.all()).is_empty(), "nothing new the second time");
        assert_eq!(lb.all().len(), 3);
        assert!(lb.missing_for(&la.have()).iter().all(|e| e.entry.actor == b.public().to_string()));
        assert_eq!(la.missing_for(&lb.have()).len(), 0);
        la.record(&a, "Ann", Op { action: "edited", path: Some("main.tex"), ..Default::default() });
        assert_eq!(la.missing_for(&lb.have()).len(), 1, "a grouped edit with a later time is sent again");

        // An entry claiming to be Ann's but signed by Bo is refused; so is a tampered one.
        let mut forged = la.all()[0].clone();
        forged.entry.seq = 99;
        forged.sig = SignedEntry::sign(forged.entry.clone(), &b).sig;
        assert!(lb.merge(&[forged]).is_empty());
        let mut tampered = la.all()[1].clone();
        tampered.entry.path = Some("other.tex".into());
        tampered.entry.until += 1;
        assert!(lb.merge(&[tampered]).is_empty());
    }

    #[test]
    fn secrets_roundtrip() {
        let mut content = BTreeMap::new();
        content.insert(3, [4; 32]);
        let s = Secrets { endpoint: [1; 32], handshake: [2; 32], content, invites: Some(([5; 32], [6; 32])), join_invite: None };
        let back = Secrets::decode(&s.encode()).unwrap();
        assert_eq!(back.endpoint, s.endpoint);
        assert_eq!(back.content, s.content);
        assert_eq!(back.invites, s.invites);
        assert!(Secrets::decode("abcd").is_none());
    }
}
