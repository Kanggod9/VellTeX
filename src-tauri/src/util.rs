//! Shared helpers: error type for Tauri commands, safe path resolution, process helpers.

use serde::{Serialize, Serializer};
use std::path::{Component, Path, PathBuf};

/// Error type returned by Tauri commands. Wraps `anyhow::Error` and serializes to a string.
#[derive(Debug)]
pub struct Error(pub anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for Error {
    fn from(e: E) -> Self {
        Error(e.into())
    }
}

impl Serialize for Error {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("{:#}", self.0))
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.0)
    }
}

pub type CmdResult<T> = Result<T, Error>;

/// Settings, user templates and dictionaries:
/// Windows `%APPDATA%\VellTeX`, macOS `~/Library/Application Support/VellTeX`,
/// Linux `$XDG_CONFIG_HOME/VellTeX` (`~/.config/VellTeX`).
pub fn config_dir() -> PathBuf {
    if let Some(root) = std::env::var_os("VELLTEX_TEST_PROFILE") {
        return PathBuf::from(root).join("config");
    }
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("VellTeX")
}

/// Build caches, the TeX Live/Pandoc installed by VellTeX (never synced to the cloud):
/// Windows `%LOCALAPPDATA%\VellTeX`, macOS `~/Library/Application Support/VellTeX` (the same folder as
/// [`config_dir`]; the two never use the same names inside it), Linux `$XDG_DATA_HOME/VellTeX`
/// (`~/.local/share/VellTeX`).
pub fn local_dir() -> PathBuf {
    if let Some(root) = std::env::var_os("VELLTEX_TEST_PROFILE") {
        return PathBuf::from(root).join("data");
    }
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("VellTeX")
}

/// Short stable hash of a path, used to name per-project build directories.
pub fn path_key(p: &Path) -> String {
    let s = normalize_for_compare(p);
    let h = blake3::hash(s.as_bytes());
    h.to_hex()[..16].to_string()
}

/// Forward-slash form of a path for comparisons, lower-cased on Windows only.
///
/// Windows file systems are case-insensitive, so `C:\Users\Me` and `c:\users\me` are the same folder.
/// macOS volumes are usually case-insensitive too, but can be case-sensitive (APFS/HFS+ option), and
/// Linux file systems always are. Paths on macOS/Linux come from the OS (dialogs, `current_exe`,
/// directory listings) with their on-disk spelling, so comparing them exactly never treats two
/// different folders as one, which matters for the containment checks below.
/// Strip Windows extended-length path prefixes (`\\?\` and `\\?\UNC\`, or forward-slash variants)
/// without corrupting UNC paths (`\\?\UNC\server\share` -> `\\server\share`).
pub fn strip_win_verbatim(s: &str) -> String {
    let bytes = s.as_bytes();
    if bytes.len() >= 8 && bytes[..4] == *br"\\?\" && bytes[4..8].eq_ignore_ascii_case(b"UNC\\") {
        return format!(r"\\{}", &s[8..]);
    }
    if bytes.len() >= 8 && bytes[..4] == *b"//?/" && bytes[4..8].eq_ignore_ascii_case(b"UNC/") {
        return format!("//{}", &s[8..]);
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    if let Some(rest) = s.strip_prefix("//?/") {
        return rest.to_string();
    }
    s.to_string()
}

