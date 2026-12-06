//! Watches the open project for external changes (Git pulls, cloud sync, other editors) and
//! notifies the frontend, ignoring VellTeX's own writes.

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::Emitter;

#[derive(Default)]
pub struct WatchState {
    watcher: Option<RecommendedWatcher>,
    root: Option<PathBuf>,
    /// path -> time of our own last write (suppresses echo events)
    pub own_writes: Arc<Mutex<HashMap<String, Instant>>>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct FsChange {
    root: String,
    paths: Vec<String>,
}

impl WatchState {
    pub fn note_own_write(&self, p: &Path) {
        let mut own = self.own_writes.lock();
        let now = Instant::now();
        own.retain(|_, t| now.saturating_duration_since(*t) < Duration::from_secs(5));
        own.insert(crate::util::normalize_for_compare(p), now);
        if let Ok(canon) = std::fs::canonicalize(p) {
            own.insert(crate::util::normalize_for_compare(&canon), now);
        }
    }

    pub fn is_watching(&self, root: &Path) -> bool {
        self.root
            .as_deref()
            .map(|r| crate::util::normalize_for_compare(r) == crate::util::normalize_for_compare(root))
            .unwrap_or(false)
    }

    pub fn watch(&mut self, app: tauri::AppHandle, root: &Path) -> anyhow::Result<()> {
        if self.is_watching(root) {
            return Ok(());
        }
        self.watcher = None;
        self.root = None;
        let root_buf = root.to_path_buf();
        let canon_root = std::fs::canonicalize(&root_buf).ok();
        let own = self.own_writes.clone();
        let (tx, rx) = std::sync::mpsc::channel::<Vec<String>>();
        let root2 = root_buf.clone();
        let app2 = app.clone();
        // Event-driven debounce thread: blocks at 0% CPU when idle, flushes 300 ms after last event,
        // and exits immediately when `self.watcher` (holding `tx`) is dropped.
        std::thread::spawn(move || {
            let mut pending: Vec<String> = Vec::new();
            loop {
                if pending.is_empty() {
                    match rx.recv() {
                        Ok(mut batch) => pending.append(&mut batch),
                        Err(_) => break,
                    }
                } else {
                    match rx.recv_timeout(Duration::from_millis(300)) {
                        Ok(mut batch) => pending.append(&mut batch),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            pending.sort();
                            pending.dedup();
                            let paths = std::mem::take(&mut pending);
                            if !paths.is_empty() {
                                let _ = app2.emit(
                                    "fs-changed",
                                    FsChange { root: root2.to_string_lossy().to_string(), paths },
                                );
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            }
        });
        let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(ev) = res else { return };
            if matches!(ev.kind, notify::EventKind::Access(_)) {
                return;
            }
            let mut batch = Vec::new();
            let now = Instant::now();
            let mut own_g = own.lock();
            own_g.retain(|_, t| now.saturating_duration_since(*t) < Duration::from_secs(5));
            for p in ev.paths {
                let rel = match crate::util::project_relative(&root_buf, &p) {
                    Some(r) => r,
                    None => {
                        if let Some(ref cr) = canon_root {
                            if crate::util::is_within_dir(cr, &p, false) {
                                crate::util::rel_path(cr, &p)
                            } else {
                                continue;
                            }
                        } else {
                            continue;
                        }
                    }
                };
                if rel.is_empty() {
                    continue;
                }
                let lower = rel.to_lowercase();
                if lower == ".git"
                    || lower.starts_with(".git/")
                    || lower == ".velltex"
                    || lower.starts_with(".velltex/")
                    || lower.ends_with(".vt-tmp")
                {
                    continue;
                }
                let key = crate::util::normalize_for_compare(&p);
                let logical_key = crate::util::normalize_for_compare(&root_buf.join(&rel));
                if let Some(t) = own_g.get(&key).or_else(|| own_g.get(&logical_key)) {
                    if now.saturating_duration_since(*t) < Duration::from_millis(1500) {
                        continue;
                    }
                }
                batch.push(rel);
            }
            drop(own_g);
            if !batch.is_empty() {
                let _ = tx.send(batch);
            }
        })?;
        w.watch(root, RecursiveMode::Recursive)?;
        self.watcher = Some(w);
        self.root = Some(root.to_path_buf());
        Ok(())
    }

    pub fn unwatch(&mut self) {
        self.watcher = None;
        self.root = None;
    }
}
