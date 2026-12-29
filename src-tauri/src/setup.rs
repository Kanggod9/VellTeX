//! Guided setup: one-click installs of TeX Live (official network installer from CTAN) and Pandoc
//! (official GitHub release), on Windows, macOS and Linux, without admin rights.
//!
//! * By default TeX Live goes to `local_dir()/texlive` (TEXDIR, portable mode) and Pandoc to
//!   `local_dir()/tools/pandoc/pandoc[.exe]`. The user may choose other folders (settings
//!   `setup.texliveDir` / `setup.pandocDir`, see [`setup_choose_dir`]). After a successful install the
//!   settings `tex.binDir` / `docx.pandocPath` point at the result, wherever it is.
//! * Progress is reported with `setup-progress` events (see [`SetupProgress`]).
//! * Security: HTTPS only, fixed hosts (redirects are checked too), size caps on downloads and
//!   extraction, SHA-256 verification of the Pandoc asset against GitHub's `digest`, SHA-512
//!   verification of the TeX Live installer against the `.sha512` file of the same mirror, safe
//!   archive extraction (no `..`, absolute paths or links), no shell interpolation of user data.

use crate::state::AppState;
use crate::tex::sandbox::{self, DockerStatus};
use crate::util::CmdResult;
use anyhow::{anyhow, bail, Context};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256, Sha512};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{Emitter, State};
use tokio::sync::watch;

type St<'a> = State<'a, Arc<AppState>>;

const USER_AGENT: &str = "VellTeX/0.1 (LaTeX editor)";
const PANDOC_RELEASE_API: &str = "https://api.github.com/repos/jgm/pandoc/releases/latest";
const PANDOC_DOWNLOAD_PREFIX: &str = "https://github.com/jgm/pandoc/releases/download/";
const TL_INSTALLER_WINDOWS: &str = "https://mirror.ctan.org/systems/texlive/tlnet/install-tl.zip";
const TL_INSTALLER_UNIX: &str = "https://mirror.ctan.org/systems/texlive/tlnet/install-tl-unx.tar.gz";

const MIB: u64 = 1024 * 1024;
const MAX_API_BYTES: u64 = 8 * MIB;
const MAX_CHECKSUM_BYTES: u64 = 64 * 1024;
const MAX_PANDOC_DOWNLOAD: u64 = 300 * MIB;
const MAX_PANDOC_BINARY: u64 = 800 * MIB;
const MAX_TL_DOWNLOAD: u64 = 300 * MIB;
const TL_EXTRACT_LIMITS: ExtractLimits = ExtractLimits { max_total: 1024 * MIB, max_entries: 50_000, max_file: 400 * MIB };
const LOG_TAIL_LINES: usize = 40;
const LOG_KEEP_LINES: usize = 400;

// ------------------------------------------------------------------------------------ status

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TexStatus {
    pub found: bool,
    pub kind: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub bin_dir: Option<String>,
    /// The distribution lives in VellTeX's own TeX Live folder (installed by this dialog).
    pub managed: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PandocStatus {
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub managed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallDirs {
    /// TEXDIR of a new TeX Live install.
    pub texlive: String,
    /// Path of the `pandoc[.exe]` a new Pandoc install creates.
    pub pandoc: String,
    /// The user chose these folders (they are not the defaults).
    pub texlive_custom: bool,
    pub pandoc_custom: bool,
    /// A caution about the TeX Live folder, e.g. that a cloud client syncs it.
    pub texlive_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningJobs {
    pub tex: bool,
    pub pandoc: bool,
    /// The sandbox's TeX Live image is being downloaded.
    pub docker: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupStatus {
    /// "windows" | "macos" | "linux"
    pub os: String,
    /// "x86_64" | "aarch64" | ...
    pub arch: String,
    pub tex: TexStatus,
    pub pandoc: PandocStatus,
    /// The TeX Live installer needs a system Perl (Unix only; Windows ships its own).
    pub perl_needed: bool,
    pub perl_found: bool,
    pub perl_path: Option<String>,
    pub install_dirs: InstallDirs,
    /// Free bytes on the volume that holds the install folder, when known.
    pub free_space: Option<u64>,
    /// The TeX Live install folder already exists and is not empty (a new install is refused).
    pub texlive_dir_in_use: bool,
    pub running: RunningJobs,
}

/// Root that holds `texlive/` and `tools/`. Debug builds honour `VELLTEX_SETUP_ROOT` for tests.
pub fn install_root() -> PathBuf {
    #[cfg(debug_assertions)]
    {
        if let Some(v) = std::env::var_os("VELLTEX_SETUP_ROOT") {
            let p = PathBuf::from(v);
            if p.is_absolute() {
                return p;
            }
        }
    }
    crate::util::local_dir()
}

pub fn texlive_dir(root: &Path) -> PathBuf {
    root.join("texlive")
}

pub fn pandoc_exe_name() -> &'static str {
    if cfg!(windows) {
        "pandoc.exe"
    } else {
        "pandoc"
    }
}

fn default_pandoc_dir_in(root: &Path) -> PathBuf {
    root.join("tools").join("pandoc")
}

/// Default TeX Live folder (TEXDIR) and Pandoc folder, used unless the user chose others.
pub fn default_texlive_dir() -> PathBuf {
    texlive_dir(&install_root())
}

pub fn default_pandoc_dir() -> PathBuf {
    default_pandoc_dir_in(&install_root())
}

const TEXLIVE_DIR_SETTING: &str = "/setup/texliveDir";
const PANDOC_DIR_SETTING: &str = "/setup/pandocDir";

fn chosen_dir(state: &AppState, pointer: &str) -> Option<PathBuf> {
    let s = state.settings.str_at(pointer)?;
    let p = PathBuf::from(s.trim());
    (p.is_absolute()).then_some(p)
}

/// Where a new TeX Live install goes (TEXDIR): the chosen folder, else the default.
pub fn texlive_install_dir(state: &AppState) -> PathBuf {
    chosen_dir(state, TEXLIVE_DIR_SETTING).unwrap_or_else(default_texlive_dir)
}

/// The folder a new Pandoc install puts `pandoc[.exe]` into: the chosen folder, else the default.
pub fn pandoc_install_dir(state: &AppState) -> PathBuf {
    chosen_dir(state, PANDOC_DIR_SETTING).unwrap_or_else(default_pandoc_dir)
}

/// The install folder for a folder the user picked: a `texlive` (or `pandoc`) folder inside it,
/// unless the picked folder already has that name. VellTeX never installs loose into a folder that
/// may hold other files (a failed TeX Live install removes its whole folder again).
pub fn install_dir_for_choice(picked: &Path, leaf: &str) -> PathBuf {
    let named = picked.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(leaf));
    if named {
        picked.to_path_buf()
    } else {
        picked.join(leaf)
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    crate::util::normalize_for_compare(a) == crate::util::normalize_for_compare(b)
}

/// Checks a folder chosen for an install (`kind`: "tex" | "pandoc"): a full path that the installer
/// accepts and that can be written without administrator rights. Returns a caution to show (e.g. a
/// cloud-synced folder) when the folder is usable.
pub fn check_install_dir(dir: &Path, kind: &str) -> anyhow::Result<Option<String>> {
    if !dir.is_absolute() {
        bail!("Choose a full folder path.");
    }
    if kind == "tex" {
        if let Some(p) = texdir_problem(&dir.to_string_lossy().replace('\\', "/")) {
            bail!(p);
        }
    }
    if dir.exists() && !dir.is_dir() {
        bail!("{} is a file, not a folder.", dir.display());
    }
    // The install creates `dir` (if needed) inside its nearest existing parent: try exactly that.
    let existing = dir.ancestors().find(|a| a.is_dir()).ok_or_else(|| anyhow!("{} is on a drive that is not available.", dir.display()))?;
    if let Err(e) = probe_writable(existing) {
        bail!("VellTeX cannot write to {} ({e}). It may need administrator rights: choose a folder in your user folder or on another drive.", existing.display());
    }
    Ok(if kind == "tex" { sync_warning(dir) } else { None })
}

fn probe_writable(dir: &Path) -> std::io::Result<()> {
    static PROBE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = PROBE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let probe = dir.join(format!(".velltex-write-test-{}-{seq}", std::process::id()));
    std::fs::create_dir(&probe)?;
    let r = std::fs::write(probe.join("test"), b"ok");
    let _ = std::fs::remove_file(probe.join("test"));
    let _ = std::fs::remove_dir(&probe);
    r
}

/// A caution when `dir` lies in a folder that a cloud client syncs: TeX Live has about 100,000
/// files, which such clients handle slowly and may lock while the installer writes them.
pub fn sync_warning(dir: &Path) -> Option<String> {
    let mut service: Option<&str> = None;
    if cfg!(windows) {
        for var in ["OneDrive", "OneDriveCommercial", "OneDriveConsumer"] {
            if let Some(root) = std::env::var_os(var).filter(|v| !v.is_empty()) {
                if crate::util::is_within_dir(Path::new(&root), dir, true) {
                    service = Some("OneDrive");
                }
            }
        }
    }
    if service.is_none() {
        service = dir.components().filter_map(|c| c.as_os_str().to_str()).find_map(|c| {
            let l = c.to_lowercase();
            if l.starts_with("onedrive") {
                Some("OneDrive")
            } else if l == "dropbox" || l.starts_with("dropbox (") {
                Some("Dropbox")
            } else if l == "google drive" || l == "googledrive" || l == "my drive" {
                Some("Google Drive")
            } else if l == "icloud drive" || l == "mobile documents" || l == "icloud~com~apple~clouddocs" {
                Some("iCloud Drive")
            } else {
                None
            }
        });
    }
    service.map(|s| format!("{s} syncs this folder. TeX Live has about 100,000 files: syncing them is slow and can disturb the installation, so a folder outside {s} is better."))
}

/// Marker for an unfinished TeX Live install, in VellTeX's own folder `state_dir`. It names the
/// TEXDIR being installed (`TEXDIR=` line), which is removed again if the install does not finish.
fn incomplete_marker(state_dir: &Path) -> PathBuf {
    state_dir.join(".texlive-install-incomplete")
}

const MARKER_TEXDIR: &str = "TEXDIR=";

/// Whether the unfinished-install marker names `texdir`. A marker without a `TEXDIR=` line (written
/// before folders could be chosen) means the default folder next to it.
fn marker_names(state_dir: &Path, texdir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(incomplete_marker(state_dir)) else { return false };
    let named = text.lines().find_map(|l| l.strip_prefix(MARKER_TEXDIR)).map(PathBuf::from).unwrap_or_else(|| texlive_dir(state_dir));
    same_path(&named, texdir)
}

pub fn os_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// Perl for the TeX Live installer on Unix.
pub fn find_perl() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    for c in ["/usr/bin/perl", "/usr/local/bin/perl", "/opt/homebrew/bin/perl", "/bin/perl"] {
        let p = Path::new(c);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    crate::util::which("perl")
}

fn dir_non_empty(p: &Path) -> bool {
    std::fs::read_dir(p).map(|mut d| d.next().is_some()).unwrap_or(false)
}

/// Free space on the volume holding `path` (or its nearest existing ancestor).
pub fn free_space(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|a| a.exists())?.to_path_buf();
    let existing = std::fs::canonicalize(&existing).unwrap_or(existing);
    let target = crate::util::normalize_for_compare(&existing);
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut best: Option<(usize, u64)> = None;
    for d in disks.list() {
        let mp = crate::util::normalize_for_compare(d.mount_point());
        let matches = mp.is_empty() || target == mp || target.starts_with(&format!("{mp}/"));
        if matches && best.map(|(l, _)| mp.len() >= l).unwrap_or(true) {
            best = Some((mp.len(), d.available_space()));
        }
    }
    best.map(|(_, b)| b)
}

fn is_inside(base: &Path, p: &Path) -> bool {
    crate::util::is_within_dir(base, p, true)
}

pub fn compute_status(state: &AppState) -> SetupStatus {
    let root = install_root();
    let tl_dir = texlive_install_dir(state);
    let pd_dir = pandoc_install_dir(state);
    let (tl_default, pd_default) = (default_texlive_dir(), default_pandoc_dir());
    let tex = match state.distro() {
        Some(d) => TexStatus {
            found: true,
            kind: Some(d.kind.clone()),
            name: Some(d.name.clone()),
            version: Some(d.version_line.clone()),
            bin_dir: Some(d.bin_dir.to_string_lossy().to_string()),
            managed: is_inside(&tl_dir, &d.bin_dir) || is_inside(&tl_default, &d.bin_dir),
        },
        None => TexStatus::default(),
    };
    let setting = state.settings.str_at("/docx/pandocPath").unwrap_or_default();
    let pandoc = match crate::docx::find_pandoc(&setting) {
        Some(p) => {
            let version = crate::docx::pandoc_version(&p);
            PandocStatus {
                found: version.is_some(),
                managed: is_inside(&pd_dir, &p) || is_inside(&pd_default, &p),
                path: Some(p.to_string_lossy().to_string()),
                version,
            }
        }
        None => PandocStatus::default(),
    };
    let perl = find_perl();
    let running = {
        let j = JOBS.lock();
        RunningJobs { tex: j.contains_key("tex"), pandoc: j.contains_key("pandoc"), docker: j.contains_key("docker") }
    };
    SetupStatus {
        os: os_name().into(),
        arch: std::env::consts::ARCH.into(),
        tex,
        pandoc,
        perl_needed: !cfg!(windows),
        perl_found: cfg!(windows) || perl.is_some(),
        perl_path: perl.map(|p| p.to_string_lossy().to_string()),
        install_dirs: InstallDirs {
            texlive: tl_dir.to_string_lossy().to_string(),
            pandoc: pd_dir.join(pandoc_exe_name()).to_string_lossy().to_string(),
            texlive_custom: !same_path(&tl_dir, &tl_default),
            pandoc_custom: !same_path(&pd_dir, &pd_default),
            texlive_warning: sync_warning(&tl_dir),
        },
        free_space: free_space(&tl_dir),
        texlive_dir_in_use: dir_non_empty(&tl_dir) && !marker_names(&root, &tl_dir) && !running.tex,
        running,
    }
}

// ------------------------------------------------------------------------------------ progress

/// Payload of the `setup-progress` event.
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SetupProgress {
    /// "tex" | "pandoc" | "docker"
    pub kind: String,
    /// "download" | "extract" | "install" | "verify" | "done" | "error" | "cancelled"
    pub phase: String,
    /// 0–100 within the current phase, when known.
    pub percent: Option<f64>,
    pub message: String,
    /// Last lines of the installer output (TeX Live).
    pub log_tail: Vec<String>,
    /// Package being installed (TeX Live).
    pub package: Option<String>,
    /// "123/4567" (TeX Live packages).
    pub step: Option<String>,
    /// Estimated seconds left, when known.
    pub eta_secs: Option<u64>,
}

pub type Reporter = Arc<dyn Fn(SetupProgress) + Send + Sync>;

#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cancelled")
    }
}
impl std::error::Error for Cancelled {}