pub fn normalize_for_compare(p: &Path) -> String {
    let s = strip_win_verbatim(&p.to_string_lossy().replace('\\', "/"));
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

/// Returns true iff `candidate` is strictly inside `base` (or equals `base` when `allow_equal`).
/// Prevents sibling-prefix confusion (e.g. `builds_evil` vs `builds`) and rejects `..` components.
/// Symlinks and junctions *below* `base` are allowed only when their target stays inside `base`.
///
/// It deliberately does not compare `canonicalize(candidate)` with `canonicalize(base)` for plain
/// files: when VellTeX is started from a packaged (MSIX) app, Windows redirects writes under
/// `AppData` to a per-package folder, so files in the same logical folder canonicalize to different
/// physical paths and every build output would be rejected.
pub fn is_within_dir(base: &Path, candidate: &Path, allow_equal: bool) -> bool {
    if candidate.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let nb = normalize_for_compare(base);
    let nc = normalize_for_compare(candidate);
    if nb.is_empty() {
        return false;
    }
    if nc == nb {
        return allow_equal;
    }
    if !nc.starts_with(&format!("{nb}/")) {
        return false;
    }
    // Every existing link between `base` and `candidate` must resolve inside `base`.
    // (`is_symlink` is true for symlinks and junctions, not for OneDrive placeholders.)
    let mut canon_base: Option<String> = None;
    for anc in candidate.ancestors() {
        if normalize_for_compare(anc).len() <= nb.len() {
            break;
        }
        let Ok(md) = std::fs::symlink_metadata(anc) else { continue };
        if !md.file_type().is_symlink() {
            continue;
        }
        if canon_base.is_none() {
            match std::fs::canonicalize(base) {
                Ok(c) => canon_base = Some(normalize_for_compare(&c)),
                Err(_) => return false,
            }
        }
        let cb = canon_base.as_deref().unwrap_or_default();
        let Ok(target) = std::fs::canonicalize(anc) else { return false };
        let nt = normalize_for_compare(&target);
        if nt != cb && !nt.starts_with(&format!("{cb}/")) {
            return false;
        }
    }
    true
}

/// Resolve a project-relative path safely: rejects absolute paths, `..` escapes, and symlink escapes.
pub fn resolve_in(root: &Path, rel: &str) -> anyhow::Result<PathBuf> {
    let rel = rel.replace('\\', "/");
    let rel = rel.trim_start_matches("./");
    let p = Path::new(rel);
    let mut out = root.to_path_buf();
    for c in p.components() {
        match c {
            Component::Normal(x) => out.push(x),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                anyhow::bail!("path escapes the project: {rel}")
            }
        }
    }
    if root.exists() && !is_within_dir(root, &out, true) {
        anyhow::bail!("path escapes the project via symlink: {rel}");
    }
    Ok(out)
}

/// Project-relative path with forward slashes (case-insensitive on Windows).
/// `file` as a project-relative path when it lies inside `root`, also when the two are spelled through
/// different symlinks (macOS: `/var/folders/…` vs `/private/var/folders/…`, which TeX and SyncTeX
/// may report).
pub fn project_relative(root: &Path, file: &Path) -> Option<String> {
    if is_within_dir(root, file, false) {
        return Some(rel_path(root, file));
    }
    let (cr, cf) = (std::fs::canonicalize(root).ok()?, std::fs::canonicalize(file).ok()?);
    is_within_dir(&cr, &cf, false).then(|| rel_path(&cr, &cf))
}

pub fn rel_path(root: &Path, p: &Path) -> String {
    if let Ok(r) = p.strip_prefix(root) {
        return r.to_string_lossy().replace('\\', "/");
    }
    let nr = normalize_for_compare(root);
    let np = normalize_for_compare(p);
    if np.starts_with(&format!("{nr}/")) {
        // Count components of `root` to safely drop the same leading components from `p`
        // without slicing UTF-8 bytes by lowercased length.
        let r_comps: Vec<String> = root
            .components()
            .filter_map(|c| match c {
                Component::CurDir => None,
                other => Some(other.as_os_str().to_string_lossy().to_string()),
            })
            .collect();
        let p_comps: Vec<String> = p
            .components()
            .filter_map(|c| match c {
                Component::CurDir => None,
                other => Some(other.as_os_str().to_string_lossy().to_string()),
            })
            .collect();
        if p_comps.len() > r_comps.len() {
            return p_comps[r_comps.len()..].join("/");
        }
    }
    p.to_string_lossy().replace('\\', "/")
}

static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Write a file atomically (unique temp file + rename) so concurrent writes never collide and
/// cloud sync clients never see partial files.
pub fn write_atomic(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pid = std::process::id();
    let tmp = path.with_file_name(format!(
        ".{}.{pid}.{seq}.vt-tmp",
        path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()
    ));
    if let Err(e) = std::fs::write(&tmp, data) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            // Some sync clients lock the destination briefly; fall back to a direct write.
            let _ = std::fs::remove_file(&tmp);
            std::fs::write(path, data)?;
            Ok(())
        }
    }
}

