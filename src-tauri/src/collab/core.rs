//! The shared project document (a Yjs-compatible CRDT) and its mirror in the project folder.
//!
//! Document layout:
//! * map `files`: project-relative path → `Y.Text` for text files, or the string
//!   `blake3:<hex>:<size>` for binary files (whose bytes travel separately, see `net.rs`);
//! * map `meta`: `mainFile`, `engine`, `bibTool` chosen by the host.
//!
//! The network-free logic lives here so it can be tested without connections: applying updates,
//! taking in changes made on disk, writing what changed back to disk, and reporting which files
//! changed and on whose behalf (the transaction origin).
//!
//! Files deleted on this computer while the project was closed are not deleted for everyone
//! automatically: the manifest (shared files that were on disk) tells them apart from files never
//! written here, and they are *held* until the user restores them or deletes them for everyone.
//! A read-only member's folder always mirrors the document: local changes to shared files are
//! undone.

use super::files::{self, Content};
use parking_lot::Mutex;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yrs::types::{EntryChange, Event, PathSegment};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{DeepObservable, Doc, GetString, Map, MapRef, Out, ReadTxn, StateVector, Text, TextPrelim, Transact, TransactionMut, Update};

/// Transaction origins (who made a change). Remote peers use `peer:<endpoint id>`.
pub const ORIGIN_LOCAL: &str = "local";
/// Changes read from this computer's disk.
pub const ORIGIN_DISK: &str = "disk";
/// The first import of a folder when sharing starts (not recorded as activity).
pub const ORIGIN_INIT: &str = "init";
/// The user decided to delete a file that was deleted here while the project was closed.
pub const ORIGIN_RESOLVE: &str = "resolve";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Edited,
    Removed,
}

#[derive(Debug, Clone)]
pub struct Change {
    pub origin: String,
    pub path: String,
    pub kind: ChangeKind,
}

/// What a document operation did.
#[derive(Default)]
pub struct Effects {
    /// The update produced by a local operation (to send to peers / the editor).
    pub update: Option<Vec<u8>>,
    pub changes: Vec<Change>,
    /// Binary files whose content this computer does not have yet: (hash, path).
    pub need_blobs: Vec<([u8; 32], String)>,
    /// The document changed (an update that was already known changes nothing).
    pub changed: bool,
}

/// A text file written because of collaborators (for local history).
#[derive(Debug, Clone)]
pub struct Written {
    pub path: String,
    pub old: Option<String>,
    pub new: String,
}

/// What `Core::flush_writes` did.
#[derive(Default)]
pub struct Flushed {
    pub written: Vec<Written>,
    /// Saves made on this computer that were merged into the document before writing
    /// (`ORIGIN_DISK` changes, to pass on like those the folder watcher reports).
    pub merged: Vec<Effects>,
}

pub struct Core {
    pub root: PathBuf,
    doc: Doc,
    files: MapRef,
    meta: MapRef,
    observed: Arc<Mutex<Vec<Change>>>,
    /// Hashes of what this process recently wrote per path, so the folder watcher's echo of our
    /// own writes is not taken in again (even when a newer version is already pending).
    recent: HashMap<String, Vec<(Instant, [u8; 32])>>,
    /// Per shared text file, the text this process last wrote to or read from disk: the common
    /// ancestor when the disk and the document both changed since (a 3-way merge keeps both).
    base: HashMap<String, String>,
    pending_writes: BTreeSet<String>,
    /// Deleted here while the project was closed; awaiting the user's decision.
    held: BTreeSet<String>,
    /// Shared files present on disk (saved as the manifest).
    on_disk: BTreeSet<String>,
    pub manifest_dirty: bool,
    /// Read-only member: the folder mirrors the document, local changes are not taken in.
    read_only: bool,
    /// Move files deleted by collaborators to the system trash instead of deleting them.
    pub use_trash: bool,
    /// The document changed since it was last persisted.
    pub dirty: bool,
}

impl Core {
    /// A document for `root`, restored from a saved state if there is one.
    pub fn new(root: &Path, saved: Option<&[u8]>) -> anyhow::Result<Core> {
        let doc = Doc::new();
        let files = doc.get_or_insert_map("files");
        let meta = doc.get_or_insert_map("meta");
        if let Some(bytes) = saved {
            let u = Update::decode_v1(bytes)?;
            doc.transact_mut_with(ORIGIN_INIT).apply_update(u)?;
        }
        let observed = Arc::new(Mutex::new(Vec::new()));
        let sink = observed.clone();
        files.observe_deep("velltex-collab", move |txn, events| {
            let origin = txn.origin().map(|o| String::from_utf8_lossy(o.as_ref()).to_string()).unwrap_or_default();
            let mut out = sink.lock();
            for ev in events.iter() {
                match ev {
                    Event::Text(t) => {
                        if let Some(PathSegment::Key(k)) = t.path().front() {
                            out.push(Change { origin: origin.clone(), path: k.to_string(), kind: ChangeKind::Edited });
                        }
                    }
                    Event::Map(m) if m.path().is_empty() => {
                        for (k, c) in m.keys(txn) {
                            let kind = match c {
                                EntryChange::Inserted(_) => ChangeKind::Added,
                                EntryChange::Updated(_, _) => ChangeKind::Edited,
                                EntryChange::Removed(_) => ChangeKind::Removed,
                            };
                            out.push(Change { origin: origin.clone(), path: k.to_string(), kind });
                        }
                    }
                    _ => {}
                }
            }
        });
        Ok(Core {
            root: root.to_path_buf(),
            doc,
            files,
            meta,
            observed,
            recent: HashMap::new(),
            base: HashMap::new(),
            pending_writes: BTreeSet::new(),
            held: BTreeSet::new(),
            on_disk: BTreeSet::new(),
            manifest_dirty: false,
            read_only: false,
            use_trash: true,
            dirty: false,
        })
    }

