//! Which VellTeX agents should use: always the newest *release* installed on this computer.
//!
//! * Every installed release (not a development build) records itself at startup in
//!   `~/.velltex/agent/app.json` ([`register`]); in-app updates replace the installed program and
//!   restart it, so this always names the newest release.
//! * The MCP server starts that program when VellTeX is not running, and prefers a running release
//!   window over a development build (see `client::connect`).
//! * On Windows, agents run the MCP server from a copy of the release,
//!   `~/.velltex/agent/bin/velltex-mcp.exe`, refreshed by [`register`]. The updater's installer closes
//!   every process that has the installed `velltex.exe` open; a copy under another name and folder
//!   keeps agents connected through an update. (macOS and Linux can replace a running program, so
//!   there agents run the installed program directly.)

use crate::discovery;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    /// The installed program.
    pub exe: String,
    /// Its version; empty when only found at a default install location.
    pub version: String,
    /// How it was installed ("nsis", "msi", "portable", "app", "appimage", "deb", "rpm").
    pub kind: String,
    /// Unix time in milliseconds of the last start.
    pub registered: u64,
}

fn app_file() -> PathBuf {
    discovery::dir().join("app.json")
}

/// Folder of the stable MCP launcher (Windows).
pub fn launcher_dir() -> PathBuf {
    discovery::dir().join("bin")
}

/// The stable MCP launcher (Windows): a copy of the newest release under its own name.
pub fn launcher_path() -> PathBuf {
    launcher_dir().join("velltex-mcp.exe")
}

/// Record the running program as the installed release, and on Windows refresh the MCP launcher.
/// Call at startup from installed releases only.
pub fn register(kind: &str) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let exe_s = crate::configs::strip_win_verbatim(&exe.to_string_lossy());
    let info = ReleaseInfo { exe: exe_s.clone(), version: crate::app_version().to_string(), kind: kind.to_string(), registered: discovery::now_ms() };
    // An older copy (say a portable zip) started after an update does not take over from the newer one.
    if let Some(cur) = installed() {
        if !cur.exe.eq_ignore_ascii_case(&exe_s) && !cur.version.is_empty() && version_key(&cur.version) > version_key(&info.version) {
            return Ok(());
        }
    }
    let dir = discovery::dir();
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".app.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&info)?)?;
    std::fs::rename(&tmp, app_file())?;
    if cfg!(windows) {
        refresh_launcher_in(&launcher_dir(), Path::new(&exe_s), &info.version)?;
    }
    Ok(())
}

/// The newest installed release: the one that last registered, else (unless `VELLTEX_AGENT_DIR`
/// isolates a test setup) the program at the default install location.
pub fn installed() -> Option<ReleaseInfo> {
    if let Some(info) = std::fs::read(app_file()).ok().and_then(|b| serde_json::from_slice::<ReleaseInfo>(&b).ok()) {
        if Path::new(&info.exe).is_file() {
            return Some(info);
        }
    }
    if std::env::var_os("VELLTEX_AGENT_DIR").is_some() {
        return None;
    }
    default_locations()
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| ReleaseInfo { exe: p.to_string_lossy().to_string(), version: String::new(), kind: String::new(), registered: 0 })
}

fn default_locations() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        if let Some(d) = dirs::data_local_dir() {
            // The per-user installer puts the uninstaller next to the program.
            if d.join("VellTeX").join("uninstall.exe").is_file() {
                v.push(d.join("VellTeX").join("velltex.exe"));
            }
        }
    } else if cfg!(target_os = "macos") {
        for name in ["velltex", "VellTeX"] {
            v.push(PathBuf::from(format!("/Applications/VellTeX.app/Contents/MacOS/{name}")));
            if let Some(h) = dirs::home_dir() {
                v.push(h.join(format!("Applications/VellTeX.app/Contents/MacOS/{name}")));
            }
        }
    } else {
        v.push(PathBuf::from("/usr/bin/velltex"));
    }
    v
}