/// Hide console windows for child processes (release builds use the GUI subsystem).
#[cfg(windows)]
pub fn hide_window_std(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}
#[cfg(not(windows))]
pub fn hide_window_std(_cmd: &mut std::process::Command) {}

#[cfg(windows)]
pub fn hide_window_tokio(cmd: &mut tokio::process::Command) {
    cmd.creation_flags(0x0800_0000);
}
#[cfg(not(windows))]
pub fn hide_window_tokio(_cmd: &mut tokio::process::Command) {}

/// Run a command synchronously, capturing stdout+stderr as lossy UTF-8.
pub fn run_capture(program: &Path, args: &[&str], cwd: Option<&Path>, path_prepend: Option<&Path>) -> anyhow::Result<(i32, String, String)> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args).stdin(std::process::Stdio::null());
    if let Some(c) = cwd {
        cmd.current_dir(c);
    }
    if let Some(bin) = path_prepend {
        cmd.env("PATH", prepend_path(bin));
    }
    hide_window_std(&mut cmd);
    let out = cmd.output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    ))
}

/// Wait for a child with the existing timeout and kill/reap policy. On timeout
/// the caller must not join readers whose pipes may still be open in a grandchild.
pub(crate) fn wait_for_child(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    const INTERVAL_MS: u32 = 25;
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::{Foundation::WAIT_FAILED, System::Threading::WaitForSingleObject};
            // Avoid adding the remainder of a polling interval to every short Git or TeX command.
            // SAFETY: the borrowed child owns the process handle throughout this bounded wait.
            if unsafe { WaitForSingleObject(child.as_raw_handle(), INTERVAL_MS) } != WAIT_FAILED {
                continue;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(INTERVAL_MS.into()));
    }
}

/// Run a command synchronously with a timeout and bounded output capture, killing the child on timeout.
pub fn run_capture_timeout(
    program: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    path_prepend: Option<&Path>,
    timeout: std::time::Duration,
) -> anyhow::Result<(i32, String, String)> {
    use std::io::Read;
    const MAX_CAPTURE_BYTES: u64 = 16 * 1024 * 1024;
    let mut cmd = std::process::Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(c) = cwd {
        cmd.current_dir(c);
    }
    if let Some(bin) = path_prepend {
        cmd.env("PATH", prepend_path(bin));
    }
    hide_window_std(&mut cmd);
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout {
            let _ = s.take(MAX_CAPTURE_BYTES).read_to_end(&mut buf);
        }
        buf
    });
    let t_err = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr {
            let _ = s.take(MAX_CAPTURE_BYTES).read_to_end(&mut buf);
        }
        buf
    });
    let Some(status) = wait_for_child(&mut child, timeout)? else {
        drop(t_out);
        drop(t_err);
        anyhow::bail!("{} timed out after {}s", program.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Command".into()), timeout.as_secs());
    };
    let out = t_out.join().unwrap_or_default();
    let err = t_err.join().unwrap_or_default();
    Ok((
        status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out).to_string(),
        String::from_utf8_lossy(&err).to_string(),
    ))
}

/// PATH with `dir` prepended.
pub fn prepend_path(dir: &Path) -> std::ffi::OsString {
    prepend_paths(&[dir.to_path_buf()])
}

/// PATH for child processes: `front` first, then the current PATH, then (macOS/Linux) the standard
/// tool folders from [`extra_bin_dirs`] that are missing from it. Uses the platform separator
/// (`;` on Windows, `:` elsewhere). On Windows this is exactly `front` + `%PATH%`.
pub fn prepend_paths(front: &[PathBuf]) -> std::ffi::OsString {
    let current: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    std::env::join_paths(path_entries(front, &current, &extra_bin_dirs())).unwrap_or_default()
}

/// `front`, then `current`, then the `extra` folders that are not listed yet (and exist).
fn path_entries(front: &[PathBuf], current: &[PathBuf], extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = front.to_vec();
    out.extend(current.iter().cloned());
    for e in extra {
        if !out.iter().any(|p| p == e) && e.is_dir() {
            out.push(e.clone());
        }
    }
    out
}