    // ------------------------------------------------------------------ document state

    pub fn state_vector(&self) -> Vec<u8> {
        self.doc.transact().state_vector().encode_v1()
    }

    /// Everything the holder of state vector `sv` is missing.
    pub fn diff(&self, sv: &[u8]) -> anyhow::Result<Vec<u8>> {
        let sv = StateVector::decode_v1(sv)?;
        Ok(self.doc.transact().encode_diff_v1(&sv))
    }

    pub fn full_state(&self) -> Vec<u8> {
        self.doc.transact().encode_state_as_update_v1(&StateVector::default())
    }

    pub fn file_paths(&self) -> Vec<String> {
        let txn = self.doc.transact();
        let mut v: Vec<String> = self.files.iter(&txn).map(|(k, _)| k.to_string()).collect();
        v.sort();
        v
    }

    pub fn text(&self, path: &str) -> Option<String> {
        let txn = self.doc.transact();
        match self.files.get(&txn, path) {
            Some(Out::YText(t)) => Some(t.get_string(&txn)),
            _ => None,
        }
    }

    pub fn meta(&self, key: &str) -> Option<String> {
        let txn = self.doc.transact();
        match self.meta.get(&txn, key) {
            Some(Out::Any(yrs::Any::String(s))) => Some(s.to_string()),
            _ => None,
        }
    }

    pub fn set_meta(&mut self, pairs: &[(&str, &str)]) -> Effects {
        let mut txn = self.doc.transact_mut_with(ORIGIN_LOCAL);
        for (k, v) in pairs {
            self.meta.insert(&mut txn, *k, *v);
        }
        let update = txn.encode_update_v1();
        drop(txn);
        self.dirty = true;
        self.finish(Some(update))
    }

    // ------------------------------------------------------------------ changes

    /// Apply an update received from a peer (`origin` = `peer:<id>`) or from the editor
    /// (`ORIGIN_LOCAL`), then mirror the affected files to disk.
    pub fn apply_update(&mut self, bytes: &[u8], origin: &str) -> anyhow::Result<Effects> {
        let u = Update::decode_v1(bytes)?;
        let changed = {
            let mut txn = self.doc.transact_mut_with(origin);
            txn.apply_update(u)?;
            txn.before_state() != txn.after_state() || !txn.delete_set().is_empty()
        };
        if changed {
            self.dirty = true;
        }
        let mut fx = self.finish(None);
        fx.changed = changed;
        Ok(fx)
    }

    /// Take in the whole folder (when sharing starts, `ORIGIN_INIT`; or after the project was
    /// closed, `ORIGIN_DISK` with the manifest saved then). Files the document has but the disk
    /// lacks are written / fetched, except those the manifest says were on disk: they were deleted
    /// while the project was closed and are held for the user to decide.
    pub fn import_folder(&mut self, origin: &str, manifest: Option<&BTreeSet<String>>) -> Effects {
        let on_disk = files::scan(&self.root);
        let mut fx = if self.read_only {
            Effects::default()
        } else {
            let mut txn = self.doc.transact_mut_with(origin);
            let read: Vec<(&String, Option<String>)> = on_disk.iter().map(|rel| (rel, self.ingest_in(&mut txn, rel))).collect();
            let update = txn.encode_update_v1();
            drop(txn);
            for (rel, disk) in read {
                self.note_read(rel, disk);
            }
            self.finish(Some(update))
        };
        let have: BTreeSet<&String> = on_disk.iter().collect();
        for path in self.file_paths() {
            if !files::is_shared_path(&path) {
                continue;
            }
            if have.contains(&path) {
                if self.read_only {
                    // Undo local changes made while the project was closed.
                    fx.need_blobs.extend(self.materialize(&path));
                }
                continue;
            }
            if !self.read_only && manifest.is_some_and(|m| m.contains(&path)) {
                self.held.insert(path);
                continue;
            }
            fx.need_blobs.extend(self.materialize(&path));
        }
        self.on_disk = on_disk.into_iter().filter(|p| !self.held.contains(p)).collect();
        self.manifest_dirty = true;
        self.dirty = true;
        fx
    }

    /// Make the disk match the document at `path` (schedule a text write, or report the binary
    /// content to fetch).
    fn materialize(&mut self, path: &str) -> Option<([u8; 32], String)> {
        match self.entry(path) {
            Some(Entry::Text) => {
                self.pending_writes.insert(path.to_string());
                None
            }
            Some(Entry::Binary(hash, _)) => {
                let have = files::resolve(&self.root, path)
                    .and_then(|p| std::fs::read(p).ok())
                    .is_some_and(|b| *blake3::hash(&b).as_bytes() == hash);
                (!have).then(|| (hash, path.to_string()))
            }
            None => None,
        }
    }

