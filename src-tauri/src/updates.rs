//! In-app updates (Settings → Updates).
//!
//! Every release publishes a signed update manifest, `latest.json`, next to its installers on GitHub
//! (built by `scripts/updater-manifest.mjs` in `.github/workflows/release.yml`). The updater plugin
//! reads it from the endpoint in `tauri.conf.json`, downloads the file meant for this kind of install
//! and checks its minisign signature against the public key in `tauri.conf.json` before anything is
//! run or replaced, so a tampered download is refused.
//!
//! * Installed copies (Windows `setup.exe` / `.msi`, the macOS `.app`, Linux AppImage / `.deb` /
//!   `.rpm`) update through the plugin. On Windows it starts the installer in passive mode (a
//!   progress bar, no questions) and quits; the installer reopens VellTeX. Elsewhere it replaces the
//!   app in place and VellTeX restarts itself.
//! * The Windows portable copy (marked by [`PORTABLE_MARKER`] next to the executable) downloads the
//!   new portable zip and swaps its files in place: the running executable is renamed aside, which
//!   Windows allows, and the leftovers are deleted at the next start ([`cleanup_after_update`]).
//! * Copies that were not installed from a release (development builds) can check for updates but
//!   not install them; Settings links to the download page instead.

use crate::util::CmdResult;
use anyhow::{anyhow, Context};
use parking_lot::Mutex;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Runtime, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::watch;

/// File shipped in the Windows portable zip, next to `VellTeX.exe`.
pub const PORTABLE_MARKER: &str = "VellTeX-portable.txt";
/// Name of the executable inside the portable zip.
const PORTABLE_EXE: &str = "VellTeX.exe";
/// Suffix of files and folders set aside by a portable update; deleted at the next start.
const OLD_SUFFIX: &str = ".velltex-old";
/// Folder (next to the portable executable) the new version is unpacked into before the swap.
const STAGING_DIR: &str = ".velltex-update";
/// Where people can download a release by hand.
pub const RELEASES_PAGE: &str = "https://github.com/Kanggod9/VellTeX/releases";

/// How this copy of VellTeX was installed, which decides how it is updated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallKind {
    /// Windows `*-setup.exe` (NSIS), per user.
    Nsis,
    /// Windows `.msi` (WiX).
    Msi,
    /// The Windows portable zip.
    Portable,
    /// A macOS `.app` (from the `.dmg`).
    App,
    /// A Linux AppImage.
    AppImage,
    /// A Linux `.deb` package.
    Deb,
    /// A Linux `.rpm` package.
    Rpm,
    /// Not installed from a release, e.g. a development build: check only.
    Unbundled,
}

impl InstallKind {
    pub fn can_install(self) -> bool {
        self != InstallKind::Unbundled
    }

    /// The `platforms` key the portable copy reads from `latest.json`; the plugin picks the key
    /// itself for every other kind (`{os}-{arch}-{installer}`, then `{os}-{arch}`).
    fn manifest_target(self) -> Option<String> {
        (self == InstallKind::Portable).then(|| format!("windows-{}-portable", std::env::consts::ARCH))
    }
}

/// Work out how the running copy was installed. The bundler stamps the installer type into the
/// executable, but the executable it stamps is also the one copied into the portable zip and the
/// one a developer runs from `target/`, so each type is confirmed by where the program lives.
pub fn install_kind() -> InstallKind {
    let Ok(exe) = std::env::current_exe() else { return InstallKind::Unbundled };
    let exe = dunce_path(&exe);
    let has_appimage = std::env::var_os("APPIMAGE").is_some_and(|v| !v.is_empty());
    detect_install_kind(&exe, tauri::utils::platform::bundle_type(), has_appimage)
}

