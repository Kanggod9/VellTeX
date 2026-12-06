//! Application settings persisted as JSON in `util::config_dir()/settings.json`
//! (`%APPDATA%\VellTeX`, `~/Library/Application Support/VellTeX`, `~/.config/VellTeX`).
//!
//! The frontend owns the full schema (and its defaults); the backend only reads a few keys.

use parking_lot::RwLock;
use serde_json::{Map, Value};
use std::path::PathBuf;

pub struct SettingsStore {
    path: PathBuf,
    value: RwLock<Value>,
}

impl SettingsStore {
    pub fn load() -> Self {
        let path = crate::util::config_dir().join("settings.json");
        let value = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| Value::Object(Map::new()));
        SettingsStore { path, value: RwLock::new(value) }
    }

    pub fn get(&self) -> Value {
        self.value.read().clone()
    }

    /// Deep-merge `patch` into the settings and persist.
    pub fn patch(&self, patch: Value) -> anyhow::Result<Value> {
        let mut v = self.value.write();
        anyhow::ensure!(patch.is_object(), "settings patch must be an object");
        let mut next = v.clone();
        merge(&mut next, patch);
        let text = serde_json::to_string_pretty(&next)?;
        crate::util::write_atomic(&self.path, text.as_bytes())?;
        *v = next;
        Ok(v.clone())
    }

    pub fn str_at(&self, pointer: &str) -> Option<String> {
        self.value.read().pointer(pointer).and_then(|v| v.as_str()).map(|s| s.to_string())
    }

    pub fn bool_at(&self, pointer: &str) -> Option<bool> {
        self.value.read().pointer(pointer).and_then(|v| v.as_bool())
    }

    /// Root folder that holds projects (default: `Documents\VellTeX Projects`).
    pub fn projects_root(&self) -> PathBuf {
        if let Some(p) = self.str_at("/projectsRoot").filter(|s| !s.trim().is_empty()) {
            return PathBuf::from(p);
        }
        dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir)
            .join("VellTeX Projects")
    }

    pub fn recent_projects(&self) -> Vec<PathBuf> {
        self.value
            .read()
            .get("recentProjects")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).map(PathBuf::from).collect())
            .unwrap_or_default()
    }

    pub fn push_recent(&self, p: &std::path::Path) -> anyhow::Result<()> {
        let key = crate::util::normalize_for_compare(p);
        let mut v = self.value.write();
        let mut list: Vec<String> = v
            .get("recentProjects")
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .filter(|x| crate::util::normalize_for_compare(std::path::Path::new(x)) != key)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        list.insert(0, p.to_string_lossy().to_string());
        list.truncate(50);
        let mut next = v.clone();
        merge(&mut next, serde_json::json!({ "recentProjects": list }));
        let text = serde_json::to_string_pretty(&next)?;
        crate::util::write_atomic(&self.path, text.as_bytes())?;
        *v = next;
        Ok(())
    }

    pub fn remove_recent(&self, p: &std::path::Path) -> anyhow::Result<()> {
        let key = crate::util::normalize_for_compare(p);
        let mut v = self.value.write();
        let list: Vec<String> = v
            .get("recentProjects")
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .filter(|x| crate::util::normalize_for_compare(std::path::Path::new(x)) != key)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        let mut next = v.clone();
        merge(&mut next, serde_json::json!({ "recentProjects": list }));
        let text = serde_json::to_string_pretty(&next)?;
        crate::util::write_atomic(&self.path, text.as_bytes())?;
        *v = next;
        Ok(())
    }
}

/// Deep merge: objects merge recursively, everything else (including arrays) is replaced.
fn merge(dst: &mut Value, src: Value) {
    match (dst, src) {
        (Value::Object(d), Value::Object(s)) => {
            for (k, v) in s {
                match d.get_mut(&k) {
                    Some(existing) if existing.is_object() && v.is_object() => merge(existing, v),
                    _ => {
                        d.insert(k, v);
                    }
                }
            }
        }
        (d, s) => *d = s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_patch_preserves_the_last_committed_settings() {
        let initial = serde_json::json!({"theme": "dark"});
        // A regular file cannot be the parent of settings.json.
        let store = SettingsStore {
            path: std::env::current_exe().unwrap().join("settings.json"),
            value: RwLock::new(initial.clone()),
        };
        assert!(store.patch(serde_json::json!({"theme": "light"})).is_err());
        assert_eq!(store.get(), initial);
        assert!(store.patch(Value::Null).is_err());
    }
}
