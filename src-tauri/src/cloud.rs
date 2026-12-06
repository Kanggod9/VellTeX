//! Cloud-folder collaboration: detect OneDrive / Google Drive / Dropbox / iCloud / Box sync folders,
//! detect sync-conflict copies, and keep a soft "who is editing" lock file.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudFolder {
    pub provider: String,
    pub path: String,
}

type CloudFolderCache = Option<(std::time::Instant, Vec<CloudFolder>)>;

pub fn detect_cloud_folders() -> Vec<CloudFolder> {
    static CACHE: once_cell::sync::Lazy<parking_lot::Mutex<CloudFolderCache>> =
        once_cell::sync::Lazy::new(|| parking_lot::Mutex::new(None));
    if let Some((t, v)) = CACHE.lock().as_ref() {
        if t.elapsed() < std::time::Duration::from_secs(60) {
            return v.clone();
        }
    }
    let v = detect_cloud_folders_uncached();
    *CACHE.lock() = Some((std::time::Instant::now(), v.clone()));
    v
}

fn detect_cloud_folders_uncached() -> Vec<CloudFolder> {
    let mut out: Vec<CloudFolder> = Vec::new();
    let mut push = |provider: &str, p: PathBuf| {
        if p.is_dir() && !out.iter().any(|c| crate::util::normalize_for_compare(Path::new(&c.path)) == crate::util::normalize_for_compare(&p)) {
            out.push(CloudFolder { provider: provider.into(), path: p.to_string_lossy().to_string() });
        }
    };
    for var in ["OneDriveCommercial", "OneDriveConsumer", "OneDrive"] {
        if let Ok(v) = std::env::var(var) {
            push("OneDrive", PathBuf::from(v));
        }
    }
    let home = dirs::home_dir().unwrap_or_default();
    // Personal / business OneDrive folders that have no environment variable (e.g. when Windows
    // moved Documents into OneDrive): %USERPROFILE%\OneDrive and %USERPROFILE%\OneDrive - <Org>.
    if let Ok(rd) = std::fs::read_dir(&home) {
        let mut found: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.file_name().map(|n| n.to_string_lossy().starts_with("OneDrive")).unwrap_or(false))
            .collect();
        found.sort();
        for p in found {
            push("OneDrive", p);
        }
    }
    // Google Drive for desktop mounts a virtual drive (usually G:) with "My Drive".
    #[cfg(windows)]
    for letter in b'D'..=b'Z' {
        let p = PathBuf::from(format!("{}:\\My Drive", letter as char));
        if p.is_dir() {
            push("Google Drive", p);
        }
    }
    // macOS File Provider folders: ~/Library/CloudStorage/OneDrive-<Org>, GoogleDrive-<account>
    // (with "My Drive" inside), Dropbox, Box-Box.
    #[cfg(target_os = "macos")]
    if let Ok(rd) = std::fs::read_dir(home.join("Library").join("CloudStorage")) {
        let mut found: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        found.sort();
        for p in found {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if name.starts_with("OneDrive") {
                push("OneDrive", p);
            } else if name.starts_with("GoogleDrive") {
                let my = p.join("My Drive");
                push("Google Drive", if my.is_dir() { my } else { p });
            } else if name.starts_with("Dropbox") {
                push("Dropbox", p);
            } else if name.starts_with("Box") {
                push("Box", p);
            }
        }
    }
    #[cfg(target_os = "macos")]
    push("iCloud", home.join("Library").join("Mobile Documents").join("com~apple~CloudDocs"));
    push("Google Drive", home.join("Google Drive"));
    push("Google Drive", home.join("My Drive"));
    // Dropbox stores its location in info.json (%APPDATA%/%LOCALAPPDATA% on Windows, ~/.dropbox elsewhere).
    let mut dropbox_info: Vec<PathBuf> = [dirs::config_dir(), dirs::data_local_dir()].into_iter().flatten().map(|b| b.join("Dropbox")).collect();
    if cfg!(not(windows)) {
        dropbox_info.push(home.join(".dropbox"));
    }
    for base in dropbox_info {
        if let Ok(s) = std::fs::read_to_string(base.join("info.json")) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
                for k in ["personal", "business"] {
                    if let Some(p) = v.get(k).and_then(|x| x.get("path")).and_then(|x| x.as_str()) {
                        push("Dropbox", PathBuf::from(p));
                    }
                }
            }
        }
    }
    push("Dropbox", home.join("Dropbox"));
    push("iCloud", home.join("iCloudDrive"));
    push("Box", home.join("Box"));
    // Linux sync clients (OneDrive folders are covered by the home scan above).
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        push("Nextcloud", home.join("Nextcloud"));
        push("pCloud", home.join("pCloudDrive"));
        // Insync: ~/Insync/<account>/<Google Drive | OneDrive | Dropbox>
        if let Ok(rd) = std::fs::read_dir(home.join("Insync")) {
            let mut accounts: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            accounts.sort();
            for acc in accounts {
                let mut subs: Vec<PathBuf> = std::fs::read_dir(&acc)
                    .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
                    .unwrap_or_default();
                subs.sort();
                for s in subs {
                    let n = s.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if n.contains("google") || (n.contains("drive") && !n.contains("one")) {
                        push("Google Drive", s);
                    } else if n.contains("onedrive") {
                        push("OneDrive", s);
                    } else if n.contains("dropbox") {
                        push("Dropbox", s);
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    push("Nextcloud", home.join("Nextcloud"));
    out
}

/// Files that look like sync-conflict copies (OneDrive "-DESKTOP-XXXX" / "-<HOSTNAME>",
/// Dropbox "(conflicted copy)", Google Drive " (1)"). Avoids false positives on ordinary
/// hyphenated filenames like `progress-report.tex` or `chapter-01.tex`.
pub fn find_conflict_copies(root: &Path) -> Vec<String> {
    static RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(
            r"(?i)(conflicted copy|\bconflict\b|-(?:DESKTOP|LAPTOP|WIN|PC|MACBOOK)-[A-Z0-9-]{4,}\.(tex|bib|sty|cls)$| \(\d+\)\.(tex|bib|sty|cls)$)",
        )
        .unwrap()
    });
    let host = hostname().to_uppercase();
    let host_marker = if host.len() >= 3 { Some(format!("-{host}")) } else { None };
    let mut out = Vec::new();
    for e in walkdir::WalkDir::new(root)
        .max_depth(6)
        .into_iter()
        .filter_entry(|e| {
            let n = e.file_name();
            n != ".git" && n != ".velltex" && n != "node_modules"
        })
        .flatten()
    {
        if !e.file_type().is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let lower = name.to_lowercase();
        let host_match = host_marker
            .as_ref()
            .is_some_and(|m| name.to_uppercase().contains(m));
        let looks = RE.is_match(&name) || host_match;
        if looks
            && (lower.ends_with(".tex")
                || lower.ends_with(".bib")
                || lower.ends_with(".sty")
                || lower.ends_with(".cls")
                || lower.contains("conflict"))
        {
            out.push(crate::util::rel_path(root, e.path()));
        }
    }
    out
}

pub fn hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(system_hostname)
        .unwrap_or_default()
}