/// Copy `src` (version `version`) to `<bin>/velltex-mcp.exe` unless that copy is already of it.
/// A copy that is running (an agent is connected) cannot be overwritten on Windows but can be
/// renamed: it is set aside as `velltex-mcp.<time>.old` and deleted at a later refresh.
pub fn refresh_launcher_in(bin: &Path, src: &Path, version: &str) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(bin)?;
    let dst = bin.join("velltex-mcp.exe");
    let stamp_file = bin.join("velltex-mcp.json");
    // Leftovers of earlier refreshes whose agents have exited by now.
    for e in std::fs::read_dir(bin)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with("velltex-mcp.") && (name.ends_with(".old") || name.ends_with(".tmp")) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let md = std::fs::metadata(src)?;
    let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    let stamp = serde_json::json!({ "version": version, "source": src.to_string_lossy(), "size": md.len(), "mtime": mtime });
    let current = std::fs::read(&stamp_file).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    if dst.is_file() && current.as_ref() == Some(&stamp) {
        return Ok(dst);
    }
    let tmp = bin.join(format!("velltex-mcp.{}.tmp", std::process::id()));
    std::fs::copy(src, &tmp)?;
    if dst.exists() && std::fs::remove_file(&dst).is_err() {
        std::fs::rename(&dst, bin.join(format!("velltex-mcp.{}.old", discovery::now_ms())))?;
    }
    std::fs::rename(&tmp, &dst)?;
    std::fs::write(&stamp_file, serde_json::to_vec_pretty(&stamp)?)?;
    Ok(dst)
}

/// `"0.1.10"` → `[0, 1, 10]`, for ordering versions; unparsable parts count as 0.
pub fn version_key(v: &str) -> Vec<u64> {
    v.split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
}

/// A program inside a Cargo build folder (`…/target*/release|debug/…`): a development build.
pub fn is_build_output(exe: &str) -> bool {
    let parts: Vec<String> = exe.split(['/', '\\']).map(|s| s.to_lowercase()).collect();
    parts.windows(2).any(|w| w[0].starts_with("target") && (w[1] == "release" || w[1] == "debug"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_build_folders() {
        assert!(version_key("0.1.10") > version_key("0.1.9"));
        assert!(version_key("0.2.0") > version_key("0.1.99"));
        assert_eq!(version_key("1.2.3-beta"), vec![1, 2, 3]);
        assert!(is_build_output(r"D:\src\VellTeX\src-tauri\target\release\velltex.exe"));
        assert!(is_build_output("/home/a/VellTeX/src-tauri/target-rel/debug/velltex"));
        assert!(!is_build_output(r"C:\Users\a\AppData\Local\VellTeX\velltex.exe"));
        assert!(!is_build_output("/Applications/VellTeX.app/Contents/MacOS/velltex"));
    }

    #[test]
    fn launcher_is_copied_once_and_refreshed_on_new_version() {
        let base = std::env::temp_dir().join(format!("vt-launcher-test-{}-{}", std::process::id(), discovery::now_ms()));
        let bin = base.join("bin");
        std::fs::create_dir_all(&base).unwrap();
        let src = base.join("velltex.exe");
        std::fs::write(&src, b"release 0.1.6").unwrap();
        let dst = refresh_launcher_in(&bin, &src, "0.1.6").unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"release 0.1.6");
        // Same release again: left alone.
        let before = std::fs::metadata(&dst).unwrap().modified().unwrap();
        refresh_launcher_in(&bin, &src, "0.1.6").unwrap();
        assert_eq!(std::fs::metadata(&dst).unwrap().modified().unwrap(), before);
        // Leftovers of an earlier refresh are deleted.
        std::fs::write(bin.join("velltex-mcp.123.old"), b"old").unwrap();
        // An update replaced the installed program: the launcher follows.
        std::fs::write(&src, b"release 0.1.7").unwrap();
        refresh_launcher_in(&bin, &src, "0.1.7").unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"release 0.1.7");
        assert!(!bin.join("velltex-mcp.123.old").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