    /// Switch read-only mode (the member's role changed). Held files are restored: a read-only
    /// member cannot delete them for everyone.
    pub fn set_read_only(&mut self, on: bool) -> Effects {
        self.read_only = on;
        let mut fx = Effects::default();
        if on {
            for path in std::mem::take(&mut self.held) {
                fx.need_blobs.extend(self.materialize(&path));
            }
        }
        fx
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Files deleted here while the project was closed, awaiting a decision.
    pub fn held(&self) -> Vec<String> {
        self.held.iter().cloned().collect()
    }

    /// Shared files present on disk (to save as the manifest).
    pub fn manifest(&self) -> BTreeSet<String> {
        self.on_disk.clone()
    }

    /// The user's decision about a held file: restore it from the document, or delete it for
    /// everyone (`ORIGIN_RESOLVE`).
    pub fn resolve_deletion(&mut self, path: &str, restore: bool) -> anyhow::Result<Effects> {
        if !self.held.remove(path) {
            anyhow::bail!("{path} is not waiting for a decision");
        }
        if restore {
            let mut fx = Effects::default();
            fx.need_blobs.extend(self.materialize(path));
            return Ok(fx);
        }
        let mut txn = self.doc.transact_mut_with(ORIGIN_RESOLVE);
        self.files.remove(&mut txn, path);
        let update = txn.encode_update_v1();
        drop(txn);
        self.dirty = true;
        let mut fx = self.finish(Some(update));
        fx.changed = true;
        Ok(fx)
    }

    /// A file changed on this computer's disk (seen by the folder watcher).
    pub fn ingest_path(&mut self, rel: &str) -> Effects {
        if !files::is_shared_path(rel) {
            return Effects::default();
        }
        if let Some(p) = files::resolve(&self.root, rel) {
            if let Ok(bytes) = std::fs::read(&p) {
                let h = *blake3::hash(&bytes).as_bytes();
                if self.recently_wrote(rel, &h) {
                    return Effects::default();
                }
            }
        }
        if self.read_only {
            let mut fx = Effects::default();
            fx.need_blobs.extend(self.materialize(rel));
            return fx;
        }
        let mut txn = self.doc.transact_mut_with(ORIGIN_DISK);
        let disk = self.ingest_in(&mut txn, rel);
        let update = txn.encode_update_v1();
        drop(txn);
        self.note_read(rel, disk);
        let fx = self.finish(Some(update));
        if !fx.changes.is_empty() {
            self.dirty = true;
        }
        fx
    }

    /// Take the disk's version of `rel` into the document. Returns the text read, if it is a text
    /// file (pass it to `note_read` once the transaction is done).
    fn ingest_in(&self, txn: &mut TransactionMut, rel: &str) -> Option<String> {
        let path = files::resolve(&self.root, rel)?;
        match files::read(&path) {
            None => {
                // A held file stays in the document until the user decides.
                if !path.exists() && !self.held.contains(rel) && self.files.get(txn, rel).is_some() {
                    self.files.remove(txn, rel);
                }
                None
            }
            Some(Content::Text(new)) => {
                match self.files.get(txn, rel) {
                    Some(Out::YText(t)) => {
                        let cur = t.get_string(txn);
                        match self.base.get(rel) {
                            // The document changed too since the disk was last read or written
                            // (a collaborator's edit not written yet): only the disk's own
                            // changes are taken in, so neither edit is lost.
                            Some(base) if *base != cur => apply_disk_changes(txn, &t, base, &new, &cur),
                            _ => apply_text_diff(txn, &t, &cur, &new),
                        }
                    }
                    _ => {
                        self.files.insert(txn, rel, TextPrelim::new(new.clone()));
                    }
                }
                Some(new)
            }
            Some(Content::Binary { hash, size }) => {
                let r = files::blob_ref(&hash, size);
                let same = matches!(self.files.get(txn, rel), Some(Out::Any(yrs::Any::String(s))) if *s == *r);
                if !same {
                    self.files.insert(txn, rel, r);
                }
                None
            }
        }
    }

    /// After `ingest_in`: remember what the disk held, and write the document back if the merge
    /// left it different (it carries a collaborator's edit too).
    fn note_read(&mut self, rel: &str, disk: Option<String>) {
        let Some(disk) = disk else {
            self.base.remove(rel);
            return;
        };
        if self.text(rel).is_some_and(|t| t != disk) {
            self.pending_writes.insert(rel.to_string());
        }
        self.base.insert(rel.to_string(), disk);
    }

    /// Collect the changes the observer saw and carry them out on disk.
    fn finish(&mut self, update: Option<Vec<u8>>) -> Effects {
        let changes: Vec<Change> = std::mem::take(&mut *self.observed.lock());
        let update = update.filter(|u| !is_empty_update(u));
        let mut fx = Effects { changed: update.is_some(), update, changes: Vec::new(), need_blobs: Vec::new() };
        for c in changes {
            if !files::is_shared_path(&c.path) {
                // A path no VellTeX would share (e.g. from a modified client): never touch the disk.
                continue;
            }
            let from_disk = c.origin == ORIGIN_DISK || c.origin == ORIGIN_INIT || c.origin == ORIGIN_RESOLVE;
            if from_disk {
                let exists = files::resolve(&self.root, &c.path).is_some_and(|p| p.exists());
                if exists != self.on_disk.contains(&c.path) {
                    self.manifest_dirty = true;
                    if exists {
                        self.on_disk.insert(c.path.clone());
                    } else {
                        self.on_disk.remove(&c.path);
                    }
                }
            } else if self.held.contains(&c.path) {
                // Not written until the user decides; gone for everyone means nothing to decide.
                if self.entry(&c.path).is_none() {
                    self.held.remove(&c.path);
                }
            } else {
                match self.entry(&c.path) {
                    Some(Entry::Text) => {
                        self.pending_writes.insert(c.path.clone());
                    }
                    Some(Entry::Binary(hash, _)) => {
                        self.base.remove(&c.path);
                        let have = files::resolve(&self.root, &c.path)
                            .and_then(|p| std::fs::read(p).ok())
                            .is_some_and(|b| *blake3::hash(&b).as_bytes() == hash);
                        if !have {
                            fx.need_blobs.push((hash, c.path.clone()));
                        }
                    }
                    None => {
                        self.pending_writes.remove(&c.path);
                        self.base.remove(&c.path);
                        if let Some(p) = files::resolve(&self.root, &c.path) {
                            files::remove(&p, self.use_trash);
                        }
                        if self.on_disk.remove(&c.path) {
                            self.manifest_dirty = true;
                        }
                    }
                }
            }
            // One change per path and origin is enough for the caller.
            if !fx.changes.iter().any(|x| x.path == c.path && x.origin == c.origin && x.kind == c.kind) {
                fx.changes.push(c);
            }
        }
        fx
    }

    fn entry(&self, path: &str) -> Option<Entry> {
        let txn = self.doc.transact();
        match self.files.get(&txn, path)? {
            Out::YText(_) => Some(Entry::Text),
            Out::Any(yrs::Any::String(s)) => files::parse_blob_ref(&s).map(|(h, n)| Entry::Binary(h, n)),
            _ => None,
        }
    }

    // ------------------------------------------------------------------ disk

    pub fn has_pending_writes(&self) -> bool {
        !self.pending_writes.is_empty()
    }

    /// Write text files changed by collaborators (or the editor) to disk. A file saved on this
    /// computer since it was last read or written (by another program, before the folder watcher
    /// took the save in) is not overwritten: the save is merged into the document first, and that
    /// change is returned in `merged` to pass on like any change read from disk.
    pub fn flush_writes(&mut self) -> Flushed {
        let pending = std::mem::take(&mut self.pending_writes);
        let mut out = Flushed::default();
        for rel in pending {
            if self.held.contains(&rel) {
                continue;
            }
            let Some(path) = files::resolve(&self.root, &rel) else { continue };
            let old = std::fs::read(&path).ok();
            if !self.read_only
                && old.as_deref().is_some_and(|b| self.base.get(&rel).is_some_and(|base| base.as_bytes() != b))
            {
                // `ingest_path` ignores the disk if it holds one of our own recent writes.
                let fx = self.ingest_path(&rel);
                if fx.changed || !fx.changes.is_empty() {
                    out.merged.push(fx);
                }
            }
            let Some(text) = self.text(&rel) else { continue };
            if old.as_deref() == Some(text.as_bytes()) {
                if self.on_disk.insert(rel.clone()) {
                    self.manifest_dirty = true;
                }
                self.base.insert(rel.clone(), text);
                continue;
            }
            let h = *blake3::hash(text.as_bytes()).as_bytes();
            self.note_write(&rel, h);
            if crate::util::write_atomic(&path, text.as_bytes()).is_ok() {
                if self.on_disk.insert(rel.clone()) {
                    self.manifest_dirty = true;
                }
                self.pending_writes.remove(&rel);
                self.base.insert(rel.clone(), text.clone());
                out.written.push(Written { path: rel, old: old.and_then(|b| String::from_utf8(b).ok()), new: text });
            }
        }
        out
    }

    /// Content of a binary file this computer has, for a peer that asks for it by hash.
    pub fn blob(&self, hash: &[u8; 32]) -> Option<Vec<u8>> {
        for path in self.paths_with_blob(hash) {
            if let Some(bytes) = files::resolve(&self.root, &path).and_then(|p| std::fs::read(p).ok()) {
                if blake3::hash(&bytes).as_bytes() == hash {
                    return Some(bytes);
                }
            }
        }
        None
    }

    /// Store a binary file received from a peer at every path that refers to it (after checking
    /// its hash). Returns the paths written.
    pub fn store_blob(&mut self, hash: &[u8; 32], data: &[u8]) -> Vec<String> {
        if blake3::hash(data).as_bytes() != hash {
            return Vec::new();
        }
        let mut written = Vec::new();
        for rel in self.paths_with_blob(hash) {
            if self.held.contains(&rel) {
                continue;
            }
            let Some(path) = files::resolve(&self.root, &rel) else { continue };
            if std::fs::read(&path).is_ok_and(|b| b == data) {
                continue;
            }
            self.note_write(&rel, *hash);
            if crate::util::write_atomic(&path, data).is_ok() {
                if self.on_disk.insert(rel.clone()) {
                    self.manifest_dirty = true;
                }
                written.push(rel);
            }
        }
        written
    }

    /// The binary file recorded at `path`: (hash, size).
    pub fn blob_ref(&self, path: &str) -> Option<([u8; 32], u64)> {
        match self.entry(path) {
            Some(Entry::Binary(h, n)) => Some((h, n)),
            _ => None,
        }
    }

    /// Is binary content `hash` still wanted at `path`?
    pub fn wants_blob(&self, hash: &[u8; 32], path: &str) -> bool {
        !self.held.contains(path) && matches!(self.entry(path), Some(Entry::Binary(h, _)) if &h == hash)
    }

    /// Binary files the document refers to that this computer lacks (e.g. after a restart).
    pub fn missing_blobs(&self) -> Vec<([u8; 32], String)> {
        let mut out = Vec::new();
        for p in self.file_paths() {
            if self.held.contains(&p) || !files::is_shared_path(&p) {
                continue;
            }
            if let Some(Entry::Binary(h, _)) = self.entry(&p) {
                let have = files::resolve(&self.root, &p).and_then(|a| std::fs::read(a).ok()).is_some_and(|b| *blake3::hash(&b).as_bytes() == h);
                if !have {
                    out.push((h, p));
                }
            }
        }
        out
    }

    fn paths_with_blob(&self, hash: &[u8; 32]) -> Vec<String> {
        let txn = self.doc.transact();
        self.files
            .iter(&txn)
            .filter_map(|(k, v)| match v {
                Out::Any(yrs::Any::String(s)) => files::parse_blob_ref(&s).filter(|(h, _)| h == hash).map(|_| k.to_string()),
                _ => None,
            })
            .collect()
    }

    fn note_write(&mut self, rel: &str, hash: [u8; 32]) {
        let now = Instant::now();
        let v = self.recent.entry(rel.to_string()).or_default();
        v.retain(|(t, _)| now.duration_since(*t) < Duration::from_secs(30));
        v.push((now, hash));
        if v.len() > 32 {
            v.remove(0);
        }
    }

    fn recently_wrote(&self, rel: &str, hash: &[u8; 32]) -> bool {
        self.recent.get(rel).is_some_and(|v| v.iter().any(|(t, h)| h == hash && t.elapsed() < Duration::from_secs(30)))
    }
}

enum Entry {
    Text,
    Binary([u8; 32], u64),
}

/// An update that changes nothing (no structs, empty delete set) encodes to two zero bytes.
fn is_empty_update(u: &[u8]) -> bool {
    u == [0, 0]
}

/// Turn `old` into `new` with the smallest character edits (so concurrent edits elsewhere in the
/// file merge instead of being overwritten).
fn apply_text_diff(txn: &mut TransactionMut, text: &yrs::TextRef, old: &str, new: &str) {
    if old == new {
        return;
    }
    let diff = similar::TextDiff::configure().timeout(Duration::from_millis(300)).diff_chars(old, new);
    // Byte offset of every char boundary of `old` (yrs indexes text by UTF-8 bytes by default).
    let mut bounds: Vec<u32> = old.char_indices().map(|(i, _)| i as u32).collect();
    bounds.push(old.len() as u32);
    let new_chars: Vec<char> = new.chars().collect();
    // Apply from the end so earlier offsets in `old` stay valid.
    for op in diff.ops().iter().rev() {
        match *op {
            similar::DiffOp::Equal { .. } => {}
            similar::DiffOp::Delete { old_index, old_len, .. } => {
                let (a, b) = (bounds[old_index], bounds[old_index + old_len]);
                text.remove_range(txn, a, b - a);
            }
            similar::DiffOp::Insert { old_index, new_index, new_len } => {
                let s: String = new_chars[new_index..new_index + new_len].iter().collect();
                text.insert(txn, bounds[old_index], &s);
            }
            similar::DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                let (a, b) = (bounds[old_index], bounds[old_index + old_len]);
                text.remove_range(txn, a, b - a);
                let s: String = new_chars[new_index..new_index + new_len].iter().collect();
                text.insert(txn, a, &s);
            }
        }
    }
}