pub fn is_cancelled(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Cancelled>().is_some()
}

/// One running install: reports progress, keeps a log tail, watches for cancellation.
pub struct Job {
    kind: &'static str,
    report: Reporter,
    cancel: watch::Receiver<bool>,
    log: Mutex<VecDeque<String>>,
    last_emit: Mutex<Option<Instant>>,
}

impl Job {
    pub fn new(kind: &'static str, report: Reporter, cancel: watch::Receiver<bool>) -> Self {
        Job { kind, report, cancel, log: Mutex::new(VecDeque::new()), last_emit: Mutex::new(None) }
    }

    pub fn cancelled(&self) -> bool {
        *self.cancel.borrow()
    }

    fn check(&self) -> anyhow::Result<()> {
        if self.cancelled() {
            return Err(Cancelled.into());
        }
        Ok(())
    }

    pub fn push_log(&self, line: &str) {
        let mut l = self.log.lock();
        l.push_back(line.to_string());
        while l.len() > LOG_KEEP_LINES {
            l.pop_front();
        }
    }

    pub fn tail(&self, n: usize) -> Vec<String> {
        let l = self.log.lock();
        l.iter().skip(l.len().saturating_sub(n)).cloned().collect()
    }

    pub fn emit(&self, mut p: SetupProgress) {
        p.kind = self.kind.to_string();
        if p.log_tail.is_empty() {
            p.log_tail = self.tail(LOG_TAIL_LINES);
        }
        *self.last_emit.lock() = Some(Instant::now());
        (self.report)(p);
    }

    /// Emit at most ~4 times per second.
    pub fn emit_throttled(&self, p: SetupProgress) {
        let due = self.last_emit.lock().map(|t| t.elapsed() >= Duration::from_millis(250)).unwrap_or(true);
        if due {
            self.emit(p);
        }
    }

    fn phase(&self, phase: &str, percent: Option<f64>, message: impl Into<String>) {
        self.emit(SetupProgress { phase: phase.into(), percent, message: message.into(), ..Default::default() });
    }
}

/// Resolves when cancellation is requested (never, if the sender is gone).
async fn wait_cancel(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

// ------------------------------------------------------------------------------------ jobs

static JOBS: Lazy<Mutex<HashMap<&'static str, watch::Sender<bool>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

struct JobSlot(&'static str);
impl Drop for JobSlot {
    fn drop(&mut self) {
        JOBS.lock().remove(self.0);
    }
}

fn claim_job(kind: &'static str) -> anyhow::Result<(JobSlot, watch::Receiver<bool>)> {
    let mut jobs = JOBS.lock();
    if jobs.contains_key(kind) {
        bail!(
            "An installation of {} is already running.",
            match kind {
                "tex" => "TeX Live",
                "docker" => "the sandbox",
                _ => "Pandoc",
            }
        );
    }
    let (tx, rx) = watch::channel(false);
    jobs.insert(kind, tx);
    Ok((JobSlot(kind), rx))
}

fn job_kind(kind: &str) -> anyhow::Result<&'static str> {
    match kind {
        "tex" => Ok("tex"),
        "pandoc" => Ok("pandoc"),
        "docker" => Ok("docker"),
        _ => bail!("unknown setup kind: {kind}"),
    }
}

// ------------------------------------------------------------------------------------ HTTP

/// Hosts a request may be redirected to, depending on where the chain started.
pub fn redirect_host_allowed(origin: &str, host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    match origin {
        "api.github.com" | "github.com" => matches!(
            host.as_str(),
            "github.com"
                | "api.github.com"
                | "codeload.github.com"
                | "objects.githubusercontent.com"
                | "release-assets.githubusercontent.com"
                | "github-releases.githubusercontent.com"
        ),
        // The CTAN redirector sends us to one of its (many) HTTPS mirrors: any public DNS name.
        "mirror.ctan.org" => {
            host.contains('.')
                && host.parse::<std::net::IpAddr>().is_err()
                && !host.starts_with('[')
                && host != "localhost"
                && !host.ends_with(".localhost")
                && !host.ends_with(".local")
                && !host.ends_with(".internal")
        }
        _ => false,
    }
}

/// The first URL of every request must be HTTPS on one of these hosts.
fn initial_url_allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && matches!(url.host_str(), Some("api.github.com" | "github.com" | "mirror.ctan.org"))
}

fn client() -> &'static reqwest::Client {
    static CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("too many redirects");
            }
            if attempt.url().scheme() != "https" {
                return attempt.error("refusing a redirect to a non-HTTPS address");
            }
            let origin = attempt.previous().first().and_then(|u| u.host_str()).unwrap_or("").to_string();
            let host = attempt.url().host_str().unwrap_or("").to_string();
            if redirect_host_allowed(&origin, &host) {
                attempt.follow()
            } else {
                attempt.error(format!("refusing a redirect to {host}"))
            }
        });
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .https_only(true)
            .redirect(policy)
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(90))
            .build()
            .unwrap_or_default()
    });
    &CLIENT
}

async fn send(job: &Job, req: reqwest::RequestBuilder) -> anyhow::Result<reqwest::Response> {
    let mut c = job.cancel.clone();
    tokio::select! {
        r = req.send() => {
            let resp = r?;
            if !resp.status().is_success() {
                let code = resp.status();
                if code.as_u16() == 403 || code.as_u16() == 429 {
                    bail!("The server refused the request ({code}). If this is GitHub, its rate limit for anonymous requests may be exhausted; try again in an hour.");
                }
                bail!("Download failed: {} returned {code}", resp.url());
            }
            Ok(resp)
        }
        _ = wait_cancel(&mut c) => Err(Cancelled.into()),
    }
}

fn parse_url(url: &str) -> anyhow::Result<reqwest::Url> {
    let u = reqwest::Url::parse(url).with_context(|| format!("invalid URL: {url}"))?;
    if !initial_url_allowed(&u) {
        bail!("refusing to download from {url}");
    }
    Ok(u)
}

/// Small download fully into memory (API responses, checksum files).
async fn fetch_small(job: &Job, url: &str, max: u64, accept: &str) -> anyhow::Result<(reqwest::Url, Vec<u8>)> {
    let u = parse_url(url)?;
    fetch_small_url(job, u, max, accept).await
}

async fn fetch_small_url(job: &Job, u: reqwest::Url, max: u64, accept: &str) -> anyhow::Result<(reqwest::Url, Vec<u8>)> {
    let mut req = client().get(u).header(reqwest::header::ACCEPT, accept);
    if accept.contains("github") {
        req = req.header("X-GitHub-Api-Version", "2022-11-28");
    }
    let mut resp = send(job, req).await?;
    let final_url = resp.url().clone();
    if resp.content_length().map(|l| l > max).unwrap_or(false) {
        bail!("response from {final_url} is too large");
    }
    let mut out = Vec::new();
    let mut c = job.cancel.clone();
    loop {
        let chunk = tokio::select! {
            ch = resp.chunk() => ch?,
            _ = wait_cancel(&mut c) => return Err(Cancelled.into()),
        };
        let Some(chunk) = chunk else { break };
        out.extend_from_slice(&chunk);
        if out.len() as u64 > max {
            bail!("response from {final_url} is too large");
        }
    }
    Ok((final_url, out))
}

pub struct Downloaded {
    pub final_url: reqwest::Url,
    pub bytes: u64,
    pub sha256: String,
    pub sha512: String,
}

