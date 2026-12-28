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
use std::collections::{BTreeSet, HashMap, HashSet};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// Files on this computer not shared because the document has the same name in another
    /// spelling (letter case or Unicode form): (file, the shared name). Reported once per file.
    pub not_shared: Vec<(String, String)>,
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
    /// The document's file names by `files::fold`: names that are one file on Windows and macOS.
    names: HashMap<String, BTreeSet<String>>,
    /// Files already reported as not shared (`Effects::not_shared`).
    refused: BTreeSet<String>,
    /// Where the file system tells spellings apart (Linux): files a collaborator renamed by
    /// letter case or accents only, new name -> the old one, on disk until written.
    renames: HashMap<String, String>,
}

/// What `Core::ingest_in` read.
#[derive(Default)]
struct Ingested {
    /// The document's name for the file and the text read (for `note_read`).
    read: Option<(String, String)>,
    /// Not shared: (file, the shared name it is another spelling of).
    refused: Option<(String, String)>,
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
        let mut names: HashMap<String, BTreeSet<String>> = HashMap::new();
        for (k, _) in files.iter(&doc.transact()) {
            names.entry(super::files::fold(k)).or_default().insert(k.to_string());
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
            names,
            refused: BTreeSet::new(),
            renames: HashMap::new(),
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
        // What was on disk before (a collaborator may have renamed one of them meanwhile).
        if let Some(m) = manifest {
            self.on_disk = m.clone();
        }
        // Names that are one file on Windows and macOS but two here: one of them is taken in
        // (the shared one, if either is).
        let mut groups: HashMap<String, Vec<&String>> = HashMap::new();
        for rel in &on_disk {
            groups.entry(files::fold(rel)).or_default().push(rel);
        }
        let mut refused: Vec<(String, String)> = Vec::new();
        let mut take: Vec<&String> = Vec::new();
        for group in groups.values() {
            // The shared spelling, else the one that was shared before, else any.
            let keep = group
                .iter()
                .find(|r| self.names.get(&files::fold(r)).and_then(|s| s.first()) == Some(**r))
                .or_else(|| group.iter().find(|r| self.on_disk.contains(**r)))
                .unwrap_or(&group[0]);
            take.push(keep);
            refused.extend(group.iter().filter(|r| *r != keep).map(|r| (r.to_string(), keep.to_string())));
        }
        take.sort();
        let mut fx = if self.read_only {
            Effects::default()
        } else {
            let mut txn = self.doc.transact_mut_with(origin);
            let read: Vec<(&String, Ingested)> = take.iter().map(|rel| (*rel, self.ingest_in(&mut txn, rel))).collect();
            let update = txn.encode_update_v1();
            drop(txn);
            for (rel, got) in read {
                refused.extend(got.refused);
                match got.read {
                    Some((key, text)) => self.note_read(&key, Some(text)),
                    None => self.note_read(rel, None),
                }
            }
            self.finish(Some(update))
        };
        for (file, other) in refused.iter().cloned() {
            if self.refused.insert(file.clone()) {
                fx.not_shared.push((file, other));
            }
        }
        let have: BTreeSet<&String> = on_disk.iter().collect();
        for path in self.file_paths() {
            if !files::is_shared_path(&path) || !self.shown(&path) {
                continue;
            }
            if !have.contains(&path) {
                // Here under another spelling (a collaborator changed the letter case): it gets
                // the document's spelling when written. Where the file system tells spellings
                // apart, that is the file that was shared under the old one.
                let old = groups.get(&files::fold(&path)).and_then(|g| {
                    g.iter().find(|n| manifest.is_some_and(|m| m.contains(**n)) && self.files.get(&self.doc.transact(), n.as_str()).is_none())
                });
                if let Some(old) = old {
                    if files::disk_spelling(&self.root, &path).is_none() {
                        self.renames.insert(path.clone(), old.to_string());
                    }
                }
                if old.is_some() || files::disk_spelling(&self.root, &path).is_some() {
                    fx.need_blobs.extend(self.materialize(&path));
                    continue;
                }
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
        let not_shared: BTreeSet<&String> = refused.iter().map(|(f, _)| f).collect();
        self.on_disk = on_disk.iter().filter(|p| !self.held.contains(*p) && !not_shared.contains(p)).cloned().collect();
        self.manifest_dirty = true;
        self.dirty = true;
        fx
    }

    /// Make the disk match the document at `path` (schedule a text write, or report the binary
    /// content to fetch).
    fn materialize(&mut self, path: &str) -> Option<([u8; 32], String)> {
        if !self.shown(path) {
            return None;
        }
        match self.entry(path) {
            Some(Entry::Text) => {
                self.pending_writes.insert(path.to_string());
                None
            }
            Some(Entry::Binary(hash, _)) => {
                self.fix_spelling(path);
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

    /// Shared files present on disk (or awaiting a deletion decision), to save as the manifest.
    pub fn manifest(&self) -> BTreeSet<String> {
        self.on_disk.union(&self.held).cloned().collect()
    }

    /// The user's decision about a held file: restore it from the document, or delete it for
    /// everyone (`ORIGIN_RESOLVE`).
    pub fn resolve_deletion(&mut self, path: &str, restore: bool) -> anyhow::Result<Effects> {
        if !self.held.remove(path) {
            anyhow::bail!("{path} is not waiting for a decision");
        }
        self.manifest_dirty = true;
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
        let got = self.ingest_in(&mut txn, rel);
        let update = txn.encode_update_v1();
        drop(txn);
        match got.read {
            Some((key, text)) => {
                if self.held.remove(&key) || self.held.remove(rel) {
                    self.manifest_dirty = true;
                }
                self.note_read(&key, Some(text));
            }
            None => {
                if matches!(files::disk_spelling(&self.root, rel), Some((_, true))) && self.held.remove(rel) {
                    self.manifest_dirty = true;
                }
                self.note_read(rel, None);
            }
        }
        let mut fx = self.finish(Some(update));
        if !fx.changes.is_empty() {
            self.dirty = true;
        }
        if let Some((file, other)) = got.refused {
            if self.refused.insert(file.clone()) {
                fx.not_shared.push((file, other));
            }
        }
        fx
    }

    /// Take the disk's version of `rel` into the document (pass what it read to `note_read` once
    /// the transaction is done).
    ///
    /// Names that differ only in letter case or Unicode form are one file on Windows and macOS.
    /// A file under another spelling of a shared name is that file renamed here, the old spelling
    /// of a file a collaborator renamed (`on_disk` still has it), or, where both can exist, a
    /// second file, which is not shared.
    fn ingest_in(&self, txn: &mut TransactionMut, rel: &str) -> Ingested {
        let mut out = Ingested::default();
        let Some(path) = files::resolve(&self.root, rel) else { return out };
        let spelling = files::disk_spelling(&self.root, rel);
        if !matches!(spelling, Some((_, true))) {
            if let Some(actual) = self.other_spelling_on_disk(rel) {
                // On disk under another spelling: look at the file as it is spelled there.
                let disk_rel = crate::util::rel_path(&self.root, &actual);
                if disk_rel != rel && files::is_shared_path(&disk_rel) {
                    return self.ingest_in(txn, &disk_rel);
                }
            }
        }
        let content = if spelling.is_some() { files::read(&path) } else { None };
        let in_doc = self.files.get(txn, rel).is_some();
        let Some(content) = content else {
            // A held file stays in the document until the user decides; a name never on disk
            // (another spelling is) is not deleted by its absence.
            if spelling.is_none() && in_doc && !self.held.contains(rel) && self.shown(rel) {
                self.files.remove(txn, rel);
            }
            return out;
        };
        if in_doc && !self.shown(rel) {
            out.refused = self.shown_other(rel).map(|o| (rel.to_string(), o));
            return out;
        }
        let mut key = rel.to_string();
        if !in_doc {
            if let Some(other) = self.shown_other(rel) {
                match files::disk_spelling(&self.root, &other) {
                    // Two files here (Linux, or two Unicode forms anywhere): this one is not shared.
                    Some((_, true)) => {
                        out.refused = Some((rel.to_string(), other));
                        return out;
                    }
                    // A collaborator renamed it: the document's spelling stands (the file gets it
                    // when written), the save goes into it.
                    _ if self.on_disk.contains(rel) => key = other,
                    // Renamed here: the shared file is renamed too.
                    _ => {
                        self.files.remove(txn, other.as_str());
                    }
                }
            }
        }
        match content {
            Content::Text(new) => {
                match self.files.get(txn, &key) {
                    Some(Out::YText(t)) => {
                        let cur = t.get_string(txn);
                        match self.base.get(&key).or_else(|| self.base.get(rel)) {
                            // The document changed too since the disk was last read or written
                            // (a collaborator's edit not written yet): only the disk's own
                            // changes are taken in, so neither edit is lost.
                            Some(base) if *base != cur => apply_disk_changes(txn, &t, base, &new, &cur),
                            _ => apply_text_diff(txn, &t, &cur, &new),
                        }
                    }
                    _ => {
                        self.files.insert(txn, key.as_str(), TextPrelim::new(new.clone()));
                    }
                }
                out.read = Some((key, new));
            }
            Content::Binary { hash, size } => {
                let r = files::blob_ref(&hash, size);
                let same = matches!(self.files.get(txn, &key), Some(Out::Any(yrs::Any::String(s))) if *s == *r);
                if !same {
                    self.files.insert(txn, key.as_str(), r);
                }
            }
        }
        out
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
        let mut fx = Effects { changed: update.is_some(), update, ..Default::default() };
        for c in &changes {
            self.index_name(&c.path);
        }
        // A full update may contain thousands of files. Deduplicate notifications
        // in first-seen order without cloning paths or skipping any disk effects.
        let first = (changes.len() > 1).then(|| {
            let mut seen = HashSet::with_capacity(changes.len());
            changes.iter().map(|c| seen.insert((&c.path, &c.origin, c.kind))).collect::<Vec<_>>()
        });
        for (i, c) in changes.into_iter().enumerate() {
            if !files::is_shared_path(&c.path) {
                // A path no VellTeX would share (e.g. from a modified client): never touch the disk.
                continue;
            }
            let from_disk = c.origin == ORIGIN_DISK || c.origin == ORIGIN_INIT || c.origin == ORIGIN_RESOLVE;
            if from_disk {
                let exists = matches!(files::disk_spelling(&self.root, &c.path), Some((_, true)));
                if exists && self.held.remove(&c.path) {
                    self.manifest_dirty = true;
                }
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
                    // Another spelling of this name is the one on disk.
                    Some(_) if !self.shown(&c.path) => {}
                    Some(Entry::Text) => {
                        self.pending_writes.insert(c.path.clone());
                    }
                    Some(Entry::Binary(hash, _)) => {
                        self.base.remove(&c.path);
                        self.fix_spelling(&c.path);
                        if !self.blob_on_disk(&c.path, &hash) {
                            fx.need_blobs.push((hash, c.path.clone()));
                        }
                    }
                    None => {
                        self.pending_writes.remove(&c.path);
                        self.base.remove(&c.path);
                        // The file may still have an older spelling here (renamed twice).
                        let file = self.renames.remove(&c.path).unwrap_or_else(|| c.path.clone());
                        // Another spelling of the name is in the document (a collaborator changed
                        // the letter case): this is its file now, and it gets that spelling when
                        // written. On Windows and macOS the file system finds it under the new
                        // name; where it tells spellings apart, the old name is remembered.
                        let heir = self.shown_other(&c.path);
                        let same_file = match &heir {
                            Some(h) => match files::disk_spelling(&self.root, h) {
                                Some((_, exact)) => !exact,
                                None => {
                                    let here = self.on_disk.contains(&file) && matches!(files::disk_spelling(&self.root, &file), Some((_, true)));
                                    if here {
                                        self.renames.insert(h.clone(), file.clone());
                                    }
                                    here
                                }
                            },
                            None => false,
                        };
                        if !same_file {
                            if let Some((p, true)) = files::disk_spelling(&self.root, &file) {
                                files::remove(&p, self.use_trash);
                            }
                            if self.on_disk.remove(&file) {
                                self.manifest_dirty = true;
                            }
                        }
                        if let Some(h) = heir {
                            fx.need_blobs.extend(self.materialize(&h));
                        }
                    }
                }
            }
            if first.as_ref().is_none_or(|flags| flags[i]) {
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

    // ------------------------------------------------------------------ names

    /// Bring `names` up to date for `path` after the document changed.
    fn index_name(&mut self, path: &str) {
        let f = files::fold(path);
        let present = self.files.get(&self.doc.transact(), path).is_some();
        if present {
            self.names.entry(f).or_default().insert(path.to_string());
        } else if let Some(set) = self.names.get_mut(&f) {
            set.remove(path);
            if set.is_empty() {
                self.names.remove(&f);
            }
        }
    }

    /// Of names that are one file on Windows and macOS (`files::fold`), the document's first in
    /// byte order is the one on disk, on every computer; the others are written nowhere (they can
    /// only meet when two members add them at the same time, or on Linux before this rule).
    fn shown(&self, path: &str) -> bool {
        self.names.get(&files::fold(path)).and_then(|s| s.first()).is_none_or(|first| first == path)
    }

    /// The name on disk for this name, if it is another spelling of it.
    fn shown_other(&self, path: &str) -> Option<String> {
        self.names.get(&files::fold(path)).and_then(|s| s.first()).filter(|first| *first != path).cloned()
    }

    /// The file that holds `rel` under another spelling, if `rel` itself is not on disk: on
    /// Windows and macOS the file system finds it; where it tells spellings apart (Linux), it is
    /// the old name of a file a collaborator renamed, until the file is written under the new one.
    fn other_spelling_on_disk(&self, rel: &str) -> Option<PathBuf> {
        match files::disk_spelling(&self.root, rel) {
            Some((p, false)) => Some(p),
            Some((_, true)) => None,
            None => match files::disk_spelling(&self.root, self.renames.get(rel)?) {
                Some((p, true)) => Some(p),
                _ => None,
            },
        }
    }

    /// The disk has `rel` under another spelling (a collaborator changed the letter case): give
    /// the file (and any case-mismatched parent folders) the document's spelling.
    fn fix_spelling(&mut self, rel: &str) {
        let Some(actual) = self.other_spelling_on_disk(rel) else {
            self.renames.remove(rel);
            return;
        };
        let Some(want) = files::resolve(&self.root, rel) else { return };
        let old = crate::util::rel_path(&self.root, &actual);
        // Fix any parent directory segments whose letter case differs (e.g. `Figs/a.tex` -> `figs/a.tex`).
        let old_segs: Vec<&str> = old.split('/').collect();
        let want_segs: Vec<&str> = rel.split('/').collect();
        let mut renamed_parent = false;
        if old_segs.len() == want_segs.len() && old_segs.len() > 1 {
            let mut prefix = self.root.clone();
            for i in 0..old_segs.len() - 1 {
                if old_segs[i] != want_segs[i] {
                    let from_dir = prefix.join(old_segs[i]);
                    let to_dir = prefix.join(want_segs[i]);
                    if from_dir.is_dir() && std::fs::rename(&from_dir, &to_dir).is_ok() {
                        renamed_parent = true;
                    }
                }
                prefix.push(want_segs[i]);
            }
        }
        // Re-check after parent folder renames; if the leaf (or Linux dir move) still differs, rename it.
        if !matches!(files::disk_spelling(&self.root, rel), Some((_, true))) {
            let cur_actual = if renamed_parent {
                self.other_spelling_on_disk(rel).unwrap_or(actual.clone())
            } else {
                actual.clone()
            };
            if let Some(parent) = want.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::rename(&cur_actual, &want).is_ok() {
                // Clean up now-empty old parent folders on case-sensitive file systems.
                let mut p = cur_actual.parent();
                while let Some(dir) = p {
                    if dir == self.root || std::fs::remove_dir(dir).is_err() {
                        break;
                    }
                    p = dir.parent();
                }
            }
        }
        if matches!(files::disk_spelling(&self.root, rel), Some((_, true))) {
            self.renames.remove(rel);
            if self.on_disk.remove(&old) {
                self.on_disk.insert(rel.to_string());
                self.manifest_dirty = true;
            }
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
            if self.held.contains(&rel) || !self.shown(&rel) {
                continue;
            }
            self.fix_spelling(&rel);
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
            } else {
                // Keep queued so the next flush retries after transient locks (e.g. pdflatex/AV).
                self.pending_writes.insert(rel);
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
            if self.held.contains(&rel) || !self.shown(&rel) {
                continue;
            }
            self.fix_spelling(&rel);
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

    fn blob_on_disk(&self, path: &str, hash: &[u8; 32]) -> bool {
        files::resolve(&self.root, path).and_then(|p| std::fs::read(p).ok()).is_some_and(|b| blake3::hash(&b).as_bytes() == hash)
    }

    /// Requests are deduplicated by hash. If the original path changed while
    /// queued, another visible path may still need the same download.
    pub fn wants_blob(&self, hash: &[u8; 32], path: &str) -> bool {
        let wanted = |p: &str| !self.held.contains(p) && self.shown(p) && files::is_shared_path(p);
        (wanted(path) && self.blob_ref(path).is_some_and(|(h, _)| &h == hash))
            || self.paths_with_blob(hash).iter().any(|p| wanted(p) && !self.blob_on_disk(p, hash))
    }

    /// Binary files the document refers to that this computer lacks (e.g. after a restart).
    pub fn missing_blobs(&self) -> Vec<([u8; 32], String)> {
        let mut out = Vec::new();
        for p in self.file_paths() {
            if self.held.contains(&p) || !files::is_shared_path(&p) || !self.shown(&p) {
                continue;
            }
            if let Some(Entry::Binary(h, _)) = self.entry(&p) {
                if !self.blob_on_disk(&p, &h) {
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
    fn queued_download_checks_whether_another_path_still_lacks_the_bytes() {
        let dir = tmp("superseded");
        let mut core = Core::new(&dir, None).unwrap();
        let path = dir.join("existing.png");
        let data = [0, 1, 2, 0xff];
        let hash = *blake3::hash(&data).as_bytes();
        std::fs::write(&path, data).unwrap();
        core.ingest_path("existing.png");
        assert_eq!(core.blob_ref("existing.png"), Some((hash, 4)));
        // The original request is stale. The second path already has a correct copy.
        assert!(!core.wants_blob(&hash, "superseded.png"));
        std::fs::write(&path, [0, 1, 2, 3]).unwrap();
        assert!(core.wants_blob(&hash, "superseded.png"));
        std::fs::remove_file(&path).unwrap();
        assert!(core.wants_blob(&hash, "superseded.png"));
        core.held.insert("existing.png".into());
        assert!(!core.wants_blob(&hash, "superseded.png"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn notifications_keep_the_first_change_per_path_origin_and_kind() {
        let dir = tmp("notifications");
        let mut core = Core::new(&dir, None).unwrap();
        core.use_trash = false;
        let changes = [
            ("b.tex", "peer:b", ChangeKind::Added),
            ("a.tex", "peer:a", ChangeKind::Edited),
            ("b.tex", "peer:b", ChangeKind::Added),
            ("b.tex", "peer:a", ChangeKind::Added),
            ("b.tex", "peer:b", ChangeKind::Edited),
            ("a.tex", "peer:a", ChangeKind::Edited),
        ];
        core.observed.lock().extend(changes.map(|(p, o, kind)| Change {
            path: p.into(),
            origin: o.into(),
            kind,
        }));
        let fx = core.finish(None);
        let got: Vec<_> = fx.changes.iter().map(|c| (c.path.as_str(), c.origin.as_str(), c.kind)).collect();
        assert_eq!(got, [changes[0], changes[1], changes[3], changes[4]]);
        std::fs::remove_dir_all(dir).unwrap();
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

    /// Is this file system blind to letter case (Windows, macOS by default)?
    fn ignores_case(dir: &Path) -> bool {
        std::fs::write(dir.join("case-probe"), b"").unwrap();
        let blind = dir.join("CASE-PROBE").exists();
        std::fs::remove_file(dir.join("case-probe")).unwrap();
        blind
    }

    /// The names in a folder as the disk spells them.
    fn listing(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    fn texts(c: &Core) -> Vec<(String, String)> {
        c.file_paths().into_iter().map(|p| (p.clone(), c.text(&p).unwrap_or_default())).collect()
    }

    #[test]
    fn names_differing_only_in_case_or_accents() {
        let pair = |a: &str, b: &str| vec![(a.to_string(), b.to_string())];
        // 1. Two members add `Fig.tex` and `fig.tex` at the same time (one file on Windows and
        //    macOS): every computer writes the first only, and nothing overwrites anything.
        let ra = tmp("names-a");
        let two = Doc::new();
        let m = two.get_or_insert_map("files");
        {
            let mut txn = two.transact_mut();
            m.insert(&mut txn, "Fig.tex", TextPrelim::new("upper\n"));
            m.insert(&mut txn, "fig.tex", TextPrelim::new("lower\n"));
        }
        let mut a = Core::new(&ra, None).unwrap();
        a.use_trash = false;
        a.apply_update(&two.transact().encode_state_as_update_v1(&StateVector::default()), "peer:x").unwrap();
        a.flush_writes();
        assert_eq!(listing(&ra), vec!["Fig.tex".to_string()]);
        assert_eq!(std::fs::read_to_string(ra.join("Fig.tex")).unwrap(), "upper\n");
        let both = pair("Fig.tex", "upper\n").into_iter().chain(pair("fig.tex", "lower\n")).collect::<Vec<_>>();
        for n in listing(&ra) {
            a.ingest_path(&n);
        }
        a.flush_writes();
        assert_eq!(texts(&a), both);
        // A restart changes nothing for anyone.
        let (saved, manifest) = (a.full_state(), a.manifest());
        drop(a);
        let mut a = Core::new(&ra, Some(&saved)).unwrap();
        a.use_trash = false;
        let fx = a.import_folder(ORIGIN_DISK, Some(&manifest));
        assert!(fx.update.is_none() && a.held().is_empty());
        a.flush_writes();
        assert_eq!(texts(&a), both);
        assert_eq!(listing(&ra), vec!["Fig.tex".to_string()]);
        // The second name going away gives nothing to delete; the first going away leaves the
        // file to the second, which gets its text and spelling.
        let mut txn = two.transact_mut();
        m.remove(&mut txn, "Fig.tex");
        let u = txn.encode_update_v1();
        drop(txn);
        a.apply_update(&u, "peer:x").unwrap();
        a.flush_writes();
        assert_eq!(listing(&ra), vec!["fig.tex".to_string()]);
        assert_eq!(std::fs::read_to_string(ra.join("fig.tex")).unwrap(), "lower\n");

        // 2. A second file with another spelling of a shared name (possible on Linux, and with
        //    two Unicode forms of `é` on Windows and Linux) is not shared, and reported once.
        let rb = tmp("names-b");
        let nfc = "caf\u{e9}.tex";
        let nfd = "cafe\u{301}.tex";
        std::fs::write(rb.join(nfc), "nfc\n").unwrap();
        std::fs::write(rb.join("notes.tex"), "notes\n").unwrap();
        let mut b = Core::new(&rb, None).unwrap();
        b.use_trash = false;
        b.import_folder(ORIGIN_INIT, None);
        std::fs::write(rb.join(nfd), "nfd\n").unwrap();
        if listing(&rb).len() == 3 {
            let fx = b.ingest_path(nfd);
            assert_eq!(fx.not_shared, pair(nfd, nfc));
            assert!(fx.update.is_none());
            assert!(b.ingest_path(nfd).not_shared.is_empty(), "reported once");
            std::fs::remove_file(rb.join(nfd)).unwrap();
        }
        if !ignores_case(&rb) {
            std::fs::write(rb.join("Notes.tex"), "other\n").unwrap();
            assert_eq!(b.ingest_path("Notes.tex").not_shared, pair("Notes.tex", "notes.tex"));
            // After a restart too, whichever the scan sees first.
            let (saved, manifest) = (b.full_state(), b.manifest());
            let mut b2 = Core::new(&rb, Some(&saved)).unwrap();
            let fx = b2.import_folder(ORIGIN_DISK, Some(&manifest));
            assert_eq!(fx.not_shared, pair("Notes.tex", "notes.tex"));
            assert_eq!(b2.text("notes.tex").as_deref(), Some("notes\n"));
            std::fs::remove_file(rb.join("Notes.tex")).unwrap();
        }
        assert_eq!(b.file_paths(), vec![nfc.to_string(), "notes.tex".to_string()]);

        // 3. Changing only the letter case is a rename, here and for collaborators.
        let rc = tmp("names-c");
        let mut c = Core::new(&rc, None).unwrap();
        c.use_trash = false;
        c.apply_update(&b.full_state(), "peer:b").unwrap();
        c.flush_writes();
        std::fs::rename(rb.join("notes.tex"), rb.join("Notes.tex")).unwrap();
        // The folder watcher reports the old name and the new one, in either order.
        let f1 = b.ingest_path("notes.tex");
        let f2 = b.ingest_path("Notes.tex");
        assert_eq!(b.file_paths(), vec!["Notes.tex".to_string(), nfc.to_string()]);
        assert_eq!(b.text("Notes.tex").as_deref(), Some("notes\n"));
        for fx in [&f1, &f2] {
            if let Some(u) = &fx.update {
                c.apply_update(u, "peer:b").unwrap();
            }
        }
        c.flush_writes();
        assert_eq!(listing(&rc), vec!["Notes.tex".to_string(), nfc.to_string()]);
        assert_eq!(std::fs::read_to_string(rc.join("Notes.tex")).unwrap(), "notes\n");
        // A save to the old spelling before the new one is written goes into the renamed file.
        std::fs::rename(rb.join("Notes.tex"), rb.join("NOTES.tex")).unwrap();
        let fx = b.ingest_path("NOTES.tex");
        let fx = c.apply_update(fx.update.as_ref().unwrap(), "peer:b").unwrap();
        assert!(fx.changes.iter().any(|x| x.path == "NOTES.tex"));
        std::fs::write(rc.join("Notes.tex"), "notes\nsaved in time\n").unwrap();
        let fx = c.ingest_path("Notes.tex");
        assert!(fx.not_shared.is_empty());
        c.flush_writes();
        assert_eq!(c.file_paths(), vec!["NOTES.tex".to_string(), nfc.to_string()]);
        assert_eq!(c.text("NOTES.tex").as_deref(), Some("notes\nsaved in time\n"));
        assert_eq!(listing(&rc), vec!["NOTES.tex".to_string(), nfc.to_string()]);
        // Restarts keep the new spelling.
        let (saved, manifest) = (c.full_state(), c.manifest());
        drop(c);
        let mut c = Core::new(&rc, Some(&saved)).unwrap();
        c.use_trash = false;
        let fx = c.import_folder(ORIGIN_DISK, Some(&manifest));
        assert!(fx.update.is_none() && c.held().is_empty());
        // A restart before a collaborator's new spelling is written: the file gets it then.
        b.apply_update(&c.full_state(), "peer:c").unwrap();
        b.flush_writes();
        std::fs::rename(rb.join("NOTES.tex"), rb.join("Notes.tex")).unwrap();
        let fx = b.ingest_path("Notes.tex");
        c.apply_update(fx.update.as_ref().unwrap(), "peer:b").unwrap();
        assert_eq!(listing(&rc), vec!["NOTES.tex".to_string(), nfc.to_string()]);
        let (saved, manifest) = (c.full_state(), c.manifest());
        drop(c);
        let mut c = Core::new(&rc, Some(&saved)).unwrap();
        c.use_trash = false;
        let fx = c.import_folder(ORIGIN_DISK, Some(&manifest));
        assert!(fx.not_shared.is_empty() && c.held().is_empty());
        c.flush_writes();
        assert_eq!(c.file_paths(), vec!["Notes.tex".to_string(), nfc.to_string()]);
        assert_eq!(listing(&rc), vec!["Notes.tex".to_string(), nfc.to_string()]);
        assert_eq!(std::fs::read_to_string(rc.join("Notes.tex")).unwrap(), "notes\nsaved in time\n");

        for d in [ra, rb, rc] {
            let _ = std::fs::remove_dir_all(d);
        }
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

    #[test]
    fn held_files_survive_restart_and_clear_if_recreated() {
        let r = tmp("held-restart");
        std::fs::write(r.join("main.tex"), "hello\n").unwrap();
        std::fs::write(r.join("drop.tex"), "goodbye\n").unwrap();
        let mut c = Core::new(&r, None).unwrap();
        c.use_trash = false;
        c.import_folder(ORIGIN_INIT, None);
        let (saved, manifest) = (c.full_state(), c.manifest());
        drop(c);
        // Delete drop.tex while closed, restart once (without deciding yet), then restart again.
        std::fs::remove_file(r.join("drop.tex")).unwrap();
        let mut c = Core::new(&r, Some(&saved)).unwrap();
        c.use_trash = false;
        c.import_folder(ORIGIN_DISK, Some(&manifest));
        assert_eq!(c.held(), vec!["drop.tex".to_string()]);
        let (saved2, manifest2) = (c.full_state(), c.manifest());
        assert!(manifest2.contains("drop.tex"), "manifest must keep held files across restarts");
        drop(c);
        let mut c = Core::new(&r, Some(&saved2)).unwrap();
        c.use_trash = false;
        c.import_folder(ORIGIN_DISK, Some(&manifest2));
        assert_eq!(c.held(), vec!["drop.tex".to_string()]);
        assert!(!r.join("drop.tex").exists(), "held file must not silently resurrect on second restart");
        // Recreating drop.tex on disk clears it from held so future remote edits sync normally.
        std::fs::write(r.join("drop.tex"), "recreated\n").unwrap();
        let _ = c.ingest_path("drop.tex");
        assert!(c.held().is_empty(), "recreating a held file clears it from pending deletions");
        let _ = std::fs::remove_dir_all(&r);
    }
}