fn detect_install_kind(exe: &Path, bundle: Option<tauri::utils::config::BundleType>, appimage_env: bool) -> InstallKind {
    use tauri::utils::config::BundleType as B;
    let dir = exe.parent().unwrap_or(Path::new(""));
    if is_agent_launcher(exe) {
        return InstallKind::Unbundled;
    }
    if cfg!(windows) && dir.join(PORTABLE_MARKER).is_file() {
        return InstallKind::Portable;
    }
    let exe_str = exe.to_string_lossy();
    match bundle {
        // The NSIS installer writes its uninstaller into the install folder.
        Some(B::Nsis) if dir.join("uninstall.exe").is_file() => InstallKind::Nsis,
        Some(B::Msi) if !is_build_output(dir) => InstallKind::Msi,
        Some(B::AppImage) if appimage_env => InstallKind::AppImage,
        Some(B::Deb) if exe.starts_with("/usr") => InstallKind::Deb,
        Some(B::Rpm) if exe.starts_with("/usr") => InstallKind::Rpm,
        Some(B::App) | Some(B::Dmg)
            if exe_str.contains(".app/Contents/MacOS/")
                && !exe_str.contains("/AppTranslocation/")
                && !exe_str.starts_with("/Volumes/") =>
        {
            InstallKind::App
        }
        _ => InstallKind::Unbundled,
    }
}

/// The Windows MCP launcher copy (`~/.velltex/agent/bin/velltex-mcp.exe`) is not an install folder.
fn is_agent_launcher(exe: &Path) -> bool {
    exe.to_string_lossy()
        .rsplit(['/', '\\'])
        .next()
        .map(|n| n.eq_ignore_ascii_case("velltex-mcp.exe"))
        .unwrap_or(false)
}

/// A Cargo build folder (`…/target/release`, `…/target-rel/debug`, `…/target/<triple>/release`, …).
fn is_build_output(dir: &Path) -> bool {
    let mut parts = dir.components().rev().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    let leaf = parts.next().unwrap_or_default();
    if leaf != "release" && leaf != "debug" {
        return false;
    }
    let parent = parts.next().unwrap_or_default();
    if parent.starts_with("target") {
        return true;
    }
    let grandparent = parts.next().unwrap_or_default();
    grandparent.starts_with("target")
}

/// `current_exe` can return a `\\?\` path on Windows; strip it for comparisons and display.
fn dunce_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

// ------------------------------------------------------------------ state

/// The update found by the last check and, once downloaded and verified, its bytes.
#[derive(Default)]
pub struct UpdateState {
    found: Mutex<Option<Update>>,
    bytes: Mutex<Option<(String, Vec<u8>)>>,
    cancel: Mutex<Option<watch::Sender<bool>>>,
    busy: tokio::sync::Mutex<()>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    pub install_kind: InstallKind,
    pub can_install: bool,
    pub releases_page: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AvailableUpdate {
    pub version: String,
    /// RFC 3339, when the release was published.
    pub date: Option<String>,
    /// What's new (Markdown from the release notes).
    pub notes: String,
    /// Whether this version is already downloaded and verified.
    pub downloaded: bool,
}

/// Payload of the `update-progress` event.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Progress {
    downloaded: u64,
    total: Option<u64>,
}

/// Maximum update archive/installer size buffered in memory (256 MiB).
const MAX_UPDATE_BYTES: u64 = 256 * 1024 * 1024;