/// Stream a download to `dest` with progress events, a size cap and SHA-256/512 hashing.
async fn download(job: &Job, url: &str, dest: &Path, max: u64, label: &str) -> anyhow::Result<Downloaded> {
    use tokio::io::AsyncWriteExt;
    let u = parse_url(url)?;
    job.phase("download", Some(0.0), format!("Downloading {label}…"));
    let mut resp = send(job, client().get(u)).await?;
    let final_url = resp.url().clone();
    let total = resp.content_length();
    if total.map(|t| t > max).unwrap_or(false) {
        bail!("{label} is larger than expected ({} MB); refusing to download it", total.unwrap_or(0) / MIB);
    }
    let mut file = tokio::fs::File::create(dest).await.with_context(|| format!("cannot create {}", dest.display()))?;
    let mut h256 = Sha256::new();
    let mut h512 = Sha512::new();
    let mut bytes: u64 = 0;
    let mut c = job.cancel.clone();
    loop {
        let chunk = tokio::select! {
            ch = resp.chunk() => ch.with_context(|| format!("download of {label} failed"))?,
            _ = wait_cancel(&mut c) => return Err(Cancelled.into()),
        };
        let Some(chunk) = chunk else { break };
        bytes += chunk.len() as u64;
        if bytes > max {
            bail!("{label} is larger than expected; download stopped");
        }
        h256.update(&chunk);
        h512.update(&chunk);
        file.write_all(&chunk).await?;
        let percent = total.filter(|t| *t > 0).map(|t| (bytes as f64 / t as f64 * 100.0).min(100.0));
        let msg = match total {
            Some(t) => format!("Downloading {label}… {:.1} of {:.1} MB", bytes as f64 / MIB as f64, t as f64 / MIB as f64),
            None => format!("Downloading {label}… {:.1} MB", bytes as f64 / MIB as f64),
        };
        job.emit_throttled(SetupProgress { phase: "download".into(), percent, message: msg, ..Default::default() });
    }
    file.flush().await?;
    drop(file);
    if let Some(t) = total {
        if bytes != t {
            bail!("download of {label} was incomplete ({bytes} of {t} bytes)");
        }
    }
    Ok(Downloaded { final_url, bytes, sha256: hex(&h256.finalize()), sha512: hex(&h512.finalize()) })
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Parse GitHub's asset digest (`"sha256:<64 hex>"`) into lowercase hex.
pub fn parse_sha256_digest(d: &str) -> Option<String> {
    let (algo, h) = d.trim().split_once(':')?;
    if !algo.eq_ignore_ascii_case("sha256") || h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(h.to_ascii_lowercase())
}

/// Parse a CTAN `*.sha512` file (`"<128 hex>  install-tl.zip"`).
pub fn parse_sha512_file(text: &str) -> Option<String> {
    let h = text.split_whitespace().next()?;
    if h.len() != 128 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(h.to_ascii_lowercase())
}

/// Constant-ish-time comparison of two hex digests (case-insensitive).
pub fn digest_matches(expected: &str, actual: &str) -> bool {
    let a = expected.trim().to_ascii_lowercase();
    let b = actual.trim().to_ascii_lowercase();
    a.len() == b.len() && !a.is_empty() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ------------------------------------------------------------------------------------ temp dirs

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> anyhow::Result<Self> {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = std::env::temp_dir().join(format!("velltex-setup-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(std::env::temp_dir()).ok();
        std::fs::create_dir(&p).with_context(|| format!("cannot create the temporary folder {}", p.display()))?;
        Ok(TempDir(p))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        remove_dir_all_retry(&self.0);
    }
}

fn remove_dir_all_retry(p: &Path) -> bool {
    for i in 0..8 {
        match std::fs::remove_dir_all(p) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => std::thread::sleep(Duration::from_millis(250 * (i + 1))),
        }
    }
    !p.exists()
}

// ------------------------------------------------------------------------------------ archives

#[derive(Debug, Clone, Copy)]
pub struct ExtractLimits {
    pub max_total: u64,
    pub max_entries: usize,
    pub max_file: u64,
}

/// A safe relative path from an archive entry name: no absolute paths, drive letters, `..`,
/// NUL bytes or colons (Windows alternate data streams). `None` means "reject".
pub fn safe_rel_path(name: &str) -> Option<PathBuf> {
    let n = name.replace('\\', "/");
    if n.starts_with('/') || n.contains('\0') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in n.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            p => {
                if p.contains(':') {
                    return None;
                }
                out.push(p);
            }
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn copy_capped(r: &mut dyn Read, w: &mut dyn Write, cap: u64) -> anyhow::Result<u64> {
    let n = std::io::copy(&mut r.take(cap + 1), w)?;
    if n > cap {
        bail!("archive entry is larger than allowed");
    }
    Ok(n)
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode & 0o755 | 0o600));
}
#[cfg(not(unix))]
fn set_mode(_p: &Path, _mode: u32) {}

/// Extract a whole zip into `dest` (which must exist), rejecting unsafe entries.
pub fn extract_zip_all(archive: &Path, dest: &Path, lim: &ExtractLimits, cancelled: &dyn Fn() -> bool) -> anyhow::Result<usize> {
    let f = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(f).context("the downloaded archive is not a valid zip file")?;
    if zip.len() > lim.max_entries {
        bail!("archive has too many entries");
    }
    let mut total: u64 = 0;
    let mut files = 0;
    for i in 0..zip.len() {
        if cancelled() {
            return Err(Cancelled.into());
        }
        let mut e = zip.by_index(i)?;
        let name = e.name()?.to_string();
        let Some(rel) = safe_rel_path(&name) else { bail!("unsafe path in archive: {name}") };
        if e.enclosed_name().is_none() {
            bail!("unsafe path in archive: {name}");
        }
        let out = dest.join(&rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if e.is_symlink() {
            bail!("links are not allowed in the archive: {name}");
        }
        if e.size() > lim.max_file {
            bail!("archive entry is too large: {name}");
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut w = std::fs::File::create(&out)?;
        let n = copy_capped(&mut e, &mut w, lim.max_file)?;
        total += n;
        if total > lim.max_total {
            bail!("archive is larger than allowed when extracted");
        }
        if let Some(mode) = e.unix_mode() {
            set_mode(&out, mode);
        }
        files += 1;
    }
    Ok(files)
}

/// Extract a whole `.tar.gz` stream into `dest`, rejecting unsafe entries. Links and special files
/// are rejected too.
pub fn extract_tar_gz_all(reader: impl Read, dest: &Path, lim: &ExtractLimits, cancelled: &dyn Fn() -> bool) -> anyhow::Result<usize> {
    let gz = flate2::read::GzDecoder::new(reader);
    let mut ar = tar::Archive::new(gz);
    let mut total: u64 = 0;
    let mut files = 0;
    let mut entries = 0usize;
    for e in ar.entries()? {
        if cancelled() {
            return Err(Cancelled.into());
        }
        let mut e = e?;
        entries += 1;
        if entries > lim.max_entries {
            bail!("archive has too many entries");
        }
        let name = String::from_utf8_lossy(&e.path_bytes()).to_string();
        let et = e.header().entry_type();
        if et.is_pax_global_extensions() || et.is_pax_local_extensions() || et.is_gnu_longname() || et.is_gnu_longlink() {
            continue;
        }
        let Some(rel) = safe_rel_path(&name) else { bail!("unsafe path in archive: {name}") };
        let out = dest.join(&rel);
        if et.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if !(et.is_file() || et == tar::EntryType::Continuous) {
            bail!("links and special files are not allowed in the archive: {name}");
        }
        let size = e.header().size()?;
        if size > lim.max_file {
            bail!("archive entry is too large: {name}");
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut w = std::fs::File::create(&out)?;
        let n = copy_capped(&mut e, &mut w, lim.max_file)?;
        total += n;
        if total > lim.max_total {
            bail!("archive is larger than allowed when extracted");
        }
        if let Ok(mode) = e.header().mode() {
            set_mode(&out, mode);
        }
        files += 1;
    }
    Ok(files)
}

/// Extract exactly one regular file whose last path component is `file_name` from a zip.
pub fn extract_single_from_zip(archive: &Path, file_name: &str, dest_file: &Path, max: u64) -> anyhow::Result<u64> {
    let f = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(f).context("the downloaded archive is not a valid zip file")?;
    let mut found: Option<usize> = None;
    for i in 0..zip.len() {
        let e = zip.by_index(i)?;
        let name = e.name()?.to_string();
        let Some(rel) = safe_rel_path(&name) else { continue };
        if e.is_dir() || e.is_symlink() || e.enclosed_name().is_none() {
            continue;
        }
        if rel.file_name().map(|n| n == file_name).unwrap_or(false) {
            if found.is_some() {
                bail!("the archive contains more than one {file_name}");
            }
            found = Some(i);
        }
    }
    let i = found.ok_or_else(|| anyhow!("{file_name} was not found in the archive"))?;
    let mut e = zip.by_index(i)?;
    if e.size() > max {
        bail!("{file_name} in the archive is larger than allowed");
    }
    let mut w = std::fs::File::create(dest_file)?;
    let n = copy_capped(&mut e, &mut w, max)?;
    w.flush()?;
    Ok(n)
}

/// Extract exactly one regular file whose last path component is `file_name` from a `.tar.gz`.
pub fn extract_single_from_tar_gz(reader: impl Read, file_name: &str, dest_file: &Path, max: u64) -> anyhow::Result<u64> {
    let gz = flate2::read::GzDecoder::new(reader);
    let mut ar = tar::Archive::new(gz);
    let mut written: Option<u64> = None;
    for e in ar.entries()? {
        let mut e = e?;
        let et = e.header().entry_type();
        if !(et.is_file() || et == tar::EntryType::Continuous) {
            continue;
        }
        let name = String::from_utf8_lossy(&e.path_bytes()).to_string();
        let Some(rel) = safe_rel_path(&name) else { continue };
        if rel.file_name().map(|n| n == file_name).unwrap_or(false) {
            if written.is_some() {
                bail!("the archive contains more than one {file_name}");
            }
            if e.header().size()? > max {
                bail!("{file_name} in the archive is larger than allowed");
            }
            let mut w = std::fs::File::create(dest_file)?;
            written = Some(copy_capped(&mut e, &mut w, max)?);
            w.flush()?;
        }
    }
    written.ok_or_else(|| anyhow!("{file_name} was not found in the archive"))
}

// ------------------------------------------------------------------------------------ Pandoc

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub digest: Option<String>,
}

/// Asset-name suffix of the Pandoc release for an OS/arch (`std::env::consts` values).
pub fn pandoc_asset_suffix(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        // Windows on ARM runs the x86_64 build through emulation.
        ("windows", "x86_64" | "aarch64") => Some("-windows-x86_64.zip"),
        ("macos", "aarch64") => Some("-arm64-macOS.zip"),
        ("macos", "x86_64") => Some("-x86_64-macOS.zip"),
        ("linux", "x86_64") => Some("-linux-amd64.tar.gz"),
        ("linux", "aarch64") => Some("-linux-arm64.tar.gz"),
        _ => None,
    }
}

fn safe_asset_name(n: &str) -> bool {
    !n.is_empty() && n.len() < 200 && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) && !n.starts_with('.')
}

/// Pick the Pandoc asset for this OS/arch from a GitHub "release" JSON object.
pub fn pick_pandoc_asset(release: &Value, os: &str, arch: &str) -> anyhow::Result<ReleaseAsset> {
    let suffix = pandoc_asset_suffix(os, arch).ok_or_else(|| anyhow!("Pandoc does not publish a build for {os} on {arch}. Install it with your package manager instead."))?;
    let assets = release.get("assets").and_then(|a| a.as_array()).ok_or_else(|| anyhow!("unexpected response from GitHub (no assets)"))?;
    for a in assets {
        let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if !name.starts_with("pandoc-") || !name.ends_with(suffix) {
            continue;
        }
        if !safe_asset_name(name) {
            bail!("unexpected asset name: {name}");
        }
        let url = a.get("browser_download_url").and_then(|v| v.as_str()).unwrap_or("");
        if !url.starts_with(PANDOC_DOWNLOAD_PREFIX) || !url.ends_with(&format!("/{name}")) {
            bail!("unexpected download address for {name}: {url}");
        }
        return Ok(ReleaseAsset {
            name: name.to_string(),
            url: url.to_string(),
            size: a.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
            digest: a.get("digest").and_then(|v| v.as_str()).map(|s| s.to_string()),
        });
    }
    bail!("The latest Pandoc release has no download for this system (*{suffix}).")
}

#[cfg(target_os = "macos")]
fn remove_quarantine(p: &Path) {
    let _ = std::process::Command::new("/usr/bin/xattr")
        .arg("-d")
        .arg("com.apple.quarantine")
        .arg(p)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}
#[cfg(not(target_os = "macos"))]
fn remove_quarantine(_p: &Path) {}

/// Download, verify and install Pandoc as `dir/pandoc[.exe]` (replacing an older copy there).
/// Returns (path, version line). Does not touch settings.
pub async fn install_pandoc_into(dir: &Path, job: &Job) -> anyhow::Result<(PathBuf, String)> {
    job.phase("download", None, "Looking up the latest Pandoc release…");
    let (_, body) = fetch_small(job, PANDOC_RELEASE_API, MAX_API_BYTES, "application/vnd.github+json").await?;
    let release: Value = serde_json::from_slice(&body).context("unexpected response from GitHub")?;
    let tag = release.get("tag_name").and_then(|v| v.as_str()).unwrap_or("?").to_string();
    let asset = pick_pandoc_asset(&release, os_name(), std::env::consts::ARCH)?;
    let expected = asset
        .digest
        .as_deref()
        .and_then(parse_sha256_digest)
        .ok_or_else(|| anyhow!("GitHub did not publish a SHA-256 checksum for {}; refusing to install it.", asset.name))?;
    if asset.size > MAX_PANDOC_DOWNLOAD {
        bail!("{} is larger than expected; refusing to download it", asset.name);
    }
    job.check()?;

    let tmp = TempDir::new("pandoc")?;
    let archive = tmp.path().join(&asset.name);
    let dl = download(job, &asset.url, &archive, MAX_PANDOC_DOWNLOAD, &format!("Pandoc {tag}")).await?;
    if !digest_matches(&expected, &dl.sha256) {
        bail!("The checksum of {} does not match the one published on GitHub (expected {expected}, got {}). Nothing was installed.", asset.name, dl.sha256);
    }
    job.check()?;

    job.phase("extract", None, "Unpacking Pandoc…");
    let dest = dir.join(pandoc_exe_name());
    let dest_dir = dir.to_path_buf();
    std::fs::create_dir_all(&dest_dir).with_context(|| format!("cannot create {}", dest_dir.display()))?;
    let staged = dest_dir.join(if cfg!(windows) { "pandoc-new.exe" } else { "pandoc-new" });
    let _ = std::fs::remove_file(&staged);
    struct StagedFile(PathBuf);
    impl Drop for StagedFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _staged_guard = StagedFile(staged.clone());
    {
        let archive = archive.clone();
        let staged = staged.clone();
        let is_zip = asset.name.ends_with(".zip");
        tokio::task::spawn_blocking(move || -> anyhow::Result<u64> {
            if is_zip {
                extract_single_from_zip(&archive, pandoc_exe_name(), &staged, MAX_PANDOC_BINARY)
            } else {
                let f = std::fs::File::open(&archive)?;
                extract_single_from_tar_gz(std::io::BufReader::new(f), pandoc_exe_name(), &staged, MAX_PANDOC_BINARY)
            }
        })
        .await??;
    }
    set_mode(&staged, 0o755);
    remove_quarantine(&staged);
    let result = async {
        job.check()?;
        job.phase("verify", None, "Checking that Pandoc runs…");
        let s2 = staged.clone();
        let ok = tokio::task::spawn_blocking(move || crate::docx::pandoc_version(&s2)).await?;
        if ok.is_none() {
            bail!("The downloaded Pandoc did not run (`pandoc --version` failed). Nothing was installed.");
        }
        // Replace any previous copy atomically; only fall back to remove+rename if rename over
        // an existing file fails on Windows.
        if let Err(first_err) = std::fs::rename(&staged, &dest) {
            if dest.exists() {
                std::fs::remove_file(&dest)
                    .with_context(|| format!("cannot replace {} (is Pandoc running?)", dest.display()))?;
                std::fs::rename(&staged, &dest)
                    .with_context(|| format!("cannot move Pandoc to {}", dest.display()))?;
            } else {
                return Err(first_err).with_context(|| format!("cannot move Pandoc to {}", dest.display()));
            }
        }
        let d2 = dest.clone();
        let version = tokio::task::spawn_blocking(move || crate::docx::pandoc_version(&d2))
            .await?
            .ok_or_else(|| anyhow!("Pandoc was installed to {} but does not run", dest.display()))?;
        Ok(version)
    }
    .await;
    drop(_staged_guard);
    let version = result?;
    let _ = tokio::task::spawn_blocking(move || drop(tmp)).await;
    Ok((dest, version))
}

// ------------------------------------------------------------------------------------ TeX Live

/// TeX Live progress parsed from an installer output line.
#[derive(Debug, Clone, PartialEq)]
pub struct TlProgress {
    pub n: u32,
    pub total: u32,
    /// Seconds since the package installation started.
    pub elapsed: Option<u64>,
    /// Estimated total seconds.
    pub est_total: Option<u64>,
    pub package: String,
    pub size_kb: Option<u64>,
}

impl TlProgress {
    pub fn percent(&self) -> f64 {
        let by_count = if self.total > 0 { self.n as f64 / self.total as f64 * 100.0 } else { 0.0 };
        match (self.elapsed, self.est_total) {
            // Time-based: package sizes vary a lot, so the elapsed/estimated ratio is smoother.
            (Some(e), Some(t)) if t > 0 => (e as f64 / t as f64 * 100.0).clamp(0.0, 99.5),
            _ => by_count.min(99.5),
        }
    }
    pub fn eta_secs(&self) -> Option<u64> {
        match (self.elapsed, self.est_total) {
            (Some(e), Some(t)) => Some(t.saturating_sub(e)),
            _ => None,
        }
    }
}

fn parse_clock(s: &str) -> Option<u64> {
    if s.contains('?') {
        return None;
    }
    let parts: Vec<u64> = s.split(':').map(|p| p.parse::<u64>()).collect::<Result<_, _>>().ok()?;
    match parts.as_slice() {
        [m, s] => Some(m * 60 + s),
        [h, m, s] => Some(h * 3600 + m * 60 + s),
        _ => None,
    }
}

/// Parse `Installing [0123/4567, time/total: 01:23/12:34]: pkgname [12k]` (TeX Live 2023+) and the
/// older `[123/456, 01:23/12:34] install: pkgname [12k]`.
pub fn parse_tl_progress(line: &str) -> Option<TlProgress> {
    static RE: Lazy<regex::Regex> = Lazy::new(|| {
        regex::Regex::new(
            r"^\s*(?:Installing\s+)?\[(\d+)/(\d+),\s*(?:time/total:\s*)?([0-9?:]+)/([0-9?:]+)\]:?\s*(?:install:\s*)?(\S+)(?:\s+\[(\d+)k\])?",
        )
        .unwrap()
    });
    let c = RE.captures(line)?;
    Some(TlProgress {
        n: c[1].parse().ok()?,
        total: c[2].parse().ok()?,
        elapsed: parse_clock(&c[3]),
        est_total: parse_clock(&c[4]),
        package: c[5].to_string(),
        size_kb: c.get(6).and_then(|m| m.as_str().parse().ok()),
    })
}

/// Turns installer output lines into `install`-phase progress. install-tl first installs a small
/// bootstrap batch (~6 packages: kpathsea, tlperl, texlive.infra…), then the main batch, then runs
/// mktexlsr/fmtutil/updmap, which can take minutes.
#[derive(Default)]
pub struct InstallTracker {
    last: Option<TlProgress>,
    finishing: bool,
}

impl InstallTracker {
    /// Batches this small are install-tl's bootstrap, not the real package list.
    const BOOTSTRAP_MAX: u32 = 12;

    pub fn line(&mut self, line: &str) -> SetupProgress {
        if let Some(p) = parse_tl_progress(line) {
            if p.total > Self::BOOTSTRAP_MAX {
                self.finishing = false;
                self.last = Some(p);
            }
        } else {
            let lower = line.to_ascii_lowercase();
            let main_done = self.last.as_ref().map(|p| p.n >= p.total).unwrap_or(false);
            if (main_done && lower.starts_with("time used for installing"))
                || (self.last.is_some() && ["mktexlsr", "fmtutil", "updmap", "running package-specific"].iter().any(|k| lower.contains(k)))
            {
                self.finishing = true;
            }
        }
        if self.finishing {
            return SetupProgress {
                phase: "install".into(),
                percent: None,
                message: "Finishing: building formats and font maps (this can take a few minutes)…".into(),
                ..Default::default()
            };
        }
        match self.last.as_ref() {
            Some(p) => SetupProgress {
                phase: "install".into(),
                percent: Some(p.percent()),
                message: format!("Installing package {} of {}", p.n, p.total),
                package: Some(p.package.clone()),
                step: Some(format!("{}/{}", p.n, p.total)),
                eta_secs: p.eta_secs(),
                ..Default::default()
            },
            None => SetupProgress { phase: "install".into(), percent: None, message: "Preparing the installation…".into(), ..Default::default() },
        }
    }
}

pub fn scheme_name(scheme: &str) -> anyhow::Result<&'static str> {
    match scheme {
        "small" | "scheme-small" => Ok("scheme-small"),
        "full" | "scheme-full" => Ok("scheme-full"),
        "basic" | "scheme-basic" => Ok("scheme-basic"),
        _ => bail!("unknown TeX Live scheme: {scheme}"),
    }
}