/// `name` + `.exe` on Windows, `name` elsewhere (for executables built from a known bin folder).
pub fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// Standard folders for command-line tools that a GUI app may not have on its PATH.
///
/// macOS apps started from Finder/Dock get only `/usr/bin:/bin:/usr/sbin:/sbin`, so Homebrew
/// (`/opt/homebrew/bin` on Apple silicon, `/usr/local/bin` on Intel), MacPorts and MacTeX's
/// `/Library/TeX/texbin` are missing. Linux desktop sessions usually pass the login PATH, but
/// `~/.local/bin` (pip/pipx, user installs) is often absent. Empty on Windows.
pub fn extra_bin_dirs() -> Vec<PathBuf> {
    #[allow(unused_mut)]
    let mut v: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "macos")]
    {
        for d in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin", "/Library/TeX/texbin"] {
            v.push(PathBuf::from(d));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(h) = dirs::home_dir() {
            v.push(h.join(".local").join("bin"));
        }
        for d in ["/usr/local/bin", "/usr/bin", "/bin"] {
            v.push(PathBuf::from(d));
        }
    }
    v
}

/// Append the folders from [`extra_bin_dirs`] that are missing from this process's PATH, so tools
/// found by [`which`] and spawned by child processes (git → credential helpers, latexmk → perl, …)
/// resolve the same way as in a terminal. Call once at startup, before any threads are spawned.
/// Does nothing on Windows.
pub fn fix_gui_path() {
    #[cfg(unix)]
    {
        let current: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        let entries = path_entries(&[], &current, &extra_bin_dirs());
        if entries.len() != current.len() {
            if let Ok(joined) = std::env::join_paths(entries) {
                std::env::set_var("PATH", joined);
            }
        }
    }
}

/// True for a regular file that can be executed (the execute bit on macOS/Linux).
pub fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// Whether the current user may create files in `dir` (or, if it does not exist yet, in its nearest
/// existing ancestor). Uses `access(W_OK)`, which honours ACLs and read-only mounts.
#[cfg(unix)]
pub fn is_dir_writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Some(existing) = dir.ancestors().find(|a| a.exists()) else { return false };
    let Ok(c) = std::ffi::CString::new(existing.as_os_str().as_bytes()) else { return false };
    // SAFETY: `c` is a valid NUL-terminated C string that outlives the call.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// Find an executable on PATH (absolute result), honouring PATHEXT on Windows. On macOS/Linux the
/// file must have an execute bit, and the folders from [`extra_bin_dirs`] are searched after PATH.
pub fn which(name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let path = std::env::var_os("PATH")?;
        let exts: Vec<String> = std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.BAT;.CMD".into())
            .split(';')
            .map(|s| s.to_lowercase())
            .collect();
        for dir in std::env::split_paths(&path) {
            let direct = dir.join(name);
            if direct.is_file() {
                return Some(direct);
            }
            for ext in &exts {
                let cand = dir.join(format!("{name}{ext}"));
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let current: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        path_entries(&[], &current, &extra_bin_dirs())
            .into_iter()
            .filter(|d| d.is_absolute())
            .map(|d| d.join(name))
            .find(|c| is_executable(c))
    }
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Text-like file extensions that the editor opens as text.
pub fn is_text_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "tex" | "bib" | "sty" | "cls" | "bst" | "bbx" | "cbx" | "lbx" | "dbx" | "cfg" | "def" | "clo" | "ltx"
            | "dtx" | "ins" | "txt" | "md" | "markdown" | "json" | "yaml" | "yml" | "toml" | "csv" | "tsv" | "dat"
            | "lua" | "py" | "r" | "m" | "jl" | "js" | "ts" | "sh" | "bat" | "ps1" | "xml" | "html" | "css"
            | "svg" | "tikz" | "pgf" | "asy" | "mp" | "gp" | "plt" | "latexmkrc" | "gitignore" | "rnw" | "rtex"
            | "typ" | "ist" | "xdy" | "glo" | "nlo" | "bbl" | "log" | "blg" | "aux" | "toc" | "lof" | "lot"
            | "out" | "idx" | "ind" | "ilg" | "cff" | "gnuplot" | "c" | "cpp" | "h" | "java" | "rs" | "go"
            | "ini" | "conf"
    )
}

