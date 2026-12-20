//! Live collaboration: edit one project together in real time, peer to peer.
//!
//! * **Transport:** each shared project has its own iroh endpoint (its own Ed25519 key on every
//!   computer), so a person's projects cannot be linked by network identity. Connections are QUIC
//!   with TLS 1.3 using only the hybrid post-quantum key exchange X25519MLKEM768, direct when
//!   possible (hole punching), through a relay otherwise. The relay can be n0's public relays, a
//!   self-hosted one, or off (LAN, VPN/Tailscale, port forwarding).
//! * **Members:** a signed member list (`roster.rs`) with roles (host, co-host, editor,
//!   read-only), co-host permissions granted by the host, what read-only members may see, the
//!   sync mode, and removed members, who are never accepted again.
//! * **Keys:** every frame is also sealed with a project key; a new one is made whenever a member
//!   is removed and handed only to the remaining members (`crypto.rs`).
//! * **Removal:** a removed member's app records it (`store::RemovalRecord`), refuses the
//!   project from then on and shows members with an out-of-date list the signed version that
//!   removed it; the host may also have its copy deleted (`roster::WipeOrder`). A new invite link
//!   (from the host or a co-host who may invite) brings that person back, as a new member.
//! * **Content:** a Yjs-compatible CRDT document holds every text file; binary files (figures)
//!   are announced by BLAKE3 hash and transferred on request. Each computer compiles locally.
//! * **Who did what:** every member signs its own operations; the records are merged.
//! * **Safety:** paths from peers are checked before any disk access, deleted files go to the
//!   trash, files deleted here while the project was closed wait for the user's decision, and
//!   shell-escape is always off while a project is shared (see `commands::compile`).

pub mod core;
pub mod crypto;
pub mod files;
mod net;
pub mod proto;
pub mod roster;
pub mod session;
pub mod store;

#[cfg(test)]
mod tests;

use parking_lot::{Mutex, RwLock};
use proto::{RelayChoice, Ticket};
use roster::{CoHostPerms, MemberRole, Roster, SyncMode, ViewerPerms};
use session::{Events, Link, NoEvents, Session, SessionOpts, Status};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::{Entry, Secrets, SessionConfig};

/// The app's collaboration sessions (at most one per project folder).
pub struct Manager {
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    op_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    events: RwLock<Arc<dyn Events>>,
    /// Move files deleted by collaborators to the trash (off in tests).
    pub use_trash: bool,
    /// Where removals are recorded (`None`: `store::removals_file()`; tests give each member its own).
    pub removals: Option<PathBuf>,
    /// Tests: act like a modified app that skips the member-list check.
    #[cfg(test)]
    pub skips_list_check: bool,
}

impl Default for Manager {
    fn default() -> Self {
        Manager {
            sessions: Mutex::new(HashMap::new()),
            op_locks: Mutex::new(HashMap::new()),
            events: RwLock::new(Arc::new(NoEvents)),
            use_trash: true,
            removals: None,
            #[cfg(test)]
            skips_list_check: false,
        }
    }
}

fn key(root: &Path) -> String {
    crate::util::normalize_for_compare(root)
}

impl Manager {
    pub fn set_events(&self, e: Arc<dyn Events>) {
        *self.events.write() = e;
    }

    /// (A separate call so the lock guard never lives across an `.await`.)
    fn events(&self) -> Arc<dyn Events> {
        self.events.read().clone()
    }

    fn removals(&self) -> PathBuf {
        self.removals.clone().unwrap_or_else(store::removals_file)
    }

    fn opts(&self) -> SessionOpts {
        SessionOpts {
            use_trash: self.use_trash,
            removals: self.removals(),
            #[cfg(test)]
            skips_list_check: self.skips_list_check,
        }
    }

    pub fn running(&self, root: &Path) -> Option<Arc<Session>> {
        let mut all = self.sessions.lock();
        let k = key(root);
        // A copy being deleted (the host removed this member and asked for it) is gone.
        if all.get(&k).is_some_and(|s| s.is_wiping()) {
            all.remove(&k);
        }
        all.get(&k).cloned()
    }

    fn session(&self, root: &Path) -> anyhow::Result<Arc<Session>> {
        self.running(root).ok_or_else(|| anyhow::anyhow!("This project is not shared, or not open."))
    }

