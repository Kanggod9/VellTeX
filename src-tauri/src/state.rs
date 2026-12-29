//! Shared application state held by Tauri.

use crate::settings::SettingsStore;
use crate::tex::distro::TexDistro;
use crate::tex::sandbox::{self, DockerStatus, SandboxError};
use crate::trust::{self, TrustStore};
use crate::watcher::WatchState;
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Instant, SystemTime};
use tokio::sync::watch;

#[derive(Default)]
struct DistroProbes {
    first: Arc<OnceLock<()>>,
    started: u64,
    published: u64,
}

pub struct AppState {
    pub settings: SettingsStore,
    pub distro: RwLock<Option<TexDistro>>,
    pub distro_checked: RwLock<bool>,
    pub distro_gen: std::sync::atomic::AtomicU64,
    /// Share the first tool probe between the startup worker, dashboard and compiler.
    /// Each settings generation has its own gate so a stale probe cannot block a new one.
    distro_probe: Mutex<DistroProbes>,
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
    /// Which projects are known to be safe.
    pub trust: TrustStore,
    /// The checked sandbox and its image name, until something about Docker changes.
    sandbox: Mutex<Option<(String, TexDistro)>>,
}

impl AppState {
    pub fn new() -> Self {
        AppState {
            settings: SettingsStore::load(),
            distro: RwLock::new(None),
            distro_checked: RwLock::new(false),
            distro_gen: std::sync::atomic::AtomicU64::new(1),
            distro_probe: Mutex::default(),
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
            trust: TrustStore::load(),
            sandbox: Mutex::new(None),
        }
    }

    pub fn sandbox_mode(&self) -> trust::Mode {
        trust::Mode::parse(self.settings.str_at("/sandbox/mode").as_deref())
    }

    pub fn sandbox_image(&self) -> String {
        self.settings.str_at("/sandbox/image").filter(|s| !s.trim().is_empty()).unwrap_or_else(|| sandbox::DEFAULT_IMAGE.into())
    }

    /// Whether a project compiles in the sandbox, and why.
    pub fn sandbox_decision(&self, project_root: &Path) -> trust::Decision {
        trust::decide(self.sandbox_mode(), self.trust.get(project_root), self.collab.is_shared(project_root))
    }

    /// Look at Docker again.
    pub fn docker_status(&self) -> DockerStatus {
        let image = self.sandbox_image();
        let (status, distro) = sandbox::detect(&image);
        *self.sandbox.lock() = distro.map(|d| (image, d));
        status
    }

    /// The distribution to compile with in the sandbox. Fails when it is not ready; callers must not
    /// compile locally instead.
    pub fn sandbox_distro(&self) -> anyhow::Result<TexDistro> {
        let image = self.sandbox_image();
        let cached = |s: &Self| s.sandbox.lock().as_ref().filter(|(i, _)| *i == image).map(|(_, d)| d.clone());
        if let Some(d) = cached(self) {
            return Ok(d);
        }
        let status = self.docker_status();
        cached(self).ok_or_else(|| SandboxError(status.problem()).into())
    }

    pub fn invalidate_sandbox(&self) {
        *self.sandbox.lock() = None;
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
        {
            let mut probe = self.distro_probe.lock();
            self.distro_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.distro_checked.write() = false;
            probe.first = Arc::default();
        }
        self.invalidate_pkg_cache();
    }

    /// The detected TeX distribution (detected lazily, cached).
    pub fn distro(&self) -> Option<TexDistro> {
        self.distro_with(|| self.detect_distro())
    }

    fn distro_with(&self, mut detect: impl FnMut() -> Option<TexDistro>) -> Option<TexDistro> {
        loop {
            // Read both fields in publication order. If the settings changed
            // while we waited, join the new gate instead of using the old bin.
            {
                let distro = self.distro.read();
                if *self.distro_checked.read() {
                    return distro.clone();
                }
            }
            let (probe, gen) = {
                let probe = self.distro_probe.lock();
                (probe.first.clone(), self.distro_gen.load(std::sync::atomic::Ordering::SeqCst))
            };
            // Only wait on the gate, never hold the cache or settings locks during a probe.
            probe.get_or_init(|| {
                if !*self.distro_checked.read() {
                    self.probe_distro(gen, &mut detect);
                }
            });
        }
    }

    fn detect_distro(&self) -> Option<TexDistro> {
        let o = self.settings.str_at("/tex/binDir").filter(|s| !s.trim().is_empty()).map(PathBuf::from);
        crate::tex::distro::detect(o.as_deref())
    }

    pub fn refresh_distro(&self) -> Option<TexDistro> {
        // An explicit refresh must always run a fresh detection.
        let gen = self.distro_gen.load(std::sync::atomic::Ordering::SeqCst);
        self.probe_distro(gen, || self.detect_distro())
    }