/// Check TEXDIR against the characters install-tl rejects (`texdir_check` in TLUtils.pm).
pub fn texdir_problem(texdir: &str) -> Option<String> {
    let bad: &[char] = if cfg!(windows) { &[',', ';', '{', '}', '$', '\n', '\r'] } else { &[',', ':', ';', '\\', '{', '}', '$', '\n', '\r'] };
    if texdir.contains(bad) {
        return Some(format!(
            "The install folder {texdir} contains characters TeX Live cannot handle (comma, semicolon, braces, dollar sign{}).",
            if cfg!(windows) { "" } else { ", colon or backslash" }
        ));
    }
    None
}

/// The install-tl profile for a portable, no-admin, no-PATH-change install into `texdir`.
/// Keys follow the profile format of install-tl (see `install-tl --help`, section PROFILES).
pub fn texlive_profile(scheme: &str, texdir: &Path) -> anyhow::Result<String> {
    let scheme = scheme_name(scheme)?;
    let d = texdir.to_string_lossy().replace('\\', "/");
    let d = d.trim_end_matches('/').to_string();
    if let Some(p) = texdir_problem(&d) {
        bail!(p);
    }
    let mut s = String::new();
    s.push_str("# VellTeX guided setup: portable TeX Live, no admin rights, no PATH changes\n");
    s.push_str(&format!("selected_scheme {scheme}\n"));
    s.push_str(&format!("TEXDIR {d}\n"));
    s.push_str(&format!("TEXMFLOCAL {d}/texmf-local\n"));
    s.push_str(&format!("TEXMFSYSVAR {d}/texmf-var\n"));
    s.push_str(&format!("TEXMFSYSCONFIG {d}/texmf-config\n"));
    s.push_str(&format!("TEXMFHOME {d}/texmf-local\n"));
    s.push_str(&format!("TEXMFVAR {d}/texmf-var\n"));
    s.push_str(&format!("TEXMFCONFIG {d}/texmf-config\n"));
    for (k, v) in [
        ("instopt_portable", "1"),
        ("instopt_adjustpath", "0"),
        ("instopt_adjustrepo", "1"),
        ("instopt_letter", "0"),
        ("instopt_write18_restricted", "1"),
        ("tlpdbopt_install_docfiles", "0"),
        ("tlpdbopt_install_srcfiles", "0"),
        ("tlpdbopt_autobackup", "0"),
        ("tlpdbopt_create_formats", "1"),
        ("tlpdbopt_post_code", "1"),
        ("tlpdbopt_desktop_integration", "0"),
        ("tlpdbopt_file_assocs", "0"),
        ("tlpdbopt_w32_multi_user", "0"),
    ] {
        s.push_str(&format!("{k} {v}\n"));
    }
    Ok(s)
}