fn validate_download_url(url: &reqwest::Url) -> anyhow::Result<()> {
    if cfg!(debug_assertions) && std::env::var_os("VELLTEX_UPDATE_ENDPOINT").is_some() {
        return Ok(());
    }
    if url.scheme() != "https" {
        anyhow::bail!("refusing non-HTTPS update download URL: {url}");
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let allowed = host == "github.com" || host.ends_with(".githubusercontent.com");
    if !allowed {
        anyhow::bail!("refusing update download from untrusted host: {host}");
    }
    Ok(())
}

fn updater<R: Runtime>(app: &AppHandle<R>, kind: InstallKind) -> anyhow::Result<tauri_plugin_updater::Updater> {
    // Windows installers: the plugin exits the process itself, so preserve Tauri's own cleanup and
    // close the agent API before exit.
    let app_for_exit = app.clone();
    let mut b = app
        .updater_builder()
        .timeout(Duration::from_secs(60))
        .on_before_exit(move || {
            vt_agent::relay::shutdown();
            app_for_exit.cleanup_before_exit();
        });
    if let Some(target) = kind.manifest_target() {
        b = b.target(target);
    }
    // Development builds only: point at a local test server and test key (see docs/RELEASING.md).
    if cfg!(debug_assertions) {
        if let Ok(url) = std::env::var("VELLTEX_UPDATE_ENDPOINT") {
            b = b.endpoints(vec![url.parse().context("VELLTEX_UPDATE_ENDPOINT is not a URL")?])?;
        }
        if let Ok(key) = std::env::var("VELLTEX_UPDATE_PUBKEY") {
            b = b.pubkey(key);
        }
    }
    Ok(b.build()?)
}

fn describe(u: &Update, downloaded: bool) -> AvailableUpdate {
    AvailableUpdate {
        version: u.version.clone(),
        date: u.raw_json.get("pub_date").and_then(|d| d.as_str()).map(str::to_string),
        notes: u.body.clone().unwrap_or_default(),
        downloaded,
    }
}

/// Plain-language reasons for the errors people actually meet.
fn friendly(e: tauri_plugin_updater::Error) -> anyhow::Error {
    use tauri_plugin_updater::Error as E;
    match e {
        E::Reqwest(err) if err.is_connect() || err.is_timeout() => {
            anyhow!("Could not reach GitHub. Check your internet connection and try again. ({err})")
        }
        E::ReleaseNotFound => anyhow!("GitHub has no update information for the newest release yet. Try again later."),
        E::Minisign(_) | E::Base64(_) | E::SignatureUtf8(_) | E::SignedVersionMismatch { .. } | E::MissingSignedVersion => {
            anyhow!("The downloaded update failed its signature check and was discarded. ({e})")
        }
        E::TargetNotFound(_) | E::TargetsNotFound(_) => {
            anyhow!("The newest release has no update for this system yet. Try again later, or download it from {RELEASES_PAGE}.")
        }
        other => anyhow!(other),
    }
}

// ------------------------------------------------------------------ commands

#[tauri::command]
pub async fn update_info() -> CmdResult<UpdateInfo> {
    let kind = install_kind();
    Ok(UpdateInfo {
        current_version: env!("CARGO_PKG_VERSION").into(),
        install_kind: kind,
        can_install: kind.can_install(),
        releases_page: RELEASES_PAGE.into(),
    })
}

/// Ask GitHub for the newest release. `None` means this copy is up to date.
#[tauri::command]
pub async fn update_check<R: Runtime>(app: AppHandle<R>, updates: State<'_, UpdateState>) -> CmdResult<Option<AvailableUpdate>> {
    let _busy = updates.busy.lock().await;
    let found = updater(&app, install_kind())?.check().await.map_err(friendly)?;
    if let Some(u) = &found {
        validate_download_url(&u.download_url)?;
    }
    let downloaded = match &found {
        Some(u) => updates.bytes.lock().as_ref().is_some_and(|(v, _)| *v == u.version),
        None => false,
    };
    if !downloaded {
        *updates.bytes.lock() = None;
    }
    let out = found.as_ref().map(|u| describe(u, downloaded));
    *updates.found.lock() = found;
    Ok(out)
}

/// Download the update found by the last check and verify its signature. Progress is reported
/// with `update-progress` events.
#[tauri::command]
pub async fn update_download<R: Runtime>(app: AppHandle<R>, updates: State<'_, UpdateState>) -> CmdResult<()> {
    if !install_kind().can_install() {
        return Err(anyhow!("This copy of VellTeX was not installed from a release, so it cannot update itself. Download the new version from {RELEASES_PAGE}.").into());
    }
    let Ok(_busy) = updates.busy.try_lock() else {
        return Err(anyhow!("An update is already being downloaded or installed.").into());
    };
    let update = updates.found.lock().clone().ok_or_else(|| anyhow!("Check for updates first."))?;
    validate_download_url(&update.download_url)?;
    if updates.bytes.lock().as_ref().is_some_and(|(v, _)| *v == update.version) {
        return Ok(());
    }
    let (tx, mut rx) = watch::channel(false);
    let tx_limit = tx.clone();
    *updates.cancel.lock() = Some(tx);

    let oversize = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let oversize_cb = oversize.clone();
    let mut done: u64 = 0;
    let mut last: Option<Instant> = None;
    let progress_app = app.clone();
    let download = update.download(
        move |chunk, total| {
            done = done.saturating_add(chunk as u64);
            if done > MAX_UPDATE_BYTES || total.is_some_and(|t| t > MAX_UPDATE_BYTES) {
                oversize_cb.store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = tx_limit.send(true);
                return;
            }
            if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(120)) || total.is_some_and(|t| done >= t) {
                last = Some(Instant::now());
                let _ = progress_app.emit("update-progress", Progress { downloaded: done, total });
            }
        },
        || {},
    );
    let result = tokio::select! {
        r = download => r.map_err(friendly),
        _ = rx.wait_for(|c| *c) => {
            if oversize.load(std::sync::atomic::Ordering::SeqCst) {
                Err(anyhow!("The update download exceeded the {} MiB safety limit.", MAX_UPDATE_BYTES / (1024 * 1024)))
            } else {
                Err(anyhow!("Download cancelled."))
            }
        }
    };
    *updates.cancel.lock() = None;
    let bytes = result?;
    *updates.bytes.lock() = Some((update.version.clone(), bytes));
    Ok(())
}