pub fn is_text_file(p: &Path) -> bool {
    match p.extension() {
        Some(e) => is_text_ext(&e.to_string_lossy()),
        None => {
            let n = p.file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
            matches!(n.as_str(), "latexmkrc" | ".latexmkrc" | "makefile" | "readme" | "license" | ".gitignore")
        }
    }
}

/// A folder the `open_folder` command may show in the file manager: an existing absolute local
/// folder without `..` segments that is not an application/package bundle (opening a macOS `.app`
/// folder would launch the program, and Windows UNC paths can trigger outbound SMB auth).
pub fn folder_to_open(p: &str) -> anyhow::Result<PathBuf> {
    if p.starts_with(r"\\") || p.starts_with("//") {
        anyhow::bail!("network paths cannot be opened: {p}");
    }
    let pb = PathBuf::from(p);
    if !pb.is_absolute()
        || pb.components().any(|c| matches!(c, std::path::Component::ParentDir))
        || !pb.is_dir()
    {
        anyhow::bail!("folder not found: {p}");
    }
    let ext = pb.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if pb.join("Contents").join("Info.plist").is_file()
        || matches!(ext.as_str(), "app" | "pkg" | "bundle" | "framework" | "kext" | "xpc" | "prefpane" | "saver" | "plugin" | "wdgt")
    {
        anyhow::bail!("{p} is an application or package bundle, not a folder");
    }
    Ok(pb)
}