/// The folder that contains `install-tl` after extracting the installer archive.
pub fn find_installer_dir(extracted: &Path) -> anyhow::Result<PathBuf> {
    if extracted.join("install-tl").is_file() {
        return Ok(extracted.to_path_buf());
    }
    for e in std::fs::read_dir(extracted)? {
        let e = e?;
        let p = e.path();
        if e.file_type()?.is_dir() && p.join("install-tl").is_file() {
            return Ok(p);
        }
    }
    bail!("the TeX Live installer archive has an unexpected layout (install-tl not found)")
}

/// The `bin/<platform>` folder of a TeX Live tree that contains pdflatex.
pub fn find_texlive_bin(texdir: &Path) -> Option<PathBuf> {
    let bin = texdir.join("bin");
    let exe = if cfg!(windows) { "pdflatex.exe" } else { "pdflatex" };
    let preferred = bin.join("windows");
    if cfg!(windows) && preferred.join(exe).is_file() {
        return Some(preferred);
    }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&bin).ok()?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.join(exe).is_file()).collect();
    dirs.sort();
    dirs.into_iter().next()
}

#[cfg(windows)]
fn system32(exe: &str) -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join(exe)
}

/// Paths passed through `cmd.exe /C` must not contain characters cmd or the batch file interpret.
#[cfg(windows)]
fn cmd_safe(p: &Path) -> anyhow::Result<String> {
    let s = p.to_string_lossy().to_string();
    if s.contains(['"', '%', '!', '^', '\n', '\r']) {
        bail!("The temporary folder {s} contains characters (\" % ! ^) the TeX Live installer cannot handle. Set TEMP to a simpler folder or install TeX Live manually.");
    }
    Ok(s)
}

/// The installer command (`install-tl-windows.bat` through cmd.exe, or `perl install-tl`).
pub fn installer_command(installer_dir: &Path, args: &[&str], profile: Option<&Path>) -> anyhow::Result<tokio::process::Command> {
    #[cfg(windows)]
    {
        let bat = installer_dir.join("install-tl-windows.bat");
        if !bat.is_file() {
            bail!("install-tl-windows.bat not found in the installer");
        }
        let cmd_exe = system32("cmd.exe");
        let mut line = format!("/D /S /C \"\"{}\" -no-gui", cmd_safe(&bat)?);
        for a in args {
            if !a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                bail!("bad installer argument");
            }
            line.push(' ');
            line.push_str(a);
        }
        if let Some(p) = profile {
            line.push_str(&format!(" -profile \"{}\"", cmd_safe(p)?));
        }
        line.push('"');
        let mut cmd = tokio::process::Command::new(cmd_exe);
        cmd.raw_arg(line);
        cmd.current_dir(installer_dir);
        crate::util::hide_window_tokio(&mut cmd);
        Ok(cmd)
    }
    #[cfg(not(windows))]
    {
        let perl = find_perl().ok_or_else(|| anyhow!("Perl was not found. The TeX Live installer needs it: {}", perl_hint()))?;
        let mut cmd = tokio::process::Command::new(perl);
        cmd.arg(installer_dir.join("install-tl"));
        cmd.args(args);
        if let Some(p) = profile {
            cmd.arg("-profile").arg(p);
        }
        cmd.current_dir(installer_dir);
        cmd.process_group(0);
        Ok(cmd)
    }
}

#[cfg(not(windows))]
fn perl_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS normally includes /usr/bin/perl; install the Xcode Command Line Tools (xcode-select --install) or Homebrew perl."
    } else {
        "install it with your package manager, e.g. `sudo apt install perl` or `sudo dnf install perl`."
    }
}

fn prepare_installer_env(cmd: &mut tokio::process::Command) {
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy().to_string();
        let u = k.to_ascii_uppercase();
        if u.starts_with("TEXLIVE_INSTALL") || u.starts_with("TEXMF") || u == "TEXLIVE_DOWNLOADER" {
            cmd.env_remove(&k);
        }
    }
    cmd.env("TEXLIVE_INSTALL_NO_WELCOME", "1");
    cmd.env("TEXLIVE_INSTALL_ENV_NOCHECK", "1");
    cmd.env("TEXLIVE_INSTALL_NO_RESUME", "1");
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    cmd.kill_on_drop(true);
}

/// Kill the installer and everything it started.
async fn kill_tree(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        #[cfg(windows)]
        {
            let mut c = std::process::Command::new(system32("taskkill.exe"));
            c.args(["/T", "/F", "/PID", &pid.to_string()]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            crate::util::hide_window_std(&mut c);
            let _ = tokio::task::spawn_blocking(move || c.status()).await;
        }
        #[cfg(unix)]
        {
            if let Ok(pgid) = libc::pid_t::try_from(pid) {
                if pgid > 1 {
                    // SAFETY: plain syscall; negative pid addresses the process group created via process_group(0).
                    unsafe {
                        libc::kill(-pgid, libc::SIGTERM);
                    }
                    tokio::time::sleep(Duration::from_millis(800)).await;
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
            }
        }
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

/// Read lines (lossy UTF-8, `\n` or `\r` separated) from a child pipe into a channel.
fn pump_lines<R: tokio::io::AsyncRead + Unpin + Send + 'static>(r: R, tx: tokio::sync::mpsc::UnboundedSender<String>) {
    tokio::spawn(async move {
        use tokio::io::AsyncBufReadExt;
        let mut br = tokio::io::BufReader::new(r);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match br.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let s = String::from_utf8_lossy(&buf);
                    for part in s.split('\r') {
                        let t = part.trim_end();
                        if !t.trim().is_empty() && tx.send(t.to_string()).is_err() {
                            return;
                        }
                    }
                }
            }
        }
    });
}

/// Download, verify and extract the TeX Live network installer into `work`. Returns the folder
/// that contains `install-tl`.
pub async fn prepare_texlive_installer(work: &Path, job: &Job) -> anyhow::Result<PathBuf> {
    let (url, file) = if cfg!(windows) { (TL_INSTALLER_WINDOWS, "install-tl.zip") } else { (TL_INSTALLER_UNIX, "install-tl-unx.tar.gz") };
    let archive = work.join(file);
    let dl = download(job, url, &archive, MAX_TL_DOWNLOAD, "the TeX Live installer").await?;
    // Checksum from the same mirror the archive came from (mirrors can be briefly out of sync).
    let mut sum_url = dl.final_url.clone();
    sum_url.set_path(&format!("{}.sha512", dl.final_url.path()));
    sum_url.set_query(None);
    if sum_url.scheme() != "https" {
        bail!("the mirror is not using HTTPS");
    }
    job.phase("download", Some(100.0), "Verifying the installer checksum…");
    let (_, sum) = match fetch_small_url(job, sum_url.clone(), MAX_CHECKSUM_BYTES, "text/plain, */*").await {
        Ok(v) => v,
        Err(_) => {
            // If the resolved mirror redirects `.sha512` (which our strict policy only permits
            // when originating from `mirror.ctan.org`), fall back to fetching via `mirror.ctan.org`.
            let fallback = reqwest::Url::parse(&format!("{url}.sha512"))?;
            fetch_small_url(job, fallback.clone(), MAX_CHECKSUM_BYTES, "text/plain, */*")
                .await
                .with_context(|| format!("could not download the installer checksum ({sum_url})"))?
        }
    };
    let expected = parse_sha512_file(&String::from_utf8_lossy(&sum)).ok_or_else(|| anyhow!("the installer checksum file from {sum_url} is not valid"))?;
    if !digest_matches(&expected, &dl.sha512) {
        bail!("The TeX Live installer from {} does not match its published SHA-512 checksum. Nothing was installed; try again later.", dl.final_url.host_str().unwrap_or("the mirror"));
    }
    job.push_log(&format!("Downloaded {} ({} bytes, SHA-512 verified) from {}", file, dl.bytes, dl.final_url));
    job.check()?;

    job.phase("extract", None, "Unpacking the TeX Live installer…");
    let x = work.join("x");
    std::fs::create_dir_all(&x)?;
    let cancel = job.cancel.clone();
    let (a2, x2) = (archive.clone(), x.clone());
    tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
        let is_cancelled = move || *cancel.borrow();
        if a2.extension().map(|e| e == "zip").unwrap_or(false) {
            extract_zip_all(&a2, &x2, &TL_EXTRACT_LIMITS, &is_cancelled)
        } else {
            let f = std::fs::File::open(&a2)?;
            extract_tar_gz_all(std::io::BufReader::new(f), &x2, &TL_EXTRACT_LIMITS, &is_cancelled)
        }
    })
    .await??;
    let _ = std::fs::remove_file(&archive);
    find_installer_dir(&x)
}