#[tauri::command]
pub async fn update_cancel(updates: State<'_, UpdateState>) -> CmdResult<bool> {
    Ok(match updates.cancel.lock().as_ref() {
        Some(tx) => tx.send(true).is_ok(),
        None => false,
    })
}

/// Install the downloaded update and restart. The webview saves every open file first.
#[tauri::command]
pub async fn update_install<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, std::sync::Arc<crate::state::AppState>>,
    updates: State<'_, UpdateState>,
) -> CmdResult<()> {
    let kind = install_kind();
    if !kind.can_install() {
        return Err(anyhow!("This copy of VellTeX cannot update itself. Download the new version from {RELEASES_PAGE}.").into());
    }
    let Ok(_busy) = updates.busy.try_lock() else {
        return Err(anyhow!("An update is already being downloaded or installed.").into());
    };
    let update = updates.found.lock().clone().ok_or_else(|| anyhow!("Check for updates first."))?;
    let bytes = match updates.bytes.lock().take() {
        Some((v, b)) if v == update.version => b,
        _ => return Err(anyhow!("Download the update first.").into()),
    };

    let agent_was_enabled = state.settings.bool_at("/agent/enabled").unwrap_or(true);
    let version = update.version.clone();
    let exe = dunce_path(&std::env::current_exe()?);
    let target = exe.clone();
    // Windows installers: the plugin starts the installer and exits this process. macOS/Linux: it
    // replaces the app. Portable copies: swap the files here after re-verifying the signature. The
    // bytes come back on failure so the install can be retried without downloading again.
    let (result, bytes) = tauri::async_runtime::spawn_blocking(move || {
        let r = if kind == InstallKind::Portable {
            update
                .verify(&bytes)
                .map_err(friendly)
                .and_then(|()| install_portable(&bytes, &target))
        } else {
            update.install(&bytes).map_err(|e| anyhow!("The update could not be installed: {e}"))
        };
        (r, bytes)
    })
    .await?;
    if let Err(e) = result {
        *updates.bytes.lock() = Some((version, bytes));
        // If `on_before_exit` shut down the agent relay before a cancelled/failed Windows UAC prompt,
        // bring the agent server back up so the still-running app remains usable.
        if agent_was_enabled {
            let _ = vt_agent::relay::set_enabled(true);
        }
        return Err(e.into());
    }
    vt_agent::relay::shutdown();
    if kind == InstallKind::Portable {
        // Start the new executable (now at the old path) and quit this one.
        if let Err(e) = std::process::Command::new(&exe).args(std::env::args_os().skip(1)).spawn() {
            if agent_was_enabled {
                let _ = vt_agent::relay::set_enabled(true);
            }
            return Err(anyhow!("The update is installed, but VellTeX could not restart automatically ({e}). Close and reopen VellTeX to use the new version.").into());
        }
        app.exit(0);
        return Ok(());
    }
    app.restart();
}

