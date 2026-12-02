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
    /// project key -> cancel sender of the running compile
    pub compiles: Mutex<HashMap<String, (u64, watch::Sender<bool>)>>,
    pub compile_seq: std::sync::atomic::AtomicU64,
    pub compile_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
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
    /// Names and title words of each project's bibliography, accepted by the spell checker.
    pub bib_words: crate::bibwords::BibWordsCache,
    pub resource_dir: RwLock<Option<PathBuf>>,
}

impl AppState {
    pub fn new() -> Self {
        AppState {
            settings: SettingsStore::load(),
            distro: RwLock::new(None),
            distro_checked: RwLock::new(false),
            compiles: Mutex::new(HashMap::new()),
            compile_seq: std::sync::atomic::AtomicU64::new(1),
            compile_locks: Mutex::new(HashMap::new()),
            history_locks: Mutex::new(HashMap::new()),
            history_baselined: Mutex::new(HashMap::new()),
            lock_touched: Mutex::new(HashMap::new()),
            fmt_building: Mutex::new(HashSet::new()),
            synctex_cache: Mutex::new(HashMap::new()),
            linter: once_cell::sync::OnceCell::new(),
            watcher: Mutex::new(WatchState::default()),
            ai_cancels: Mutex::new(HashMap::new()),
            pkg_cache: Mutex::new(None),
            bib_words: Default::default(),
            resource_dir: RwLock::new(None),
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

    pub fn invalidate_distro(&self) {
        *self.distro_checked.write() = false;
        *self.pkg_cache.lock() = None;
    }

    /// The detected TeX distribution (detected lazily, cached).
    pub fn distro(&self) -> Option<TexDistro> {
        if !*self.distro_checked.read() {
            self.refresh_distro();
        }
        self.distro.read().clone()
    }

    pub fn refresh_distro(&self) -> Option<TexDistro> {
        let o = self.settings.str_at("/tex/binDir").filter(|s| !s.trim().is_empty()).map(PathBuf::from);
        let d = crate::tex::distro::detect(o.as_deref());
        *self.distro.write() = d.clone();
        *self.distro_checked.write() = true;
        d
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