/// Run `install-tl` with a short option (e.g. `-print-platform`) and return its stdout.
pub async fn run_installer_query(installer_dir: &Path, arg: &str) -> anyhow::Result<String> {
    let mut cmd = installer_command(installer_dir, &[arg], None)?;
    prepare_installer_env(&mut cmd);
    let out = tokio::time::timeout(Duration::from_secs(120), cmd.output()).await.map_err(|_| anyhow!("install-tl {arg} timed out"))??;
    if !out.status.success() {
        bail!("install-tl {arg} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Full TeX Live install into `texdir` (TEXDIR). `state_dir` is VellTeX's own folder for the
/// unfinished-install marker and the installer log. Returns the bin folder. Does not touch settings.
pub async fn install_texlive_into(texdir: &Path, state_dir: &Path, scheme: &str, job: &Job) -> anyhow::Result<PathBuf> {
    let scheme_full = scheme_name(scheme)?;
    let texdir = texdir.to_path_buf();
    let marker = incomplete_marker(state_dir);
    std::fs::create_dir_all(state_dir).with_context(|| format!("cannot create {}", state_dir.display()))?;
    if let Some(parent) = texdir.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    }
    if texdir.exists() {
        if marker_names(state_dir, &texdir) {
            job.phase("download", None, "Removing an unfinished earlier installation…");
            let t = texdir.clone();
            if !tokio::task::spawn_blocking(move || remove_dir_all_retry(&t)).await? {
                bail!("Could not remove the unfinished installation in {}. Delete the folder and try again.", texdir.display());
            }
        } else if dir_non_empty(&texdir) {
            bail!(
                "{} already contains files, so VellTeX does not install into it. Choose another folder, or delete that one first. (If it is a working TeX Live, select its bin folder in Settings → TeX distribution.)",
                texdir.display()
            );
        }
    }
    let profile_text = texlive_profile(scheme_full, &texdir)?;
    let need: u64 = if scheme_full == "scheme-full" { 7 * 1024 * MIB } else { 1536 * MIB };
    if let Some(free) = free_space(&texdir) {
        if free < need {
            bail!("Not enough free disk space: {:.1} GB free, about {:.1} GB needed.", free as f64 / (1024.0 * MIB as f64), need as f64 / (1024.0 * MIB as f64));
        }
    }
    #[cfg(not(windows))]
    if find_perl().is_none() {
        bail!("Perl was not found. The TeX Live installer needs it: {}", perl_hint());
    }

    let tmp = TempDir::new("texlive")?;
    let installer_dir = prepare_texlive_installer(tmp.path(), job).await?;
    let profile = tmp.path().join("velltex.profile");
    std::fs::write(&profile, profile_text.as_bytes())?;
    job.check()?;

    // From here on the TEXDIR is ours: remove it again on failure or cancel.
    std::fs::write(
        &marker,
        format!("VellTeX is installing TeX Live into the folder below; it is removed again if the installation does not finish.\n{MARKER_TEXDIR}{}\n", texdir.display()),
    )?;
    let res = run_texlive_installer(&installer_dir, &profile, &texdir, state_dir, job).await;
    match res {
        Ok(bin) => {
            let _ = std::fs::remove_file(&marker);
            drop(tmp);
            Ok(bin)
        }
        Err(e) => {
            job.push_log(&format!("Installation stopped: {e:#}"));
            let (t, m) = (texdir.clone(), marker.clone());
            let removed = tokio::task::spawn_blocking(move || {
                let ok = remove_dir_all_retry(&t);
                if ok {
                    let _ = std::fs::remove_file(&m);
                }
                ok
            })
            .await
            .unwrap_or(false);
            if !removed {
                job.push_log(&format!("Could not remove {} completely; it is removed on the next attempt.", texdir.display()));
            }
            drop(tmp);
            Err(e)
        }
    }
}

async fn run_texlive_installer(installer_dir: &Path, profile: &Path, texdir: &Path, state_dir: &Path, job: &Job) -> anyhow::Result<PathBuf> {
    job.phase("install", Some(0.0), "Starting the TeX Live installer…");
    let mut cmd = installer_command(installer_dir, &[], Some(profile))?;
    prepare_installer_env(&mut cmd);
    let mut child = cmd.spawn().context("could not start the TeX Live installer")?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    if let Some(o) = child.stdout.take() {
        pump_lines(o, tx.clone());
    }
    if let Some(e) = child.stderr.take() {
        pump_lines(e, tx.clone());
    }
    drop(tx);
    let mut logfile = std::fs::File::create(state_dir.join("texlive-install.log")).ok();
    let mut cancel = job.cancel.clone();
    let mut tracker = InstallTracker::default();

    let mut handle_line = |line: String| {
        if let Some(f) = logfile.as_mut() {
            let _ = writeln!(f, "{line}");
        }
        job.push_log(&line);
        job.emit_throttled(tracker.line(&line));
    };
    let status = loop {
        tokio::select! {
            line = rx.recv() => match line {
                Some(l) => handle_line(l),
                None => break child.wait().await?,
            },
            st = child.wait() => {
                let st = st?;
                // Drain what the readers still have.
                while let Ok(Some(l)) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
                    handle_line(l);
                }
                break st;
            }
            _ = wait_cancel(&mut cancel) => {
                job.phase("install", None, "Cancelling…");
                kill_tree(&mut child).await;
                return Err(Cancelled.into());
            }
        }
    };
    if !status.success() {
        let tail = job.tail(12).join("\n");
        bail!("The TeX Live installer failed (exit code {}).\n{tail}", status.code().map(|c| c.to_string()).unwrap_or_else(|| "?".into()));
    }
    job.check()?;
    job.phase("verify", None, "Checking that pdfLaTeX runs…");
    let bin = find_texlive_bin(texdir).ok_or_else(|| anyhow!("the installer finished, but pdflatex was not found in {}", texdir.join("bin").display()))?;
    let b2 = bin.clone();
    let (code, out, err) = tokio::task::spawn_blocking(move || {
        let exe = b2.join(if cfg!(windows) { "pdflatex.exe" } else { "pdflatex" });
        crate::util::run_capture_timeout(&exe, &["--version"], None, Some(&b2), Duration::from_secs(60))
    })
    .await??;
    if code != 0 {
        bail!("pdflatex --version failed after the installation: {}", err.trim());
    }
    job.push_log(out.lines().next().unwrap_or(""));
    Ok(bin)
}

// ------------------------------------------------------------------------------------ commands

fn reporter(app: &tauri::AppHandle) -> Reporter {
    let app = app.clone();
    Arc::new(move |p: SetupProgress| {
        let _ = app.emit("setup-progress", p);
    })
}

fn finish_error(job: &Job, e: &anyhow::Error) {
    if is_cancelled(e) {
        job.emit(SetupProgress { phase: "cancelled".into(), message: "Installation cancelled. Nothing was left behind.".into(), ..Default::default() });
    } else {
        job.emit(SetupProgress { phase: "error".into(), message: format!("{e:#}"), ..Default::default() });
    }
}

/// What is installed, where new installs would go, and whether an install is running.
#[tauri::command]
pub async fn setup_status(state: St<'_>) -> CmdResult<SetupStatus> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || compute_status(&s)).await?)
}

/// Choose the folder for future installs of `kind` ("tex" | "pandoc"): VellTeX installs into a
/// `texlive` / `pandoc` folder inside `folder` (see [`install_dir_for_choice`]). `folder` None or
/// empty restores the default. Returns the updated status.
#[tauri::command]
pub async fn setup_choose_dir(state: St<'_>, kind: String, folder: Option<String>) -> CmdResult<SetupStatus> {
    let k = job_kind(&kind)?;
    if k == "docker" {
        return Err(anyhow!("Docker decides where its images are stored.").into());
    }
    if JOBS.lock().contains_key(k) {
        return Err(anyhow!("An installation is running. Wait for it to finish (or cancel it) before choosing another folder.").into());
    }
    let (key, leaf, default) = if k == "tex" { ("texliveDir", "texlive", default_texlive_dir()) } else { ("pandocDir", "pandoc", default_pandoc_dir()) };
    let value = match folder.map(|f| f.trim().to_string()).filter(|f| !f.is_empty()) {
        None => String::new(),
        Some(f) => {
            let dir = install_dir_for_choice(Path::new(&f), leaf);
            let d2 = dir.clone();
            tokio::task::spawn_blocking(move || check_install_dir(&d2, k)).await??;
            if same_path(&dir, &default) {
                String::new()
            } else {
                dir.to_string_lossy().to_string()
            }
        }
    };
    state.settings.patch(json!({ "setup": { key: value } }))?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || compute_status(&s)).await?)
}

/// Install Pandoc from its GitHub release into the chosen (or default) folder and select it.
#[tauri::command]
pub async fn setup_install_pandoc(app: tauri::AppHandle, state: St<'_>) -> CmdResult<PandocStatus> {
    let (_slot, rx) = claim_job("pandoc")?;
    let job = Job::new("pandoc", reporter(&app), rx);
    let dir = pandoc_install_dir(&state);
    let checked = {
        let d = dir.clone();
        tokio::task::spawn_blocking(move || check_install_dir(&d, "pandoc")).await?
    };
    if let Err(e) = checked {
        finish_error(&job, &e);
        return Err(e.into());
    }
    match install_pandoc_into(&dir, &job).await {
        Ok((path, version)) => {
            if let Err(e) = state.settings.patch(json!({ "docx": { "pandocPath": path.to_string_lossy() } })) {
                finish_error(&job, &e);
                return Err(e.into());
            }
            job.emit(SetupProgress { phase: "done".into(), percent: Some(100.0), message: format!("{version} is installed."), ..Default::default() });
            Ok(PandocStatus { found: true, path: Some(path.to_string_lossy().to_string()), version: Some(version), managed: true })
        }
        Err(e) => {
            finish_error(&job, &e);
            Err(e.into())
        }
    }
}

/// Install TeX Live (`scheme`: "small" | "full") with the official network installer and select it.
#[tauri::command]
pub async fn setup_install_texlive(app: tauri::AppHandle, state: St<'_>, scheme: String) -> CmdResult<TexStatus> {
    scheme_name(&scheme)?;
    let (_slot, rx) = claim_job("tex")?;
    let job = Job::new("tex", reporter(&app), rx);
    let texdir = texlive_install_dir(&state);
    let checked = {
        let d = texdir.clone();
        tokio::task::spawn_blocking(move || check_install_dir(&d, "tex")).await?
    };
    if let Err(e) = checked {
        finish_error(&job, &e);
        return Err(e.into());
    }
    match install_texlive_into(&texdir, &install_root(), &scheme, &job).await {
        Ok(bin) => {
            if let Err(e) = state.settings.patch(json!({ "tex": { "binDir": bin.to_string_lossy() } })) {
                finish_error(&job, &e);
                return Err(e.into());
            }
            let s = state.inner().clone();
            let d = tokio::task::spawn_blocking(move || {
                s.invalidate_distro();
                s.refresh_distro()
            })
            .await?;
            let status = match d {
                Some(d) => TexStatus {
                    found: true,
                    kind: Some(d.kind.clone()),
                    name: Some(d.name.clone()),
                    version: Some(d.version_line.clone()),
                    bin_dir: Some(d.bin_dir.to_string_lossy().to_string()),
                    managed: true,
                },
                None => TexStatus { bin_dir: Some(bin.to_string_lossy().to_string()), managed: true, ..Default::default() },
            };
            job.emit(SetupProgress {
                phase: "done".into(),
                percent: Some(100.0),
                message: format!("{} is installed.", status.name.clone().unwrap_or_else(|| "TeX Live".into())),
                ..Default::default()
            });
            Ok(status)
        }
        Err(e) => {
            finish_error(&job, &e);
            Err(e.into())
        }
    }
}

/// Docker, its TeX Live image, and whether the sandbox is ready. Separate from [`setup_status`] because
/// a Docker that is still starting can take many seconds to answer.
#[tauri::command]
pub async fn docker_status(state: St<'_>) -> CmdResult<DockerStatus> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || s.docker_status()).await?)
}

/// Download the TeX Live image the sandbox compiles with, check it, and select it.
#[tauri::command]
pub async fn setup_pull_image(app: tauri::AppHandle, state: St<'_>, image: String) -> CmdResult<DockerStatus> {
    let (_slot, rx) = claim_job("docker")?;
    let job = Job::new("docker", reporter(&app), rx);
    let done = async {
        pull_image(&image, &job).await?;
        job.phase("verify", None, "Checking the image");
        state.settings.patch(json!({ "sandbox": { "image": image } }))?;
        let s = state.inner().clone();
        let st = tokio::task::spawn_blocking(move || s.docker_status()).await?;
        if st.state != "ready" {
            bail!(st.detail.clone().unwrap_or_else(|| st.problem()));
        }
        Ok(st)
    };
    match done.await {
        Ok(st) => {
            job.phase("done", Some(100.0), "The sandbox is ready.");
            Ok(st)
        }
        Err(e) if is_cancelled(&e) => {
            job.phase("cancelled", None, "Download cancelled.");
            Err(e.into())
        }
        Err(e) => {
            finish_error(&job, &e);
            Err(e.into())
        }
    }
}

async fn pull_image(image: &str, job: &Job) -> anyhow::Result<()> {
    use tokio::io::AsyncBufReadExt;
    if !sandbox::valid_image_name(image) {
        bail!("{image:?} is not a valid image name.");
    }
    let docker = sandbox::find_docker().ok_or_else(|| anyhow!("Docker is not installed."))?;
    let mut cmd = tokio::process::Command::new(&docker);
    cmd.args(["pull", image]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    if let Some(dir) = docker.parent() {
        // Docker's credential helpers are next to it.
        cmd.env("PATH", crate::util::prepend_path(dir));
    }
    crate::util::hide_window_tokio(&mut cmd);
    job.phase("download", None, "Contacting the image registry");
    let mut child = cmd.spawn()?;
    let mut out = tokio::io::BufReader::new(child.stdout.take().context("no output")?).lines();
    let mut stderr = child.stderr.take().context("no output")?;
    let errors = tokio::spawn(async move {
        let mut s = String::new();
        let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut s).await;
        s
    });
    let mut progress = sandbox::PullProgress::default();
    let mut cancel = job.cancel.clone();
    loop {
        let line = tokio::select! {
            l = out.next_line() => l?,
            // Docker stops the download when its client goes away.
            _ = wait_cancel(&mut cancel) => {
                let _ = child.kill().await;
                return Err(Cancelled.into());
            }
        };
        let Some(line) = line else { break };
        job.push_log(&line);
        if let Some((done, all)) = progress.line(&line) {
            // The layers differ too much in size for a percentage to mean anything.
            job.phase("download", None, format!("{done} of {all} parts finished"));
        }
    }
    let status = child.wait().await?;
    let errors = errors.await.unwrap_or_default();
    if !status.success() {
        bail!("The download failed: {}", errors.trim().lines().last().unwrap_or("unknown error"));
    }
    Ok(())
}