/// 3-way merge: apply the edits that turned `base` into `disk` to `text`, whose content `cur`
/// also changed since `base` (a collaborator's edit). Both survive, as if they had been made
/// concurrently: characters `disk` deleted are deleted where `cur` still has them, and text
/// `disk` inserted goes after the nearest preceding character of `base` that `cur` kept.
fn apply_disk_changes(txn: &mut TransactionMut, text: &yrs::TextRef, base: &str, disk: &str, cur: &str) {
    if base == disk {
        return;
    }
    enum Edit {
        /// (char position in `cur`, text)
        Insert(usize, String),
        /// (char position in `cur`, char count)
        Delete(usize, usize),
    }
    /// Delete the characters of `base[from..from + len]` that `cur` still has, as runs.
    fn delete(at: &[Option<usize>], from: usize, len: usize, edits: &mut Vec<Edit>) {
        let mut run: Option<(usize, usize)> = None;
        for j in at[from..from + len].iter().flatten().copied() {
            match run {
                Some((s, n)) if s + n == j => run = Some((s, n + 1)),
                _ => {
                    if let Some((s, n)) = run {
                        edits.push(Edit::Delete(s, n));
                    }
                    run = Some((j, 1));
                }
            }
        }
        if let Some((s, n)) = run {
            edits.push(Edit::Delete(s, n));
        }
    }
    let timeout = Duration::from_millis(300);
    // Where each character of `base` is in `cur` (None: deleted there).
    let mut at: Vec<Option<usize>> = vec![None; base.chars().count()];
    for op in similar::TextDiff::configure().timeout(timeout).diff_chars(base, cur).ops() {
        if let similar::DiffOp::Equal { old_index, new_index, len } = *op {
            for k in 0..len {
                at[old_index + k] = Some(new_index + k);
            }
        }
    }
    // Where text inserted before character `i` of `base` goes in `cur`.
    let mut gap = Vec::with_capacity(at.len() + 1);
    gap.push(0);
    for (i, a) in at.iter().enumerate() {
        gap.push(a.map_or(gap[i], |j| j + 1));
    }
    let disk_chars: Vec<char> = disk.chars().collect();
    let chunk = |from: usize, len: usize| -> String { disk_chars[from..from + len].iter().collect() };
    // In increasing order of position in `cur` (an insertion before a deletion at the same spot).
    let mut edits = Vec::new();
    for op in similar::TextDiff::configure().timeout(timeout).diff_chars(base, disk).ops() {
        match *op {
            similar::DiffOp::Equal { .. } => {}
            similar::DiffOp::Delete { old_index, old_len, .. } => delete(&at, old_index, old_len, &mut edits),
            similar::DiffOp::Insert { old_index, new_index, new_len } => edits.push(Edit::Insert(gap[old_index], chunk(new_index, new_len))),
            similar::DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                edits.push(Edit::Insert(gap[old_index], chunk(new_index, new_len)));
                delete(&at, old_index, old_len, &mut edits);
            }
        }
    }
    // Byte offset of every char boundary of `cur`; apply from the end so they stay valid.
    let mut bounds: Vec<u32> = cur.char_indices().map(|(i, _)| i as u32).collect();
    bounds.push(cur.len() as u32);
    for e in edits.iter().rev() {
        match *e {
            Edit::Insert(p, ref s) => text.insert(txn, bounds[p], s),
            Edit::Delete(p, n) => text.remove_range(txn, bounds[p], bounds[p + n] - bounds[p]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vt-collab-core-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn text_diff_keeps_concurrent_edits() {
        let a = Doc::new();
        let ta = a.get_or_insert_text("t");
        ta.insert(&mut a.transact_mut(), 0, "αβγ hello world");
        let b = Doc::new();
        let tb = b.get_or_insert_text("t");
        let base = a.transact().encode_state_as_update_v1(&StateVector::default());
        b.transact_mut().apply_update(Update::decode_v1(&base).unwrap()).unwrap();
        // A rewrites via diff (as when a file changes on disk), B types elsewhere concurrently.
        {
            let mut txn = a.transact_mut();
            apply_text_diff(&mut txn, &ta, "αβγ hello world", "αβγ hello brave world!");
        }
        tb.insert(&mut b.transact_mut(), 0, ">> ");
        let ua = a.transact().encode_state_as_update_v1(&StateVector::default());
        let ub = b.transact().encode_state_as_update_v1(&StateVector::default());
        a.transact_mut().apply_update(Update::decode_v1(&ub).unwrap()).unwrap();
        b.transact_mut().apply_update(Update::decode_v1(&ua).unwrap()).unwrap();
        let sa = ta.get_string(&a.transact());
        assert_eq!(sa, ">> αβγ hello brave world!");
        assert_eq!(sa, tb.get_string(&b.transact()));
    }

    #[test]
    fn two_folders_converge_through_updates() {
        let (ra, rb) = (tmp("a"), tmp("b"));
        std::fs::write(ra.join("main.tex"), "\\documentclass{article}\n").unwrap();
        std::fs::create_dir_all(ra.join("fig")).unwrap();
        std::fs::write(ra.join("fig/plot.png"), [0x89, b'P', b'N', b'G', 0, 1, 2, 3]).unwrap();
        let mut a = Core::new(&ra, None).unwrap();
        a.use_trash = false;
        let fx = a.import_folder(ORIGIN_INIT, None);
        assert_eq!(fx.changes.len(), 2);
        assert!(fx.need_blobs.is_empty());

        let mut b = Core::new(&rb, None).unwrap();
        b.use_trash = false;
        let fx = b.apply_update(&a.diff(&b.state_vector()).unwrap(), "peer:a").unwrap();
        assert_eq!(fx.need_blobs.len(), 1);
        let w = b.flush_writes().written;
        assert_eq!(w.len(), 1);
        assert_eq!((w[0].path.as_str(), w[0].old.as_deref()), ("main.tex", None));
        assert_eq!(std::fs::read_to_string(rb.join("main.tex")).unwrap(), "\\documentclass{article}\n");
        let (hash, _) = fx.need_blobs[0].clone();
        let data = a.blob(&hash).unwrap();
        assert_eq!(b.store_blob(&hash, &data), vec!["fig/plot.png".to_string()]);
        assert_eq!(b.store_blob(&hash, b"tampered"), Vec::<String>::new());

        // B edits on disk; the watcher's echo of B's own write is ignored.
        assert!(b.ingest_path("main.tex").changes.is_empty());
        std::fs::write(rb.join("main.tex"), "\\documentclass{article}\n% from B\n").unwrap();
        let fx = b.ingest_path("main.tex");
        assert_eq!(fx.changes.len(), 1);
        assert_eq!(fx.changes[0].kind, ChangeKind::Edited);
        let fx = a.apply_update(fx.update.as_ref().unwrap(), "peer:b").unwrap();
        assert_eq!(fx.changes[0].origin, "peer:b");
        let w = a.flush_writes().written;
        assert_eq!(w[0].old.as_deref(), Some("\\documentclass{article}\n"), "the old text is kept for local history");
        assert_eq!(std::fs::read_to_string(ra.join("main.tex")).unwrap(), "\\documentclass{article}\n% from B\n");

        // B deletes the figure; A's copy goes away too.
        std::fs::remove_file(rb.join("fig/plot.png")).unwrap();
        let fx = b.ingest_path("fig/plot.png");
        assert_eq!(fx.changes[0].kind, ChangeKind::Removed);
        let fx = a.apply_update(fx.update.as_ref().unwrap(), "peer:b").unwrap();
        assert_eq!(fx.changes[0].kind, ChangeKind::Removed);
        assert!(!ra.join("fig/plot.png").exists());

        // A path no VellTeX shares is never written, even if a peer puts it in the document.
        let evil = Doc::new();
        let m = evil.get_or_insert_map("files");
        {
            let mut txn = evil.transact_mut();
            m.insert(&mut txn, "../escape.tex", TextPrelim::new("x"));
            m.insert(&mut txn, ".velltex/project.json", TextPrelim::new("{\"shellEscape\":true}"));
        }
        let u = evil.transact().encode_state_as_update_v1(&StateVector::default());
        let fx = a.apply_update(&u, "peer:evil").unwrap();
        assert!(fx.changes.is_empty());
        a.flush_writes();
        assert!(!ra.parent().unwrap().join("escape.tex").exists());
        assert!(!ra.join(".velltex/project.json").exists());

        let _ = std::fs::remove_dir_all(&ra);
        let _ = std::fs::remove_dir_all(&rb);
    }

    #[test]
    fn disk_save_racing_a_remote_edit_keeps_both() {
        let (ra, rb) = (tmp("race-a"), tmp("race-b"));
        let base = "\\begin{document}\nHello.\n\\end{document}\n";
        std::fs::write(ra.join("main.tex"), base).unwrap();
        let mut a = Core::new(&ra, None).unwrap();
        a.import_folder(ORIGIN_INIT, None);
        let mut b = Core::new(&rb, None).unwrap();
        b.apply_update(&a.full_state(), "peer:a").unwrap();
        b.flush_writes();

        // B's edit R reaches A (its write to disk is pending) ...
        let with_r = "\\begin{document}\nHello.\nRemote line.\n\\end{document}\n";
        std::fs::write(rb.join("main.tex"), with_r).unwrap();
        let r = b.ingest_path("main.tex").update.unwrap();
        a.apply_update(&r, "peer:b").unwrap();
        // ... just as another program saves A's file with a local edit L, before the folder
        // watcher takes it in.
        let with_l = "% local\n\\begin{document}\nHello, world.\n\\end{document}\n";
        std::fs::write(ra.join("main.tex"), with_l).unwrap();
        let both = "% local\n\\begin{document}\nHello, world.\nRemote line.\n\\end{document}\n";
        let f = a.flush_writes();
        assert_eq!(f.merged.len(), 1, "the save is merged instead of overwritten");
        assert!(f.merged[0].changes.iter().any(|c| c.origin == ORIGIN_DISK && c.kind == ChangeKind::Edited));
        assert_eq!(f.written[0].old.as_deref(), Some(with_l), "local history gets the save");
        assert_eq!(a.text("main.tex").unwrap(), both);
        assert_eq!(std::fs::read_to_string(ra.join("main.tex")).unwrap(), both);
        // The watcher's later look at the file is the echo of A's own write.
        assert!(a.ingest_path("main.tex").update.is_none());
        // L reaches B as an ordinary change from A's disk.
        b.apply_update(f.merged[0].update.as_ref().unwrap(), "peer:a").unwrap();
        b.flush_writes();
        assert_eq!(std::fs::read_to_string(rb.join("main.tex")).unwrap(), both);

        // The other order: the watcher takes a save in while a remote edit is still pending.
        // Only the save's own changes are taken in, the remote edit is not undone.
        std::fs::write(rb.join("main.tex"), format!("{both}% R2\n")).unwrap();
        let r2 = b.ingest_path("main.tex").update.unwrap();
        a.apply_update(&r2, "peer:b").unwrap();
        std::fs::write(ra.join("main.tex"), both.replace("% local", "% local, edited")).unwrap();
        let fx = a.ingest_path("main.tex");
        let all = "% local, edited\n\\begin{document}\nHello, world.\nRemote line.\n\\end{document}\n% R2\n";
        assert_eq!(a.text("main.tex").unwrap(), all);
        b.apply_update(fx.update.as_ref().unwrap(), "peer:a").unwrap();
        assert_eq!(b.text("main.tex").unwrap(), all);
        assert!(a.flush_writes().merged.is_empty());
        assert_eq!(std::fs::read_to_string(ra.join("main.tex")).unwrap(), all);

        let _ = std::fs::remove_dir_all(&ra);
        let _ = std::fs::remove_dir_all(&rb);
    }

    #[test]
    fn three_way_merge_of_disk_changes() {
        let merge = |base: &str, disk: &str, cur: &str| {
            let d = Doc::new();
            let t = d.get_or_insert_text("t");
            t.insert(&mut d.transact_mut(), 0, cur);
            apply_disk_changes(&mut d.transact_mut(), &t, base, disk, cur);
            let txn = d.transact();
            t.get_string(&txn)
        };
        // Edits in different places.
        assert_eq!(merge("abc def ghi", "abc DEF ghi", "αβ abc def ghi!"), "αβ abc DEF ghi!");
        // Both delete the same text.
        assert_eq!(merge("one two three", "one three", "one three!"), "one three!");
        // Both insert at the same spot: both insertions stay.
        assert_eq!(merge("ab", "aXb", "aYb"), "aXYb");
        // No change on disk, or no other change in the document.
        assert_eq!(merge("same", "same", "same + more"), "same + more");
        assert_eq!(merge("x\ny\n", "x\nz\n", "x\ny\n"), "x\nz\n");
    }

    #[test]
    fn files_deleted_while_closed_wait_for_a_decision() {
        let (ra, rb) = (tmp("held-a"), tmp("held-b"));
        for f in ["main.tex", "keep.tex", "drop.tex"] {
            std::fs::write(ra.join(f), format!("{f}\n")).unwrap();
        }
        let mut a = Core::new(&ra, None).unwrap();
        a.use_trash = false;
        a.import_folder(ORIGIN_INIT, None);
        let mut b = Core::new(&rb, None).unwrap();
        b.use_trash = false;
        b.apply_update(&a.full_state(), "peer:a").unwrap();
        b.flush_writes();

        // A closes the project (saving the document and the manifest), then deletes two files
        // and adds one while it is closed.
        let saved = a.full_state();
        let manifest = a.manifest();
        assert_eq!(manifest.len(), 3);
        drop(a);
        std::fs::remove_file(ra.join("keep.tex")).unwrap();
        std::fs::remove_file(ra.join("drop.tex")).unwrap();
        std::fs::write(ra.join("new.tex"), "new\n").unwrap();
        let mut a = Core::new(&ra, Some(&saved)).unwrap();
        a.use_trash = false;
        let fx = a.import_folder(ORIGIN_DISK, Some(&manifest));
        assert_eq!(a.held(), vec!["drop.tex".to_string(), "keep.tex".to_string()]);
        assert!(fx.changes.iter().any(|c| c.path == "new.tex" && c.kind == ChangeKind::Added));
        assert!(fx.changes.iter().all(|c| c.kind != ChangeKind::Removed), "nothing is deleted for everyone yet");
        // A collaborator's edit to a held file is not written while it is held.
        std::fs::write(rb.join("keep.tex"), "keep.tex\nedited by B\n").unwrap();
        let fx_b = b.ingest_path("keep.tex");
        a.apply_update(fx_b.update.as_ref().unwrap(), "peer:b").unwrap();
        assert!(a.flush_writes().written.is_empty());
        assert!(!ra.join("keep.tex").exists());
        // The watcher noticing the missing file does not delete it for everyone either.
        assert!(a.ingest_path("keep.tex").update.is_none());

        // Restore one (with B's edit), delete the other for everyone.
        a.resolve_deletion("keep.tex", true).unwrap();
        assert_eq!(a.flush_writes().written[0].path, "keep.tex");
        assert_eq!(std::fs::read_to_string(ra.join("keep.tex")).unwrap(), "keep.tex\nedited by B\n");
        let fx = a.resolve_deletion("drop.tex", false).unwrap();
        assert!(fx.changes.iter().any(|c| c.path == "drop.tex" && c.kind == ChangeKind::Removed && c.origin == ORIGIN_RESOLVE));
        b.apply_update(fx.update.as_ref().unwrap(), "peer:a").unwrap();
        assert!(!rb.join("drop.tex").exists());
        assert!(a.held().is_empty());
        assert!(a.resolve_deletion("drop.tex", true).is_err());

        let _ = std::fs::remove_dir_all(&ra);
        let _ = std::fs::remove_dir_all(&rb);
    }

    #[test]
    fn read_only_folder_mirrors_the_document() {
        let (ra, rv) = (tmp("ro-a"), tmp("ro-v"));
        std::fs::write(ra.join("main.tex"), "text\n").unwrap();
        let mut a = Core::new(&ra, None).unwrap();
        a.import_folder(ORIGIN_INIT, None);
        let mut v = Core::new(&rv, None).unwrap();
        v.use_trash = false;
        v.set_read_only(true);
        v.apply_update(&a.full_state(), "peer:a").unwrap();
        v.flush_writes();
        // Local edits and deletions are undone; local-only files are left alone.
        std::fs::write(rv.join("main.tex"), "changed locally\n").unwrap();
        std::fs::write(rv.join("mine.tex"), "private\n").unwrap();
        assert!(v.ingest_path("main.tex").update.is_none());
        assert!(v.ingest_path("mine.tex").update.is_none());
        v.flush_writes();
        assert_eq!(std::fs::read_to_string(rv.join("main.tex")).unwrap(), "text\n");
        assert!(rv.join("mine.tex").exists());
        assert_eq!(v.file_paths(), vec!["main.tex".to_string()]);
        // After a restart too.
        let (saved, manifest) = (v.full_state(), v.manifest());
        drop(v);
        std::fs::remove_file(rv.join("main.tex")).unwrap();
        let mut v = Core::new(&rv, Some(&saved)).unwrap();
        v.set_read_only(true);
        v.import_folder(ORIGIN_DISK, Some(&manifest));
        assert!(v.held().is_empty(), "a read-only member cannot delete for everyone");
        v.flush_writes();
        assert_eq!(std::fs::read_to_string(rv.join("main.tex")).unwrap(), "text\n");

        let _ = std::fs::remove_dir_all(&ra);
        let _ = std::fs::remove_dir_all(&rv);
    }
}
