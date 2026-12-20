//! Shared application state held by Tauri.

use crate::settings::SettingsStore;
use crate::tex::distro::TexDistro;
use crate::watcher::WatchState;
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime};
use tokio::sync::watch;

pub struct AppState {
    pub settings: SettingsStore,
    pub distro: RwLock<Option<TexDistro>>,
    pub distro_checked: RwLock<bool>,
    pub distro_gen: std::sync::atomic::AtomicU64,
    /// project key -> cancel sender of the running compile
    pub compiles: Mutex<HashMap<String, (u64, watch::Sender<bool>)>>,
    pub compile_seq: std::sync::atomic::AtomicU64,
    pub compile_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Monotonic counter bumped on `clean_build` so background preamble-format tasks cannot recreate deleted outputs.
    pub clean_seq: Mutex<HashMap<String, u64>>,
    /// Per-project mutex serializing local history index reads/writes.
    pub history_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Project keys whose baseline file set has been loaded into memory (`project_key -> set of rel paths`).
    pub history_baselined: Mutex<HashMap<String, HashSet<String>>>,
    /// Last time `.velltex/editing.json` was written for a project (throttles cloud sync churn).
    pub lock_touched: Mutex<HashMap<String, Instant>>,
    pub fmt_building: Mutex<HashSet<String>>,
    pub synctex_cache: Mutex<HashMap<String, (SystemTime, Arc<vt_texlog::SyncTex>)>>,
    pub linter: once_cell::sync::OnceCell<vt_lint::Linter>,
    pub watcher: Mutex<WatchState>,
    pub ai_cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    pub pkg_cache: Mutex<Option<Vec<crate::tex::packages::PackageInfo>>>,
    pub pkg_cache_gen: std::sync::atomic::AtomicU64,
    /// Names and title words of each project's bibliography, accepted by the spell checker.
    pub bib_words: crate::bibwords::BibWordsCache,
    pub resource_dir: RwLock<Option<PathBuf>>,
    /// Live collaboration sessions (collab/).
    pub collab: crate::collab::Manager,
}

impl AppState {
    pub fn new() -> Self {
        AppState {
            settings: SettingsStore::load(),
            distro: RwLock::new(None),
            distro_checked: RwLock::new(false),
            distro_gen: std::sync::atomic::AtomicU64::new(1),
            compiles: Mutex::new(HashMap::new()),
            compile_seq: std::sync::atomic::AtomicU64::new(1),
            compile_locks: Mutex::new(HashMap::new()),
            clean_seq: Mutex::new(HashMap::new()),
            history_locks: Mutex::new(HashMap::new()),
            history_baselined: Mutex::new(HashMap::new()),
            lock_touched: Mutex::new(HashMap::new()),
            fmt_building: Mutex::new(HashSet::new()),
            synctex_cache: Mutex::new(HashMap::new()),
            linter: once_cell::sync::OnceCell::new(),
            watcher: Mutex::new(WatchState::default()),
            ai_cancels: Mutex::new(HashMap::new()),
            pkg_cache: Mutex::new(None),
            pkg_cache_gen: std::sync::atomic::AtomicU64::new(1),
            bib_words: Default::default(),
            resource_dir: RwLock::new(None),
            collab: Default::default(),
        }
    }

    pub fn compile_lock(&self, project_root: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let key = crate::util::path_key(project_root);
        self.compile_locks
            .lock()
            .entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    pub fn history_lock(&self, project_root: &Path) -> Arc<Mutex<()>> {
        let key = crate::util::path_key(project_root);
        self.history_locks
            .lock()
            .entry(key)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    pub fn bump_clean_seq(&self, project_root: &Path) -> u64 {
        let key = crate::util::path_key(project_root);
        let mut g = self.clean_seq.lock();
        let v = g.entry(key).or_insert(0);
        *v += 1;
        *v
    }

    pub fn clean_seq(&self, project_root: &Path) -> u64 {
        let key = crate::util::path_key(project_root);
        self.clean_seq.lock().get(&key).copied().unwrap_or(0)
    }

    pub fn invalidate_pkg_cache(&self) {
        self.pkg_cache_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.pkg_cache.lock() = None;
    }

    pub fn pkg_cache_gen(&self) -> u64 {
        self.pkg_cache_gen.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn set_pkg_cache_if_current(&self, gen: u64, pkgs: Vec<crate::tex::packages::PackageInfo>) {
        let mut guard = self.pkg_cache.lock();
        if self.pkg_cache_gen.load(std::sync::atomic::Ordering::SeqCst) == gen {
            *guard = Some(pkgs);
        }
    }

    pub fn invalidate_distro(&self) {
        self.distro_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.distro_checked.write() = false;
        self.invalidate_pkg_cache();
    }

    /// The detected TeX distribution (detected lazily, cached).
    pub fn distro(&self) -> Option<TexDistro> {
        if !*self.distro_checked.read() {
            return self.refresh_distro();
        }
        self.distro.read().clone()
    }

    pub fn refresh_distro(&self) -> Option<TexDistro> {
        let gen = self.distro_gen.load(std::sync::atomic::Ordering::SeqCst);
        self.invalidate_pkg_cache();
        let o = self.settings.str_at("/tex/binDir").filter(|s| !s.trim().is_empty()).map(PathBuf::from);
        let d = crate::tex::distro::detect(o.as_deref());
        let mut dg = self.distro.write();
        let mut cg = self.distro_checked.write();
        if self.distro_gen.load(std::sync::atomic::Ordering::SeqCst) == gen {
            *dg = d.clone();
            *cg = true;
            d
        } else {
            // Invalidated while detection was in flight; do not overwrite with stale state.
            dg.clone()
        }
    }

    pub fn linter(&self) -> &vt_lint::Linter {
        self.linter.get_or_init(vt_lint::Linter::new)
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tex::packages::PackageInfo;

    #[test]
    fn pkg_cache_generation_drops_stale_writes() {
        let st = AppState::new();
        let g1 = st.pkg_cache_gen();
        st.invalidate_pkg_cache();
        let g2 = st.pkg_cache_gen();
        assert_ne!(g1, g2);
        // Stale write with g1 must be ignored.
        st.set_pkg_cache_if_current(g1, vec![PackageInfo { name: "stale".into(), description: "".into(), installed: true }]);
        assert!(st.pkg_cache.lock().is_none());
        // Current write with g2 succeeds.
        st.set_pkg_cache_if_current(g2, vec![PackageInfo { name: "fresh".into(), description: "".into(), installed: true }]);
        assert_eq!(st.pkg_cache.lock().as_ref().unwrap()[0].name, "fresh");
    }
}