    fn op_lock(&self, root: &Path) -> Arc<tokio::sync::Mutex<()>> {
        self.op_locks.lock().entry(key(root)).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))).clone()
    }

    /// Is this project shared or joined (running or not)? Compiles of shared projects never
    /// enable shell-escape: collaborators could otherwise run programs on this computer.
    pub fn is_shared(&self, root: &Path) -> bool {
        self.running(root).is_some() || SessionConfig::find(root).is_some()
    }

    /// Is this project currently open (or saved) as a read-only shared project?
    pub fn is_read_only(&self, root: &Path) -> bool {
        if let Some(s) = self.running(root) {
            return s.core.lock().is_read_only();
        }
        SessionConfig::find(root).is_some_and(|cfg| {
            cfg.gone.is_none() && store::load_rosters(&cfg.dir()).is_empty() && store::load_view(&cfg.dir()).is_some()
        })
    }

    /// Move saved collaboration state and keychain secrets when a project folder is renamed or moved.
    pub async fn relocate(&self, old_root: &Path, new_root: &Path) -> anyhow::Result<()> {
        let lock = self.op_lock(old_root);
        let _guard = lock.lock().await;
        let running = self.sessions.lock().remove(&key(old_root));
        if let Some(s) = running {
            s.stop().await;
        }
        let Some(mut cfg) = SessionConfig::find(old_root) else { return Ok(()) };
        let old_dir = cfg.dir();
        let old_account = cfg.account();
        let secrets = Secrets::load(&old_dir, &old_account)?;
        cfg.root = new_root.to_string_lossy().to_string();
        let new_dir = cfg.dir();
        let new_account = cfg.account();
        if old_dir != new_dir {
            if new_dir.exists() {
                let _ = std::fs::remove_dir_all(&new_dir);
            }
            if let Some(parent) = new_dir.parent() {
                std::fs::create_dir_all(parent)?;
            }
            crate::project::copy_tree(&old_dir, &new_dir, &[])?;
        }
        secrets.save(&new_dir, &new_account)?;
        cfg.save()?;
        if old_account != new_account {
            Secrets::delete(&old_dir, &old_account);
        }
        if old_dir != new_dir {
            let _ = std::fs::remove_dir_all(&old_dir);
        }
        Ok(())
    }

    pub fn status(&self, root: &Path) -> Option<Status> {
        self.running(root).map(|s| s.status())
    }

    /// Start sharing a project as its host.
    pub async fn share(&self, root: &Path, my_name: &str, relay: RelayChoice, mode: SyncMode) -> anyhow::Result<Status> {
        let lock = self.op_lock(root);
        let _guard = lock.lock().await;
        if self.is_shared(root) {
            anyhow::bail!("This project is already shared or joined; stop that first.");
        }
        let meta = crate::project::read_meta(root);
        let share_id: [u8; 16] = crypto::random();
        let endpoint: [u8; 32] = crypto::random();
        let sk = iroh::SecretKey::from_bytes(&endpoint);
        let me = sk.public().to_string();
        let name = session::clean_name(my_name);
        let (content, invite, viewer_invite) = (crypto::random::<32>(), crypto::random::<32>(), crypto::random::<32>());
        let cfg = SessionConfig {
            share_id: files::hex_encode(&share_id),
            root: root.to_string_lossy().to_string(),
            project_name: meta.name.clone(),
            my_name: name.clone(),
            relay,
            host_id: me.clone(),
            entry: Vec::new(),
            created: store::now_ms(),
            gone: None,
            port: None,
            joined_into: None,
        };
        let secrets = Secrets {
            endpoint,
            handshake: crypto::random(),
            content: BTreeMap::from([(1, content)]),
            invites: Some((invite, viewer_invite)),
            join_invite: None,
        };
        let genesis = Roster::genesis(share_id, &me, &name, mode, &invite, &viewer_invite, &content).sign(&sk);
        cfg.save()?;
        let started = async {
            secrets.save(&cfg.dir(), &cfg.account())?;
            store::save_rosters(&cfg.dir(), &[genesis])?;
            Session::start(cfg.clone(), secrets, self.events(), self.opts()).await
        };
        let s = match started.await {
            Ok(s) => s,
            Err(e) => {
                forget(&cfg);
                return Err(e);
            }
        };
        s.set_meta(&[("mainFile", &meta.main_file), ("engine", &meta.engine), ("bibTool", &meta.bib_tool)]);
        s.record(store::Op { action: "shared", ..Default::default() });
        self.sessions.lock().insert(key(root), s.clone());
        Ok(s.status())
    }

    /// Join a shared project from an invite link: creates a new project folder in `parent`,
    /// waits until a host or co-host admits this computer and the first sync is done, and
    /// returns the folder. Someone removed from the project needs a link made after that.
    pub async fn join(&self, ticket: &str, my_name: &str, parent: &Path) -> anyhow::Result<PathBuf> {
        let t = Ticket::decode(ticket)?;
        let share_hex = files::hex_encode(&t.share_id);
        // Removed once: back only through a link made after the removal (by the host or a co-host
        // who may invite), and then as a new member: the old identity stays banned, a copy kept
        // from before stays as a plain local copy.
        let returning = match store::removal(&self.removals(), &share_hex) {
            Some(r) if r.old_invites.contains(&roster::hash(&t.invite)) => {
                anyhow::bail!("You were removed from “{}”. This invite link is from before that; ask for a new one.", r.project_name)
            }
            Some(_) => true,
            None => false,
        };
        if returning {
            for old in SessionConfig::of_share(&share_hex).into_iter().filter(|c| c.gone.is_some()) {
                let running = self.sessions.lock().remove(&key(Path::new(&old.root)));
                if let Some(s) = running {
                    s.stop().await;
                }
                forget(&old);
            }
        }
        // Joined before (the link was opened twice): open that copy. (Tests run several members
        // of one project in one process.)
        #[cfg(not(test))]
        if let Some(c) = SessionConfig::find_share(&share_hex) {
            return Ok(PathBuf::from(c.root));
        }
        let folder_name: String = t
            .project_name
            .chars()
            .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') { c } else { '_' })
            .collect::<String>()
            .trim_matches(|c: char| c == '.' || c == ' ')
            .chars()
            .take(80)
            .collect();
        let folder_name = if folder_name.is_empty() { "Shared project".to_string() } else { folder_name };
        std::fs::create_dir_all(parent)?;
        let root = crate::project::unique_dir(parent, &folder_name);
        std::fs::create_dir_all(&root)?;
        let cfg = SessionConfig {
            share_id: share_hex.clone(),
            root: root.to_string_lossy().to_string(),
            project_name: t.project_name.clone(),
            my_name: session::clean_name(my_name),
            relay: t.relay.clone(),
            host_id: t.host_id.clone(),
            entry: t.entry.clone(),
            created: store::now_ms(),
            gone: None,
            port: None,
            joined_into: Some(parent.to_string_lossy().to_string()),
        };
        let secrets = Secrets { endpoint: crypto::random(), handshake: t.handshake, content: BTreeMap::new(), invites: None, join_invite: Some(t.invite) };
        let cleanup = |cfg: &SessionConfig| {
            forget(cfg);
            let _ = std::fs::remove_dir_all(&root);
        };
        let started = async {
            cfg.save()?;
            secrets.save(&cfg.dir(), &cfg.account())?;
            Session::start(cfg.clone(), secrets, self.events(), self.opts()).await
        };
        let s = match started.await {
            Ok(s) => s,
            Err(e) => {
                cleanup(&cfg);
                return Err(e);
            }
        };
        // Wait for the first sync, but give up at once when the invite is refused.
        let begun = std::time::Instant::now();
        let mut failure = None;
        while !*s.synced.borrow() {
            let link = s.status().link;
            if let Link::Removed { detail } = link {
                failure = Some(detail);
                break;
            }
            if begun.elapsed() > std::time::Duration::from_secs(60) {
                failure = Some(match link {
                    Link::Offline { detail } => detail,
                    _ => "Nobody answered in time.".into(),
                });
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        }
        if let Some(reason) = failure {
            s.stop().await;
            cleanup(&cfg);
            anyhow::bail!("Could not join: {reason}");
        }
        s.flush();
        // Project settings from the host; shell-escape stays off.
        let mut meta = crate::project::detect_meta(&root);
        {
            let core = s.core.lock();
            if let Some(m) = core.meta("mainFile").filter(|m| files::is_shared_path(m) && m.ends_with(".tex")) {
                meta.main_file = m;
            }
            if let Some(e) = core.meta("engine").filter(|e| ["pdflatex", "xelatex", "lualatex", "latex"].contains(&e.as_str())) {
                meta.engine = e;
            }
            if let Some(b) = core.meta("bibTool").filter(|b| ["auto", "bibtex", "biber", "none"].contains(&b.as_str())) {
                meta.bib_tool = b;
            }
        }
        meta.name = t.project_name;
        meta.shell_escape = false;
        // When this copy was made: a deletion ordered before (of an earlier copy) never takes it.
        meta.created = store::now_ms();
        crate::project::write_meta(&root, &meta)?;
        if returning {
            store::mark_readmitted(&self.removals(), &share_hex);
        }
        self.sessions.lock().insert(key(&root), s);
        Ok(root)
    }

    /// Start the saved session of a project (when it is opened). `None` if it is not shared.
    pub async fn resume(&self, root: &Path) -> anyhow::Result<Option<Status>> {
        let lock = self.op_lock(root);
        let _guard = lock.lock().await;
        if let Some(s) = self.running(root) {
            return Ok(Some(s.status()));
        }
        let Some(cfg) = SessionConfig::find(root) else { return Ok(None) };
        let secrets = Secrets::load(&cfg.dir(), &cfg.account())?;
        let s = Session::start(cfg, secrets, self.events(), self.opts()).await?;
        s.record(store::Op { action: "online", ..Default::default() });
        let prev = self.sessions.lock().insert(key(root), s.clone());
        if let Some(old) = prev {
            old.stop().await;
        }
        Ok(Some(s.status()))
    }

    /// Stop collaborating on this computer. With `forget`, the session is deleted: the host ends
    /// the sharing for everyone, a member leaves (the folder stays as a local copy).
    pub async fn stop(&self, root: &Path, forget_it: bool) -> anyhow::Result<()> {
        let lock = self.op_lock(root);
        let _guard = lock.lock().await;
        let s = self.sessions.lock().remove(&key(root));
        if let Some(s) = &s {
            if forget_it {
                if s.is_host() {
                    s.end_sharing().await;
                } else {
                    s.leave().await;
                }
            } else {
                s.record(store::Op { action: "offline", ..Default::default() });
            }
            s.stop().await;
        }
        if forget_it {
            if let Some(cfg) = SessionConfig::find(root) {
                forget(&cfg);
            }
        }
        Ok(())
    }

    /// Stop every session (the app quits), and give the goodbyes a moment to go out.
    pub async fn stop_all(&self) {
        let all: Vec<Arc<Session>> = self.sessions.lock().drain().map(|(_, s)| s).collect();
        for s in &all {
            s.stop().await;
        }
        futures_util::future::join_all(all.iter().map(|s| session::wait_closed(s.endpoint.id(), std::time::Duration::from_millis(1500)))).await;
    }

    /// The activity record (only what this member may see).
    pub fn activity(&self, root: &Path) -> Vec<Entry> {
        match self.running(root) {
            Some(s) => s.activity_entries(),
            None => Vec::new(),
        }
    }

    pub async fn invite(&self, root: &Path, role: MemberRole) -> anyhow::Result<String> {
        self.session(root)?.invite(role).await
    }

    pub fn renew_invites(&self, root: &Path) -> anyhow::Result<Status> {
        let s = self.session(root)?;
        s.renew_invites()?;
        Ok(s.status())
    }

    /// Remove a member; with `delete_copy` (host only), its app also deletes its copy.
    pub fn remove_member(&self, root: &Path, id: &str, delete_copy: bool) -> anyhow::Result<Status> {
        let s = self.session(root)?;
        s.remove_member(id, delete_copy)?;
        Ok(s.status())
    }

    /// Copies the host had deleted that could not be deleted then (files were in use): try again
    /// (at start, before any project is opened). Returns the project folders deleted now.
    pub fn finish_pending_wipes(&self) -> Vec<PathBuf> {
        let file = self.removals();
        let mut done = Vec::new();
        for r in store::load_removals(&file) {
            let Some(target) = r.wipe.as_deref().filter(|_| !r.wiped) else { continue };
            // A project made in the same place after the removal (the old copy deleted by hand and
            // the project joined again, say) is not the copy the host meant: leave it alone.
            let path = Path::new(target);
            if path.exists() && crate::project::read_meta(path).created > r.at {
                store::mark_wiped(&file, &r.share_id, &r.root);
                continue;
            }
            if store::delete_copy(path).is_ok() {
                if let Some(cfg) = SessionConfig::find(Path::new(&r.root)) {
                    forget(&cfg);
                }
                store::mark_wiped(&file, &r.share_id, &r.root);
                done.push(PathBuf::from(&r.root));
            }
        }
        done
    }

    pub fn set_role(&self, root: &Path, id: &str, role: MemberRole) -> anyhow::Result<Status> {
        let s = self.session(root)?;
        s.set_role(id, role)?;
        Ok(s.status())
    }

    pub fn set_cohost_perms(&self, root: &Path, id: &str, perms: CoHostPerms) -> anyhow::Result<Status> {
        let s = self.session(root)?;
        s.set_cohost_perms(id, perms)?;
        Ok(s.status())
    }

    pub fn set_viewer_perms(&self, root: &Path, perms: ViewerPerms) -> anyhow::Result<Status> {
        let s = self.session(root)?;
        s.set_viewer_perms(perms)?;
        Ok(s.status())
    }

    pub fn set_mode(&self, root: &Path, mode: SyncMode) -> anyhow::Result<Status> {
        let s = self.session(root)?;
        s.set_mode(mode)?;
        Ok(s.status())
    }

    pub fn resolve_deletion(&self, root: &Path, file: &str, restore: bool) -> anyhow::Result<Status> {
        let s = self.session(root)?;
        s.resolve_deletion(file, restore)?;
        Ok(s.status())
    }
}

fn forget(cfg: &SessionConfig) {
    let dir = cfg.dir();
    Secrets::delete(&dir, &cfg.account());
    let _ = std::fs::remove_dir_all(&dir);
}
