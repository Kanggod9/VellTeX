//! Discovery files: each running VellTeX writes `<dir>/instances/<pid>.json` with its port and token.
//!
//! The folder is `~/.velltex/agent` (override: `VELLTEX_AGENT_DIR`). It is deliberately not under
//! AppData: on Windows, processes started from a packaged (MSIX) app — such as an AI agent's desktop
//! app — see a redirected private copy of AppData, so they would not find a file VellTeX wrote there.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub version: String,
    pub exe: String,
    /// Unix time in milliseconds.
    pub started: u64,
    pub protocol: u32,
}

pub fn dir() -> PathBuf {
    if let Ok(d) = std::env::var("VELLTEX_AGENT_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    dirs::home_dir().unwrap_or_else(std::env::temp_dir).join(".velltex").join("agent")
}

fn instances_dir() -> PathBuf {
    dir().join("instances")
}

pub fn file_for(pid: u32) -> PathBuf {
    instances_dir().join(format!("{pid}.json"))
}

pub fn write(inst: &Instance) -> anyhow::Result<PathBuf> {
    let d = instances_dir();
    std::fs::create_dir_all(&d)?;
    let path = file_for(inst.pid);
    let tmp = d.join(format!(".{}.tmp", inst.pid));
    std::fs::write(&tmp, serde_json::to_vec_pretty(inst)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        let _ = std::fs::set_permissions(dir(), std::fs::Permissions::from_mode(0o700));
    }
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn remove(pid: u32) {
    let _ = std::fs::remove_file(file_for(pid));
}

/// All registered instances, newest first. Unreadable files are skipped.
pub fn list() -> Vec<Instance> {
    let mut v: Vec<Instance> = std::fs::read_dir(instances_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().map(|x| x == "json").unwrap_or(false))
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|b| serde_json::from_slice::<Instance>(&b).ok())
        .collect();
    v.sort_by(|a, b| b.started.cmp(&a.started));
    v
}

pub fn new_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("system random number generator");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_hex() {
        let a = new_token();
        let b = new_token();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