/// `gethostname()` without the domain part (macOS reports e.g. `Alices-MacBook-Pro.local`);
/// GUI apps on macOS/Linux usually have no `HOSTNAME` variable.
#[cfg(unix)]
fn system_hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for `buf.len()` bytes; gethostname NUL-terminates on success.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let name = String::from_utf8_lossy(&buf[..end]).to_string();
    let short = name.split('.').next().unwrap_or("").trim().to_string();
    (!short.is_empty()).then_some(short)
}

#[cfg(not(unix))]
fn system_hostname() -> Option<String> {
    None
}

pub fn username() -> String {
    std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditLock {
    pub host: String,
    pub user: String,
    pub since: i64,
    pub heartbeat: i64,
}

fn lock_path(root: &Path) -> PathBuf {
    root.join(".velltex").join("editing.json")
}

/// Refresh our lock and return another machine's lock if it is fresh (< 3 minutes old).
/// Reads `editing.json` only once.
pub fn touch_lock(root: &Path) -> Option<EditLock> {
    let now = crate::util::now_ms();
    let me_host = hostname();
    let me_user = username();
    let existing = std::fs::read_to_string(lock_path(root))
        .ok()
        .and_then(|s| serde_json::from_str::<EditLock>(&s).ok());
    let other = existing
        .as_ref()
        .filter(|l| !(l.host == me_host && l.user == me_user))
        .filter(|l| now - l.heartbeat < 180_000)
        .cloned();
    if other.is_none() {
        let since = existing
            .as_ref()
            .filter(|l| l.host == me_host && l.user == me_user)
            .map(|l| l.since)
            .unwrap_or(now);
        let l = EditLock { host: me_host, user: me_user, since, heartbeat: now };
        if let Ok(s) = serde_json::to_string(&l) {
            let _ = crate::util::write_atomic(&lock_path(root), s.as_bytes());
        }
    }
    other
}

pub fn release_lock(root: &Path) {
    if let Ok(s) = std::fs::read_to_string(lock_path(root)) {
        if let Ok(l) = serde_json::from_str::<EditLock>(&s) {
            if l.host == hostname() && l.user == username() {
                let _ = std::fs::remove_file(lock_path(root));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_detection_avoids_hyphenated_false_positives() {
        let dir = std::env::temp_dir().join(format!("vt_test_cloud_{}", crate::util::now_ms()));
        std::fs::create_dir_all(dir.join(".velltex")).unwrap();
        std::fs::write(dir.join("progress-report.tex"), "").unwrap();
        std::fs::write(dir.join("chapter-01.tex"), "").unwrap();
        std::fs::write(dir.join("main-v2.tex"), "").unwrap();
        std::fs::write(dir.join("main (Alice's conflicted copy 2026-01-01).tex"), "").unwrap();
        std::fs::write(dir.join("main (1).tex"), "").unwrap();
        std::fs::write(dir.join(".velltex/main (1).tex"), "").unwrap();

        let found = find_conflict_copies(&dir);
        assert!(found.iter().any(|f| f.contains("conflicted copy")), "{found:?}");
        assert!(found.iter().any(|f| f == "main (1).tex"), "{found:?}");
        assert!(!found.iter().any(|f| f == "progress-report.tex"), "{found:?}");
        assert!(!found.iter().any(|f| f == "chapter-01.tex"), "{found:?}");
        assert!(!found.iter().any(|f| f.starts_with(".velltex")), "{found:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