// ------------------------------------------------------------------ portable copies

/// Replace a portable copy with the files of a (verified) portable zip. Every file or folder the
/// zip brings is moved into place; what it replaces is renamed with [`OLD_SUFFIX`] first, so a
/// failure part-way through is rolled back, and the leftovers are deleted at the next start.
pub fn install_portable(zip_bytes: &[u8], exe: &Path) -> anyhow::Result<()> {
    let dir = exe.parent().context("cannot tell which folder VellTeX runs from")?;
    let staging = dir.join(STAGING_DIR);
    if staging.exists() {
        std::fs::remove_dir_all(&staging).with_context(|| format!("cannot clear {}", staging.display()))?;
    }
    std::fs::create_dir_all(&staging).with_context(|| format!("VellTeX cannot write to its folder {} (copy it somewhere you can write to, or download the update by hand)", dir.display()))?;
    let result = (|| {
        let archive = staging.join("update.zip");
        std::fs::write(&archive, zip_bytes)?;
        let unpacked = staging.join("files");
        std::fs::create_dir_all(&unpacked)?;
        let limits = crate::setup::ExtractLimits { max_total: 2 << 30, max_entries: 20_000, max_file: 1 << 30 };
        crate::setup::extract_zip_all(&archive, &unpacked, &limits, &|| false)?;
        let root = find_portable_root(&unpacked, 3).context("the update does not contain VellTeX.exe")?;
        swap_in(&root, dir, exe)
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// The folder in an unpacked portable zip that holds the executable and the marker.
fn find_portable_root(dir: &Path, depth: usize) -> Option<PathBuf> {
    if dir.join(PORTABLE_EXE).is_file() && dir.join(PORTABLE_MARKER).is_file() {
        return Some(dir.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    std::fs::read_dir(dir).ok()?.flatten().filter(|e| e.path().is_dir()).find_map(|e| find_portable_root(&e.path(), depth - 1))
}

/// A free name for setting `path` aside.
fn aside_name(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let first = path.with_file_name(format!("{name}{OLD_SUFFIX}"));
    if !first.exists() || remove_any(&first).is_ok() {
        return first;
    }
    // Still in use (e.g. an executable another VellTeX process runs): pick another name.
    (1..1000).map(|i| path.with_file_name(format!("{name}.{i}{OLD_SUFFIX}"))).find(|p| !p.exists()).unwrap_or(first)
}

fn remove_any(p: &Path) -> std::io::Result<()> {
    if p.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

/// Move everything in `new_root` into `dir`; the new executable takes the running one's name.
fn swap_in(new_root: &Path, dir: &Path, exe: &Path) -> anyhow::Result<()> {
    let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(new_root)? {
        let entry = entry?;
        let name = entry.file_name();
        let target = if name.to_string_lossy().eq_ignore_ascii_case(PORTABLE_EXE) { exe.to_path_buf() } else { dir.join(&name) };
        moves.push((entry.path(), target));
    }
    // The executable last, so a failure before it leaves the old version runnable.
    moves.sort_by_key(|(_, t)| t == exe);

    let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    for (src, target) in &moves {
        let step = (|| -> anyhow::Result<Option<PathBuf>> {
            let aside = if target.exists() {
                let a = aside_name(target);
                std::fs::rename(target, &a).with_context(|| format!("cannot move {} aside", target.display()))?;
                Some(a)
            } else {
                None
            };
            if let Err(e) = std::fs::rename(src, target) {
                if let Some(a) = &aside {
                    let _ = std::fs::rename(a, target);
                }
                return Err(e).with_context(|| format!("cannot put the new {} in place", target.display()));
            }
            Ok(aside)
        })();
        match step {
            Ok(aside) => done.push((target.clone(), aside)),
            Err(e) => {
                for (t, aside) in done.into_iter().rev() {
                    let _ = remove_any(&t);
                    if let Some(a) = aside {
                        let _ = std::fs::rename(&a, &t);
                    }
                }
                return Err(e);
            }
        }
    }
    Ok(())
}

/// Delete what a portable update set aside (the old executable can only go once it has exited).
pub fn cleanup_after_update() {
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(dir) = exe.parent() else { return };
    for delay_ms in [0u64, 150, 400, 1000] {
        if delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        if cleanup_dir(dir) {
            break;
        }
    }
}

fn cleanup_dir(dir: &Path) -> bool {
    let _ = std::fs::remove_dir_all(dir.join(STAGING_DIR));
    let Ok(entries) = std::fs::read_dir(dir) else { return true };
    let mut all_gone = true;
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().ends_with(OLD_SUFFIX) && remove_any(&e.path()).is_err() {
            all_gone = false;
        }
    }
    all_gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tauri::utils::config::BundleType;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vt-updates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn portable_zip(version: &str) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            let root = format!("VellTeX-{version}-windows-x64-portable");
            for (name, body) in [
                (format!("{root}/VellTeX.exe"), format!("exe {version}")),
                (format!("{root}/{PORTABLE_MARKER}"), "portable".to_string()),
                (format!("{root}/LICENSE"), "MIT".to_string()),
                (format!("{root}/templates/article/main.tex"), format!("template {version}")),
            ] {
                z.start_file(name, o).unwrap();
                z.write_all(body.as_bytes()).unwrap();
            }
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn updates_install_kind_is_confirmed_by_location() {
        let d = tmp("kind");
        let exe = d.join("VellTeX.exe");
        std::fs::write(&exe, "x").unwrap();
        // A stamped executable outside an install folder is a developer or portable build.
        assert_eq!(detect_install_kind(&exe, Some(BundleType::Nsis), false), InstallKind::Unbundled);
        std::fs::write(d.join("uninstall.exe"), "x").unwrap();
        assert_eq!(detect_install_kind(&exe, Some(BundleType::Nsis), false), InstallKind::Nsis);
        assert_eq!(detect_install_kind(&exe, None, false), InstallKind::Unbundled);
        assert_eq!(detect_install_kind(Path::new("/home/me/src/target/release/velltex"), Some(BundleType::Msi), false), InstallKind::Unbundled);
        assert_eq!(detect_install_kind(Path::new("/opt/VellTeX/VellTeX.exe"), Some(BundleType::Msi), false), InstallKind::Msi);
        assert_eq!(detect_install_kind(Path::new("/usr/bin/velltex"), Some(BundleType::Deb), false), InstallKind::Deb);
        assert_eq!(detect_install_kind(Path::new("/home/me/target/release/velltex"), Some(BundleType::Rpm), false), InstallKind::Unbundled);
        assert_eq!(detect_install_kind(Path::new("/tmp/.mount_x/usr/bin/velltex"), Some(BundleType::AppImage), true), InstallKind::AppImage);
        assert_eq!(detect_install_kind(Path::new("/tmp/.mount_x/usr/bin/velltex"), Some(BundleType::AppImage), false), InstallKind::Unbundled);
        assert_eq!(detect_install_kind(Path::new("/Applications/VellTeX.app/Contents/MacOS/velltex"), Some(BundleType::App), false), InstallKind::App);
        assert_eq!(detect_install_kind(Path::new("/Volumes/VellTeX/VellTeX.app/Contents/MacOS/velltex"), Some(BundleType::App), false), InstallKind::Unbundled);
        assert_eq!(
            detect_install_kind(
                Path::new("/private/var/folders/x/AppTranslocation/ABC/d/VellTeX.app/Contents/MacOS/velltex"),
                Some(BundleType::App),
                false,
            ),
            InstallKind::Unbundled
        );
        assert_eq!(detect_install_kind(Path::new("/home/me/.velltex/agent/bin/velltex-mcp.exe"), Some(BundleType::Msi), false), InstallKind::Unbundled);
        if cfg!(windows) {
            std::fs::write(d.join(PORTABLE_MARKER), "x").unwrap();
            assert_eq!(detect_install_kind(&exe, Some(BundleType::Nsis), false), InstallKind::Portable);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn updates_download_url_requires_https_github() {
        assert!(validate_download_url(&reqwest::Url::parse("https://github.com/Kanggod9/VellTeX/releases/download/v0.1.10/a.exe").unwrap()).is_ok());
        assert!(validate_download_url(&reqwest::Url::parse("https://objects.githubusercontent.com/github-production-release-asset/a.exe").unwrap()).is_ok());
        assert!(validate_download_url(&reqwest::Url::parse("http://github.com/Kanggod9/VellTeX/a.exe").unwrap()).is_err());
        assert!(validate_download_url(&reqwest::Url::parse("https://evil.example.com/a.exe").unwrap()).is_err());
        assert!(validate_download_url(&reqwest::Url::parse("https://evil-github.com/a.exe").unwrap()).is_err());
    }

    #[test]
    fn updates_portable_copy_is_replaced_in_place() {
        let d = tmp("portable");
        let exe = d.join("VellTeX.exe");
        std::fs::write(&exe, "exe 1.0.0").unwrap();
        std::fs::write(d.join(PORTABLE_MARKER), "portable").unwrap();
        std::fs::create_dir_all(d.join("templates/old-only")).unwrap();
        std::fs::write(d.join("templates/old-only/main.tex"), "old").unwrap();
        std::fs::write(d.join("my-notes.txt"), "keep me").unwrap();

        install_portable(&portable_zip("2.0.0"), &exe).unwrap();
        assert_eq!(read(&exe), "exe 2.0.0");
        assert_eq!(read(&d.join("templates/article/main.tex")), "template 2.0.0");
        assert!(!d.join("templates/old-only").exists(), "the templates folder is replaced as a whole");
        assert_eq!(read(&d.join("my-notes.txt")), "keep me", "files the zip does not bring are left alone");
        assert_eq!(read(&d.join(format!("VellTeX.exe{OLD_SUFFIX}"))), "exe 1.0.0");
        assert!(!d.join(STAGING_DIR).exists());

        // A second update while the first leftovers are still there.
        install_portable(&portable_zip("3.0.0"), &exe).unwrap();
        assert_eq!(read(&exe), "exe 3.0.0");

        cleanup_dir(&d);
        let left: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(left.iter().all(|n| !n.ends_with(OLD_SUFFIX)), "{left:?}");
        assert_eq!(read(&d.join("my-notes.txt")), "keep me");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn updates_a_bad_portable_zip_changes_nothing() {
        let d = tmp("badzip");
        let exe = d.join("VellTeX.exe");
        std::fs::write(&exe, "exe 1.0.0").unwrap();
        assert!(install_portable(b"not a zip", &exe).is_err());
        // A zip without the executable.
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file("readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"hi").unwrap();
            z.finish().unwrap();
        }
        assert!(install_portable(&buf.into_inner(), &exe).is_err());
        assert_eq!(read(&exe), "exe 1.0.0");
        assert!(!d.join(STAGING_DIR).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn updates_cargo_build_folders_are_recognised() {
        assert!(is_build_output(Path::new("/x/target/release")));
        assert!(is_build_output(Path::new("/x/target-rel/release")));
        assert!(is_build_output(Path::new("/x/target/x86_64-pc-windows-msvc/release")));
        assert!(is_build_output(Path::new("/x/target/debug")));
        assert!(!is_build_output(Path::new("/opt/VellTeX")));
    }
}
