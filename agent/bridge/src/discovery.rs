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
    /// An installed release rather than a development build (missing in files from before 0.1.8).
    #[serde(default)]
    pub release: Option<bool>,
}

impl Instance {
    /// Release or development build; older discovery files without the field are judged by path.
    pub fn is_release(&self) -> bool {
        self.release.unwrap_or_else(|| !crate::release::is_build_output(&self.exe))
    }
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
    let base = dir();
    let d = instances_dir();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d)?;
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700))?;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))?;
        let path = file_for(inst.pid);
        let tmp = d.join(format!(".{}.{}.tmp", inst.pid, now_ms()));
        let _ = std::fs::remove_file(&tmp);
        let data = serde_json::to_vec_pretty(inst)?;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        use std::io::Write;
        if let Err(e) = f.write_all(&data).and_then(|()| f.flush()) {
            drop(f);
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        drop(f);
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }
    #[cfg(not(unix))]
    {
        let _ = base;
        std::fs::create_dir_all(&d)?;
        let path = file_for(inst.pid);
        let tmp = d.join(format!(".{}.{}.tmp", inst.pid, now_ms()));
        let data = serde_json::to_vec_pretty(inst)?;
        if let Err(e) = std::fs::write(&tmp, &data) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }
}

pub fn remove(pid: u32) {
    let _ = std::fs::remove_file(file_for(pid));
}

/// All registered instances along with their discovery file paths, newest first.
pub fn list_with_paths() -> Vec<(PathBuf, Instance)> {
    let mut v: Vec<(PathBuf, Instance)> = std::fs::read_dir(instances_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().map(|x| x == "json").unwrap_or(false))
        .filter_map(|e| {
            let p = e.path();
            let b = std::fs::read(&p).ok()?;
            let inst = serde_json::from_slice::<Instance>(&b).ok()?;
            Some((p, inst))
        })
        .collect();
    v.sort_by_key(|(_, b)| std::cmp::Reverse(b.started));
    v
}

/// All registered instances, newest first. Unreadable files are skipped.
pub fn list() -> Vec<Instance> {
    list_with_paths().into_iter().map(|(_, i)| i).collect()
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

    #[test]
    fn instance_release_flag_overrides_path_heuristic() {
        let inst = Instance {
            pid: 1,
            port: 1234,
            token: "tok".into(),
            protocol: 1,
            version: "0.1.10".into(),
            started: 1,
            exe: "/opt/VellTeX/velltex".into(),
            release: Some(false),
        };
        assert!(!inst.is_release());
        let legacy_release = Instance { release: None, ..inst.clone() };
        assert!(legacy_release.is_release());
        let legacy_dev = Instance { exe: "/home/me/VellTeX/src-tauri/target/debug/velltex".into(), release: None, ..inst };
        assert!(!legacy_dev.is_release());
    }
}