/// Cancel a running install (`kind`: "tex" | "pandoc" | "docker"). Returns false if none was running.
#[tauri::command]
pub async fn setup_cancel(kind: String) -> CmdResult<bool> {
    let k = job_kind(&kind)?;
    Ok(match JOBS.lock().get(k) {
        Some(tx) => {
            let _ = tx.send(true);
            true
        }
        None => false,
    })
}

// ------------------------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_release() -> Value {
        let names = [
            "pandoc-3.14-1-amd64.deb",
            "pandoc-3.14-1-arm64.deb",
            "pandoc-3.14-arm64-macOS.pkg",
            "pandoc-3.14-arm64-macOS.zip",
            "pandoc-3.14-linux-amd64.tar.gz",
            "pandoc-3.14-linux-arm64.tar.gz",
            "pandoc-3.14-wasm.zip",
            "pandoc-3.14-windows-x86_64.msi",
            "pandoc-3.14-windows-x86_64.zip",
            "pandoc-3.14-x86_64-macOS.pkg",
            "pandoc-3.14-x86_64-macOS.zip",
        ];
        let assets: Vec<Value> = names
            .iter()
            .map(|n| {
                json!({
                    "name": n,
                    "size": 1234,
                    "digest": format!("sha256:{}", "ab".repeat(32)),
                    "browser_download_url": format!("https://github.com/jgm/pandoc/releases/download/3.14/{n}"),
                })
            })
            .collect();
        json!({ "tag_name": "3.14", "assets": assets })
    }

    #[test]
    fn setup_picks_pandoc_asset_per_platform() {
        let r = sample_release();
        let pick = |os, arch| pick_pandoc_asset(&r, os, arch).map(|a| a.name);
        assert_eq!(pick("windows", "x86_64").unwrap(), "pandoc-3.14-windows-x86_64.zip");
        assert_eq!(pick("windows", "aarch64").unwrap(), "pandoc-3.14-windows-x86_64.zip");
        assert_eq!(pick("macos", "aarch64").unwrap(), "pandoc-3.14-arm64-macOS.zip");
        assert_eq!(pick("macos", "x86_64").unwrap(), "pandoc-3.14-x86_64-macOS.zip");
        assert_eq!(pick("linux", "x86_64").unwrap(), "pandoc-3.14-linux-amd64.tar.gz");
        assert_eq!(pick("linux", "aarch64").unwrap(), "pandoc-3.14-linux-arm64.tar.gz");
        assert!(pick("linux", "riscv64").is_err());
        let a = pick_pandoc_asset(&r, "linux", "x86_64").unwrap();
        assert_eq!(a.url, "https://github.com/jgm/pandoc/releases/download/3.14/pandoc-3.14-linux-amd64.tar.gz");
        assert_eq!(a.digest.as_deref().and_then(parse_sha256_digest).unwrap(), "ab".repeat(32));
    }

    #[test]
    fn setup_rejects_foreign_asset_urls() {
        let r = json!({ "assets": [{
            "name": "pandoc-3.14-windows-x86_64.zip", "size": 1,
            "browser_download_url": "https://evil.example.com/pandoc-3.14-windows-x86_64.zip"
        }]});
        assert!(pick_pandoc_asset(&r, "windows", "x86_64").is_err());
        let r2 = json!({ "assets": [{
            "name": "pandoc-3.14-windows-x86_64.zip", "size": 1,
            "browser_download_url": "http://github.com/jgm/pandoc/releases/download/3.14/pandoc-3.14-windows-x86_64.zip"
        }]});
        assert!(pick_pandoc_asset(&r2, "windows", "x86_64").is_err());
    }

    #[test]
    fn setup_digest_parsing_and_verification() {
        let h = "0144b96e8c7b023fd382ec5ef5bdc475e873f1019d6fa72502492df2c9a94a3b";
        assert_eq!(parse_sha256_digest(&format!("sha256:{h}")).unwrap(), h);
        assert_eq!(parse_sha256_digest(&format!("SHA256:{}", h.to_uppercase())).unwrap(), h);
        assert!(parse_sha256_digest(&format!("sha512:{h}")).is_none());
        assert!(parse_sha256_digest("sha256:abc").is_none());
        assert!(parse_sha256_digest(h).is_none());
        assert!(parse_sha256_digest(&format!("sha256:{}", "zz".repeat(32))).is_none());
        // SHA-256 of "abc"
        let got = hex(&Sha256::digest(b"abc"));
        assert!(digest_matches("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", &got));
        assert!(!digest_matches("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ae", &got));
        assert!(!digest_matches("", ""));
        let s512 = format!("{}  install-tl.zip\n", "a1".repeat(64));
        assert_eq!(parse_sha512_file(&s512).unwrap(), "a1".repeat(64));
        assert!(parse_sha512_file("not a checksum").is_none());
    }

    #[test]
    fn setup_parses_installer_progress() {
        let p = parse_tl_progress("Installing [0123/4567, time/total: 01:23/12:34]: amsmath [345k]").unwrap();
        assert_eq!((p.n, p.total, p.elapsed, p.est_total, p.package.as_str(), p.size_kb), (123, 4567, Some(83), Some(754), "amsmath", Some(345)));
        assert_eq!(p.eta_secs(), Some(754 - 83));
        assert!((p.percent() - 83.0 / 754.0 * 100.0).abs() < 1e-9);
        let q = parse_tl_progress("Installing [1/6, time/total: ??:??/??:??]: hyphen-base [23k]").unwrap();
        assert_eq!((q.n, q.total, q.elapsed, q.package.as_str()), (1, 6, None, "hyphen-base"));
        assert!((q.percent() - 100.0 / 6.0).abs() < 1e-9);
        let old = parse_tl_progress("[123/456, 01:23/12:34] install: pkgname [12k]").unwrap();
        assert_eq!((old.n, old.total, old.package.as_str(), old.size_kb), (123, 456, "pkgname", Some(12)));
        let long = parse_tl_progress("Installing [4000/4567, time/total: 01:02:03/01:30:00]: collection-x [1k]").unwrap();
        assert_eq!((long.elapsed, long.est_total), (Some(3723), Some(5400)));
        assert!(parse_tl_progress("Loading https://mirror/tlnet/tlpkg/texlive.tlpdb").is_none());
        assert!(parse_tl_progress("running mktexlsr ...").is_none());
    }

    #[test]
    fn setup_tracks_install_phases() {
        let mut t = InstallTracker::default();
        assert_eq!(t.line("Loading https://mirror/tlnet/tlpkg/texlive.tlpdb").message, "Preparing the installation…");
        // Bootstrap batch: no package progress yet.
        let b = t.line("Installing [2/6, time/total: 00:00/00:00]: kpathsea [33k]");
        assert!(b.step.is_none() && b.percent.is_none());
        let m = t.line("Installing [0002/0350, time/total: 00:10/05:00]: 2up [5k]");
        assert_eq!((m.step.as_deref(), m.package.as_deref(), m.eta_secs), (Some("2/350"), Some("2up"), Some(290)));
        // A post-action inside the batch does not end it; the next unrelated line keeps the progress.
        assert_eq!(t.line("postaction install script for xetex: perl x.pl").step.as_deref(), Some("2/350"));
        t.line("Installing [0350/0350, time/total: 05:00/05:00]: zztex [100k]");
        let f = t.line("Time used for installing the packages: 05:00");
        assert!(f.message.starts_with("Finishing"), "{}", f.message);
        assert!(t.line("writing fmtutil.cnf to /x").message.starts_with("Finishing"));
    }

    #[test]
    fn setup_generates_profile() {
        let dir = if cfg!(windows) { PathBuf::from(r"C:\Users\Ann Lee\AppData\Local\VellTeX\texlive") } else { PathBuf::from("/home/ann/.local/share/VellTeX/texlive") };
        let p = texlive_profile("small", &dir).unwrap();
        let d = dir.to_string_lossy().replace('\\', "/");
        assert!(p.contains("selected_scheme scheme-small\n"));
        assert!(p.contains(&format!("TEXDIR {d}\n")));
        assert!(p.contains(&format!("TEXMFLOCAL {d}/texmf-local\n")));
        assert!(p.contains(&format!("TEXMFSYSVAR {d}/texmf-var\n")));
        assert!(p.contains(&format!("TEXMFHOME {d}/texmf-local\n")));
        for k in ["instopt_portable 1", "instopt_adjustpath 0", "instopt_adjustrepo 1", "instopt_letter 0", "tlpdbopt_install_docfiles 0", "tlpdbopt_install_srcfiles 0", "tlpdbopt_autobackup 0", "tlpdbopt_desktop_integration 0", "tlpdbopt_file_assocs 0", "tlpdbopt_w32_multi_user 0"] {
            assert!(p.lines().any(|l| l == k), "missing {k}");
        }
        assert!(!p.contains('\\'));
        assert!(texlive_profile("full", &dir).unwrap().contains("selected_scheme scheme-full\n"));
        assert!(texlive_profile("medium; rm", &dir).is_err());
        assert!(texlive_profile("small", Path::new("/opt/te,x")).is_err());
        assert!(texlive_profile("small", Path::new("/opt/te$x")).is_err());
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("vt_setup_test_{tag}_{}_{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn setup_safe_paths() {
        assert_eq!(safe_rel_path("a/b/c.txt").unwrap(), Path::new("a").join("b").join("c.txt"));
        assert_eq!(safe_rel_path("./a//b").unwrap(), Path::new("a").join("b"));
        for bad in ["../x", "a/../../x", "/etc/passwd", "\\\\server\\x", "C:/Windows/x", "C:x", "a/b:stream", "", ".", "a\0b"] {
            assert!(safe_rel_path(bad).is_none(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn setup_tar_extraction_rejects_traversal() {
        // A raw tar header with a `../` name (tar::Builder refuses to write one).
        let mut h = tar::Header::new_gnu();
        {
            let name = b"../evil.txt";
            let gnu = h.as_gnu_mut().unwrap();
            gnu.name[..name.len()].copy_from_slice(name);
        }
        h.set_size(4);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        let mut raw = Vec::new();
        raw.extend_from_slice(h.as_bytes());
        raw.extend_from_slice(b"evil");
        raw.resize(raw.len() + (512 - 4), 0);
        raw.resize(raw.len() + 1024, 0);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&raw).unwrap();
        let tgz = gz.finish().unwrap();

        let dest = tmpdir("tar");
        let lim = ExtractLimits { max_total: MIB, max_entries: 10, max_file: MIB };
        let err = extract_tar_gz_all(&tgz[..], &dest.join("out"), &lim, &|| false).unwrap_err();
        assert!(format!("{err:#}").contains("unsafe path"), "{err:#}");
        assert!(!dest.join("evil.txt").exists());

        // A good archive extracts, and the single-file extractor finds the binary.
        let mut b = tar::Builder::new(Vec::new());
        let mut gh = tar::Header::new_gnu();
        gh.set_size(5);
        gh.set_mode(0o755);
        gh.set_cksum();
        b.append_data(&mut gh, "pandoc-3.14/bin/pandoc", &b"hello"[..]).unwrap();
        let mut gh2 = tar::Header::new_gnu();
        gh2.set_size(2);
        gh2.set_mode(0o644);
        gh2.set_cksum();
        b.append_data(&mut gh2, "pandoc-3.14/share/man/pandoc.1.gz", &b"xx"[..]).unwrap();
        let raw = b.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&raw).unwrap();
        let tgz = gz.finish().unwrap();
        let out = dest.join("good");
        std::fs::create_dir_all(&out).unwrap();
        assert_eq!(extract_tar_gz_all(&tgz[..], &out, &lim, &|| false).unwrap(), 2);
        assert_eq!(std::fs::read(out.join("pandoc-3.14/bin/pandoc")).unwrap(), b"hello");
        let single = dest.join("pandoc-single");
        extract_single_from_tar_gz(&tgz[..], "pandoc", &single, MIB).unwrap();
        assert_eq!(std::fs::read(&single).unwrap(), b"hello");
        // Size cap.
        assert!(extract_single_from_tar_gz(&tgz[..], "pandoc", &dest.join("capped"), 3).is_err());
        let _ = std::fs::remove_dir_all(&dest);
    }

    #[test]
    fn setup_zip_extraction_rejects_traversal() {
        let dest = tmpdir("zip");
        let bad = dest.join("bad.zip");
        {
            let mut zw = zip::ZipWriter::new(std::fs::File::create(&bad).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            zw.start_file("ok/readme.txt", o).unwrap();
            zw.write_all(b"ok").unwrap();
            zw.start_file("../evil.txt", o).unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }
        let lim = ExtractLimits { max_total: MIB, max_entries: 10, max_file: MIB };
        let out = dest.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let err = extract_zip_all(&bad, &out, &lim, &|| false).unwrap_err();
        assert!(format!("{err:#}").contains("unsafe path"), "{err:#}");
        assert!(!dest.join("evil.txt").exists());

        let good = dest.join("good.zip");
        {
            let mut zw = zip::ZipWriter::new(std::fs::File::create(&good).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            zw.add_directory("pandoc-3.14/", o).unwrap();
            zw.start_file("pandoc-3.14/pandoc.exe", o).unwrap();
            zw.write_all(b"MZbinary").unwrap();
            zw.start_file("pandoc-3.14/MANUAL.html", o).unwrap();
            zw.write_all(b"<html>").unwrap();
            zw.finish().unwrap();
        }
        let out2 = dest.join("out2");
        std::fs::create_dir_all(&out2).unwrap();
        assert_eq!(extract_zip_all(&good, &out2, &lim, &|| false).unwrap(), 2);
        let single = dest.join("single.exe");
        extract_single_from_zip(&good, "pandoc.exe", &single, MIB).unwrap();
        assert_eq!(std::fs::read(&single).unwrap(), b"MZbinary");
        assert!(extract_single_from_zip(&good, "pandoc", &dest.join("none"), MIB).is_err());
        // Total-size cap.
        let tiny = ExtractLimits { max_total: 4, max_entries: 10, max_file: MIB };
        let out3 = dest.join("out3");
        std::fs::create_dir_all(&out3).unwrap();
        assert!(extract_zip_all(&good, &out3, &tiny, &|| false).is_err());
        let _ = std::fs::remove_dir_all(&dest);
    }

    #[test]
    fn setup_redirect_hosts() {
        assert!(redirect_host_allowed("github.com", "release-assets.githubusercontent.com"));
        assert!(redirect_host_allowed("github.com", "objects.githubusercontent.com"));
        assert!(!redirect_host_allowed("github.com", "evil.example.com"));
        assert!(redirect_host_allowed("mirror.ctan.org", "mirrors.example.edu"));
        assert!(!redirect_host_allowed("mirror.ctan.org", "127.0.0.1"));
        assert!(!redirect_host_allowed("mirror.ctan.org", "localhost"));
        assert!(!redirect_host_allowed("example.com", "github.com"));
        assert!(initial_url_allowed(&reqwest::Url::parse(TL_INSTALLER_UNIX).unwrap()));
        assert!(!initial_url_allowed(&reqwest::Url::parse("http://mirror.ctan.org/x").unwrap()));
        assert!(!initial_url_allowed(&reqwest::Url::parse("https://example.com/x").unwrap()));
    }

    #[test]
    fn setup_jobs_are_exclusive() {
        let (slot, _rx) = claim_job("pandoc").unwrap();
        assert!(claim_job("pandoc").is_err());
        drop(slot);
        assert!(claim_job("pandoc").is_ok());
        assert!(job_kind("rm -rf").is_err());
    }

    #[test]
    fn setup_install_dir_for_a_picked_folder() {
        let base = if cfg!(windows) { PathBuf::from(r"D:\Tools") } else { PathBuf::from("/opt/tools") };
        assert_eq!(install_dir_for_choice(&base, "texlive"), base.join("texlive"));
        assert_eq!(install_dir_for_choice(&base.join("TeXLive"), "texlive"), base.join("TeXLive"));
        assert_eq!(install_dir_for_choice(&base.join("pandoc"), "pandoc"), base.join("pandoc"));
        assert_eq!(install_dir_for_choice(&base.join("texlive2026"), "texlive"), base.join("texlive2026").join("texlive"));
        let drive = if cfg!(windows) { PathBuf::from(r"D:\") } else { PathBuf::from("/") };
        assert_eq!(install_dir_for_choice(&drive, "texlive"), drive.join("texlive"));
    }

    #[test]
    fn setup_checks_a_chosen_folder() {
        let root = tmpdir("choose");
        // A new folder inside a writable one is fine, and the write test leaves nothing behind.
        assert!(check_install_dir(&root.join("new").join("texlive"), "tex").unwrap().is_none());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        // Relative paths, files, and characters that install-tl rejects are refused.
        assert!(check_install_dir(Path::new("relative/texlive"), "tex").is_err());
        std::fs::write(root.join("file"), b"x").unwrap();
        assert!(check_install_dir(&root.join("file"), "pandoc").is_err());
        assert!(check_install_dir(&root.join("a;b").join("texlive"), "tex").is_err());
        assert!(check_install_dir(&root.join("a;b").join("pandoc"), "pandoc").is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn setup_warns_about_synced_folders() {
        let home = if cfg!(windows) { PathBuf::from(r"C:\Users\someone") } else { PathBuf::from("/home/someone") };
        assert!(sync_warning(&home.join("OneDrive - Contoso").join("texlive")).unwrap().contains("OneDrive"));
        assert!(sync_warning(&home.join("Dropbox").join("tools").join("texlive")).unwrap().contains("Dropbox"));
        let icloud = home.join("Library").join("Mobile Documents").join("com~apple~CloudDocs").join("texlive");
        assert!(sync_warning(&icloud).unwrap().contains("iCloud"));
        assert!(sync_warning(&home.join("AppData").join("Local").join("VellTeX").join("texlive")).is_none());
    }

    #[test]
    fn setup_marker_names_its_folder() {
        let root = tmpdir("marker");
        let other = root.join("elsewhere").join("texlive");
        assert!(!marker_names(&root, &texlive_dir(&root)));
        // A marker from before folders could be chosen means the default folder next to it.
        std::fs::write(incomplete_marker(&root), "VellTeX is installing TeX Live here\n").unwrap();
        assert!(marker_names(&root, &texlive_dir(&root)));
        assert!(!marker_names(&root, &other));
        std::fs::write(incomplete_marker(&root), format!("note\n{MARKER_TEXDIR}{}\n", other.display())).unwrap();
        assert!(marker_names(&root, &other));
        assert!(!marker_names(&root, &texlive_dir(&root)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn setup_never_installs_into_a_folder_with_other_files() {
        let root = tmpdir("in_use");
        let texdir = root.join("mine").join("texlive");
        std::fs::create_dir_all(&texdir).unwrap();
        std::fs::write(texdir.join("thesis.tex"), b"keep me").unwrap();
        let (job, _tx) = print_job("tex");
        let err = install_texlive_into(&texdir, &root.join("state"), "small", &job).await.unwrap_err();
        assert!(format!("{err:#}").contains("already contains files"), "{err:#}");
        assert!(texdir.join("thesis.tex").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn print_job(kind: &'static str) -> (Job, watch::Sender<bool>) {
        let (tx, rx) = watch::channel(false);
        let report: Reporter = Arc::new(|p: SetupProgress| {
            if !matches!(p.phase.as_str(), "download") || p.percent.map(|x| x == 0.0 || x >= 100.0).unwrap_or(true) {
                eprintln!("[{}] {} {:?} {}", p.kind, p.phase, p.percent.map(|x| x.round()), p.message);
            }
        });
        (Job::new(kind, report, rx), tx)
    }

    /// Real end-to-end Pandoc install into a temporary root (network; run manually):
    /// `cargo test -p velltex setup_e2e_pandoc -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn setup_e2e_pandoc() {
        let root = tmpdir("e2e_pandoc");
        let (job, _tx) = print_job("pandoc");
        let dir = install_dir_for_choice(&root, "pandoc");
        let (path, version) = install_pandoc_into(&dir, &job).await.unwrap();
        eprintln!("installed {} -> {version}", path.display());
        assert_eq!(path, root.join("pandoc").join(pandoc_exe_name()));
        assert!(version.starts_with("Pandoc "));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Real download + extraction of the TeX Live installer, profile generation and
    /// `install-tl -print-platform` (no installation). Run manually:
    /// `cargo test -p velltex setup_e2e_texlive_prepare -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn setup_e2e_texlive_prepare() {
        let root = tmpdir("e2e_tl");
        let (job, _tx) = print_job("tex");
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let dir = prepare_texlive_installer(&work, &job).await.unwrap();
        eprintln!("installer in {}", dir.display());
        let profile = texlive_profile("small", &texlive_dir(&root)).unwrap();
        // Every key we write must be known to this installer release.
        let mut known = std::fs::read_to_string(dir.join("install-tl")).unwrap();
        known.push_str(&std::fs::read_to_string(dir.join("tlpkg/TeXLive/TLConfig.pm")).unwrap_or_default());
        for line in profile.lines().filter(|l| !l.starts_with('#')) {
            let key = line.split_whitespace().next().unwrap();
            let bare = key.strip_prefix("tlpdbopt_").unwrap_or(key);
            assert!(known.contains(key) || known.contains(&format!("'{bare}'")) || known.contains(&format!("\"{bare}\"")), "unknown profile key {key}");
        }
        let platform = run_installer_query(&dir, "-print-platform").await.unwrap();
        eprintln!("install-tl -print-platform: {platform}");
        assert!(!platform.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Real start of a scheme-small install with our profile, cancelled as soon as the first
    /// packages are being installed: checks profile acceptance, progress parsing, killing the
    /// process tree and removing the partial TEXDIR. Run manually:
    /// `cargo test -p velltex setup_e2e_texlive_cancel -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn setup_e2e_texlive_cancel() {
        let root = tmpdir("e2e_tl_cancel");
        let (tx, rx) = watch::channel(false);
        let tx = Arc::new(tx);
        let seen = Arc::new(Mutex::new(Vec::<SetupProgress>::new()));
        let (tx2, seen2) = (tx.clone(), seen.clone());
        let report: Reporter = Arc::new(move |p: SetupProgress| {
            if p.phase != "download" {
                eprintln!("[tex] {} {:?} {} {:?} {:?} eta={:?}", p.phase, p.percent.map(|x| x.round()), p.message, p.step, p.package, p.eta_secs);
            }
            if p.phase == "install" && p.step.is_some() {
                let _ = tx2.send(true);
            }
            seen2.lock().push(p);
        });
        let job = Job::new("tex", report, rx);
        let t0 = Instant::now();
        let err = tokio::time::timeout(Duration::from_secs(900), install_texlive_into(&texlive_dir(&root), &root, "small", &job)).await.expect("timed out").unwrap_err();
        eprintln!("result after {:?}: {err:#}", t0.elapsed());
        eprintln!("log tail:\n{}", job.tail(15).join("\n"));
        assert!(is_cancelled(&err), "expected a cancel, got {err:#}");
        assert!(seen.lock().iter().any(|p| p.step.is_some() && p.package.is_some()), "no package progress was parsed");
        assert!(!texlive_dir(&root).exists(), "partial TEXDIR was not removed");
        assert!(!incomplete_marker(&root).exists());
        drop(tx);
        let _ = std::fs::remove_dir_all(&root);
    }
}