#[cfg(test)]
mod tests {
    #[test]
    fn child_wait_preserves_exit_status_and_reaps_timeouts() {
        use std::io::Read;
        use std::process::{Command, Stdio};
        use std::time::Duration;
        const MARKER: &str = "VELLTEX_TEST_CHILD_WAIT";
        if std::env::var_os(MARKER).is_some() {
            // The parent keeps the write end open. No external tools or timing-sensitive sleeps.
            let _ = std::io::stdin().read_exact(&mut [0]);
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let (ok, out, _) = super::run_capture_timeout(&exe, &["--list"], None, None, Duration::from_secs(30)).unwrap();
        assert_eq!(ok, 0);
        assert!(out.contains("child_wait_preserves_exit_status_and_reaps_timeouts"));
        let (failed, _, err) = super::run_capture_timeout(&exe, &["--invalid-test-option"], None, None, Duration::from_secs(30)).unwrap();
        assert_ne!(failed, 0);
        assert!(!err.is_empty());

        let mut cmd = Command::new(exe);
        cmd.args(["--exact", "util::tests::child_wait_preserves_exit_status_and_reaps_timeouts"])
            .env(MARKER, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
        super::hide_window_std(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        assert!(super::wait_for_child(&mut child, Duration::from_millis(100)).unwrap().is_none());
        assert!(!child.try_wait().unwrap().unwrap().success());
    }

    #[cfg(unix)]
    #[test]
    fn project_relative_through_symlink() {
        let real = std::env::temp_dir().join(format!("vt_test_real_{}", now_ms()));
        std::fs::create_dir_all(real.join("ch")).unwrap();
        std::fs::write(real.join("ch/a.tex"), "x").unwrap();
        let link = std::env::temp_dir().join(format!("vt_test_link_{}", now_ms()));
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // Project opened through the link, file reported by its real path (and the other way round).
        assert_eq!(super::project_relative(&link, &real.join("ch/a.tex")).as_deref(), Some("ch/a.tex"));
        assert_eq!(super::project_relative(&real, &link.join("ch/a.tex")).as_deref(), Some("ch/a.tex"));
        assert_eq!(super::project_relative(&link.join("ch"), &real.join("other.tex")), None);
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_dir_all(&real);
    }

    use super::*;
    #[test]
    fn resolve_rejects_escape() {
        let root = Path::new("C:/proj");
        assert!(resolve_in(root, "../x").is_err());
        assert!(resolve_in(root, "a/../../x").is_err());
        #[cfg(windows)]
        assert!(resolve_in(root, "C:/Windows").is_err());
        #[cfg(unix)]
        assert!(resolve_in(root, "/etc/passwd").is_err());
        assert_eq!(resolve_in(root, "./a/b.tex").unwrap(), Path::new("C:/proj/a/b.tex"));
    }

    #[test]
    fn folder_to_open_accepts_only_real_folders() {
        let tmp = std::env::temp_dir().join(format!("vt_test_openfolder_{}", now_ms()));
        std::fs::create_dir_all(tmp.join("Tool.app").join("Contents")).unwrap();
        std::fs::write(tmp.join("Tool.app").join("Contents").join("Info.plist"), "<plist/>").unwrap();
        std::fs::write(tmp.join("main.tex"), "x").unwrap();
        assert_eq!(folder_to_open(&tmp.to_string_lossy()).unwrap(), tmp);
        assert!(folder_to_open(&tmp.join("main.tex").to_string_lossy()).is_err(), "a file");
        assert!(folder_to_open(&tmp.join("missing").to_string_lossy()).is_err(), "a missing folder");
        assert!(folder_to_open("relative").is_err(), "a relative path");
        assert!(folder_to_open(&tmp.join("Tool.app").to_string_lossy()).is_err(), "an app bundle");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exe_name_adds_exe_only_on_windows() {
        if cfg!(windows) {
            assert_eq!(exe_name("pdflatex"), "pdflatex.exe");
        } else {
            assert_eq!(exe_name("pdflatex"), "pdflatex");
        }
    }

    #[test]
    fn path_entries_keep_order_and_add_missing_extras() {
        let tmp = std::env::temp_dir().join(format!("vt_test_pathent_{}", now_ms()));
        let a = tmp.join("a");
        let b = tmp.join("b");
        let extra = tmp.join("extra");
        let missing = tmp.join("missing");
        for d in [&a, &b, &extra] {
            std::fs::create_dir_all(d).unwrap();
        }
        let got = path_entries(std::slice::from_ref(&a), &[b.clone(), extra.clone()], &[extra.clone(), missing.clone()]);
        assert_eq!(got, vec![a.clone(), b.clone(), extra.clone()]);
        let got = path_entries(std::slice::from_ref(&a), std::slice::from_ref(&b), &[extra.clone(), missing]);
        assert_eq!(got, vec![a.clone(), b.clone(), extra.clone()]);
        // Joined with the platform separator and split back losslessly.
        let joined = std::env::join_paths(&got).unwrap();
        let sep = if cfg!(windows) { ';' } else { ':' };
        assert!(joined.to_string_lossy().contains(sep));
        assert_eq!(std::env::split_paths(&joined).collect::<Vec<_>>(), got);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(windows)]
    #[test]
    fn extra_bin_dirs_empty_on_windows() {
        assert!(extra_bin_dirs().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn is_executable_checks_mode_bits() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = std::env::temp_dir().join(format!("vt_test_exec_{}", now_ms()));
        std::fs::create_dir_all(&tmp).unwrap();
        let f = tmp.join("tool");
        std::fs::write(&f, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_executable(&f));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(is_executable(&f));
        assert!(!is_executable(&tmp));
        assert!(is_dir_writable(&tmp));
        assert!(is_dir_writable(&tmp.join("not-yet").join("deeper")));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn is_within_dir_blocks_sibling_prefix_and_traversal() {
        let base = std::env::temp_dir().join(format!("vt_test_within_{}", now_ms()));
        let sibling = std::env::temp_dir().join(format!("vt_test_within_{}_evil", now_ms()));
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();

        assert!(is_within_dir(&base, &base.join("sub/file.tex"), false));
        assert!(!is_within_dir(&base, &base, false));
        assert!(is_within_dir(&base, &base, true));
        assert!(!is_within_dir(&base, &sibling.join("secret.pdf"), false));
        assert!(!is_within_dir(&base, &base.join("../escape.txt"), false));

        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&sibling);
    }

    #[cfg(windows)]
    #[test]
    fn is_within_dir_checks_junction_targets() {
        let tmp = std::env::temp_dir().join(format!("vt_test_junction_{}", now_ms()));
        let base = tmp.join("base");
        let outside = tmp.join("outside");
        std::fs::create_dir_all(base.join("inner")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let mklink = |link: &Path, target: &Path| {
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        };
        if !mklink(&base.join("escape"), &outside) || !mklink(&base.join("alias"), &base.join("inner")) {
            eprintln!("skipping: could not create junctions");
            let _ = std::fs::remove_dir_all(&tmp);
            return;
        }
        // A junction pointing outside the base is an escape, even for files that do not exist yet.
        assert!(!is_within_dir(&base, &base.join("escape"), false));
        assert!(!is_within_dir(&base, &base.join("escape").join("secret.txt"), false));
        // A junction that stays inside the base is fine.
        assert!(is_within_dir(&base, &base.join("alias").join("file.tex"), false));
        // Plain folders and not-yet-existing files are fine.
        assert!(is_within_dir(&base, &base.join("inner").join("new.tex"), false));
        // Remove the junctions first so remove_dir_all never follows them.
        let _ = std::fs::remove_dir(base.join("escape"));
        let _ = std::fs::remove_dir(base.join("alias"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rel_path_handles_case_and_unicode() {
        #[cfg(windows)]
        {
            let r = rel_path(Path::new(r"C:\Users\Élodie\Proj"), Path::new(r"c:\users\élodie\proj\chapters\ch1.tex"));
            assert_eq!(r, "chapters/ch1.tex");
        }
        let r2 = rel_path(Path::new("C:/proj"), Path::new("C:/proj/a/b.tex"));
        assert_eq!(r2, "a/b.tex");
    }

    #[test]
    fn write_atomic_succeeds_concurrently() {
        let dir = std::env::temp_dir().join(format!("vt_test_atomic_{}", now_ms()));
        let target = dir.join("doc.tex");
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let t = target.clone();
                std::thread::spawn(move || {
                    for j in 0..10 {
                        write_atomic(&t, format!("t{i}-{j}").as_bytes()).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert!(target.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strip_win_verbatim_preserves_unc_and_strips_drive_prefix() {
        assert_eq!(strip_win_verbatim(r"\\?\UNC\server\share\paper.tex"), r"\\server\share\paper.tex");
        assert_eq!(strip_win_verbatim(r"\\?\unc\server\share\paper.tex"), r"\\server\share\paper.tex");
        assert_eq!(strip_win_verbatim(r"\\?\C:\Users\demo\paper.tex"), r"C:\Users\demo\paper.tex");
        assert_eq!(strip_win_verbatim(r"C:\Users\demo\paper.tex"), r"C:\Users\demo\paper.tex");
    }

    #[test]
    fn folder_to_open_rejects_unc_traversal_and_bundles() {
        let base = std::env::temp_dir().join(format!("vt_test_open_{}", now_ms()));
        let normal = base.join("paper");
        let app_bundle = base.join("Fake.app");
        let pkg_bundle = base.join("Pack.bundle");
        let plist_dir = base.join("CustomApp");
        std::fs::create_dir_all(&normal).unwrap();
        std::fs::create_dir_all(&app_bundle).unwrap();
        std::fs::create_dir_all(&pkg_bundle).unwrap();
        std::fs::create_dir_all(plist_dir.join("Contents")).unwrap();
        std::fs::write(plist_dir.join("Contents").join("Info.plist"), "<plist/>").unwrap();

        assert!(folder_to_open(&normal.to_string_lossy()).is_ok());
        assert!(folder_to_open(r"\\server\share\dir").is_err());
        assert!(folder_to_open("//server/share/dir").is_err());
        assert!(folder_to_open(&normal.join("..").join("paper").to_string_lossy()).is_err());
        assert!(folder_to_open(&app_bundle.to_string_lossy()).is_err());
        assert!(folder_to_open(&pkg_bundle.to_string_lossy()).is_err());
        assert!(folder_to_open(&plist_dir.to_string_lossy()).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