    fn probe_distro(&self, gen: u64, detect: impl FnOnce() -> Option<TexDistro>) -> Option<TexDistro> {
        let ticket = {
            let mut probes = self.distro_probe.lock();
            probes.started += 1;
            probes.started
        };
        self.invalidate_pkg_cache();
        let d = detect();
        let mut probes = self.distro_probe.lock();
        let mut dg = self.distro.write();
        let mut cg = self.distro_checked.write();
        if self.distro_gen.load(std::sync::atomic::Ordering::SeqCst) == gen && ticket > probes.published {
            probes.published = ticket;
            // A package listing may have used an earlier result while this
            // probe ran. Retire it before publishing the replacement.
            if *cg {
                self.invalidate_pkg_cache();
            }
            *dg = d.clone();
            *cg = true;
            d
        } else {
            // Settings changed or a newer refresh finished while we were detecting.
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

    fn fixture(name: &str) -> TexDistro {
        TexDistro {
            kind: "texlive".into(), name: name.into(), version_line: String::new(),
            bin_dir: PathBuf::new(), root: None, bundled: false, tools: Default::default(),
            texmf_local: None, system_packaged: false, sandbox: None,
        }
    }

    #[test]
    fn concurrent_first_detection_runs_once_even_when_tex_is_missing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let st = AppState::new();
        let start = std::sync::Barrier::new(8);
        let calls = AtomicUsize::new(0);
        for expected in [Some("one"), None, Some("two")] {
            st.invalidate_distro();
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        start.wait();
                        let found = st.distro_with(|| {
                            calls.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(10));
                            expected.map(fixture)
                        });
                        assert_eq!(found.as_ref().map(|d| d.name.as_str()), expected);
                    });
                }
            });
            assert_eq!(calls.swap(0, Ordering::SeqCst), 1);
            let cached = st.distro_with(|| panic!("unexpected detection"));
            assert_eq!(cached.as_ref().map(|d| d.name.as_str()), expected);
        }
    }

    #[test]
    fn changed_bin_does_not_queue_behind_or_publish_a_stale_probe() {
        use std::sync::mpsc::channel;
        let st = AppState::new();
        let (started, wait) = channel();
        let (finish, hold) = channel();
        let state = &st;
        std::thread::scope(|scope| {
            let old = scope.spawn(move || state.distro_with(|| {
                started.send(()).unwrap();
                hold.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                Some(fixture("stale"))
            }));
            wait.recv().unwrap();
            st.invalidate_distro();
            assert_eq!(st.distro_with(|| Some(fixture("current"))).unwrap().name, "current");
            finish.send(()).unwrap();
            assert_eq!(old.join().unwrap().unwrap().name, "current");
        });
        let gen = st.distro_gen.load(std::sync::atomic::Ordering::SeqCst);
        st.probe_distro(gen, || Some(fixture("explicit")));
        assert_eq!(st.distro_with(|| panic!("unexpected detection")).unwrap().name, "explicit");
    }

    #[test]
    fn late_startup_probe_cannot_replace_a_completed_refresh() {
        for refreshed in [Some("newer"), None] {
            let st = AppState::new();
            let gen = st.distro_gen.load(std::sync::atomic::Ordering::SeqCst);
            let result = st.distro_with(|| {
                st.probe_distro(gen, || refreshed.map(fixture));
                Some(fixture("older"))
            });
            assert_eq!(result.as_ref().map(|d| d.name.as_str()), refreshed);
            let cached = st.distro_with(|| panic!("refresh was lost"));
            assert_eq!(cached.as_ref().map(|d| d.name.as_str()), refreshed);
        }
    }

    #[test]
    fn lone_probe_retries_when_its_settings_changed_during_detection() {
        let st = AppState::new();
        let mut count = 0;
        let current = st.distro_with(|| {
            count += 1;
            if count == 1 {
                st.invalidate_distro();
                Some(fixture("stale"))
            } else {
                Some(fixture("current"))
            }
        });
        assert_eq!(count, 2);
        assert_eq!(current.unwrap().name, "current");
    }

    #[test]
    fn refresh_drops_package_lists_from_an_overlapping_lazy_probe() {
        use std::sync::mpsc::channel;
        let st = AppState::new();
        let state = &st;
        let (started, wait) = channel();
        let (finish, hold) = channel();
        std::thread::scope(|scope| {
            let first = scope.spawn(move || state.distro_with(|| {
                started.send(()).unwrap();
                hold.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                Some(fixture("first"))
            }));
            wait.recv().unwrap();
            let gen = st.distro_gen.load(std::sync::atomic::Ordering::SeqCst);
            let mut listing = 0;
            let refreshed = st.probe_distro(gen, || {
                // pkg_installed takes the generation before it joins the first probe.
                listing = st.pkg_cache_gen();
                finish.send(()).unwrap();
                let d = st.distro_with(|| panic!("duplicated the first probe")).unwrap();
                assert_eq!(d.name, "first");
                st.set_pkg_cache_if_current(listing, vec![PackageInfo {
                    name: "first-only".into(), description: String::new(), installed: true,
                }]);
                assert!(st.pkg_cache.lock().is_some());
                Some(fixture("refreshed"))
            });
            first.join().unwrap();
            assert_eq!(refreshed.unwrap().name, "refreshed");
            assert!(st.pkg_cache.lock().is_none());
            // A list which finished later must not repopulate the old cache either.
            st.set_pkg_cache_if_current(listing, Vec::new());
            assert!(st.pkg_cache.lock().is_none());
        });
    }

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
