//! Local version history (Overleaf-style "History"): content-addressed, gzip-compressed snapshots of
//! text files stored inside the project at `.velltex/history`, so history travels with the project
//! (including through cloud folders). Labels mark whole-project versions.

use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub ts: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_ts: Option<i64>,
    pub file: String,
    pub hash: String,
    pub size: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub added: u32,
    #[serde(default)]
    pub removed: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    /// "eq" | "add" | "del"
    pub kind: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
}

fn hist_dir(root: &Path) -> PathBuf {
    root.join(".velltex").join("history")
}

fn obj_path(root: &Path, hash: &str) -> PathBuf {
    hist_dir(root).join("objects").join(&hash[..2]).join(format!("{hash}.gz"))
}

fn index_path(root: &Path) -> PathBuf {
    hist_dir(root).join("index.jsonl")
}

pub fn read_index(root: &Path) -> Vec<HistoryEntry> {
    std::fs::read_to_string(index_path(root))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn append_index(root: &Path, e: &HistoryEntry) -> anyhow::Result<()> {
    std::fs::create_dir_all(hist_dir(root))?;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(index_path(root))?;
    writeln!(f, "{}", serde_json::to_string(e)?)?;
    Ok(())
}

fn store(root: &Path, content: &str) -> anyhow::Result<String> {
    let hash = blake3::hash(content.as_bytes()).to_hex()[..32].to_string();
    let p = obj_path(root, &hash);
    if !p.exists() {
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(content.as_bytes())?;
        let gz = enc.finish()?;
        crate::util::write_atomic(&p, &gz)?;
    }
    Ok(hash)
}

const MAX_HISTORY_BYTES: u64 = 32 * 1024 * 1024;

pub fn load(root: &Path, hash: &str) -> anyhow::Result<String> {
    if hash.len() < 2 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        anyhow::bail!("bad version id");
    }
    let data = std::fs::read(obj_path(root, hash))?;
    let mut buf = Vec::new();
    GzDecoder::new(&data[..]).take(MAX_HISTORY_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_HISTORY_BYTES {
        anyhow::bail!("history object exceeds {} MiB limit", MAX_HISTORY_BYTES / (1024 * 1024));
    }
    Ok(String::from_utf8(buf)?)
}

fn line_stats(old: &str, new: &str) -> (u32, u32) {
    let diff = similar::TextDiff::from_lines(old, new);
    let (mut a, mut r) = (0, 0);
    for op in diff.iter_all_changes() {
        match op.tag() {
            similar::ChangeTag::Insert => a += 1,
            similar::ChangeTag::Delete => r += 1,
            _ => {}
        }
    }
    (a, r)
}

/// Record a snapshot of `file` if its content changed and the last snapshot is older than `min_gap_ms`.
pub fn snapshot(root: &Path, file: &str, content: &str, min_gap_ms: i64) -> anyhow::Result<bool> {
    let index = read_index(root);
    let last = index.iter().rev().find(|e| e.file == file);
    let hash = blake3::hash(content.as_bytes()).to_hex()[..32].to_string();
    let now = crate::util::now_ms();
    if let Some(l) = last {
        if l.hash == hash {
            return Ok(false);
        }
        // Anchor the coalescing window to the bucket's original creation time so continuous
        // editing never collapses hours of history into one overwritten snapshot.
        let anchor = l.first_ts.unwrap_or(l.ts);
        if now - anchor < min_gap_ms && l.label.is_none() {
            let old_hash = l.hash.clone();
            let old_content = index
                .iter()
                .rev()
                .filter(|e| e.file == file)
                .nth(1)
                .and_then(|e| load(root, &e.hash).ok())
                .unwrap_or_default();
            let h = store(root, content)?;
            let (added, removed) = line_stats(&old_content, content);
            let mut idx = index.clone();
            if let Some(pos) = idx.iter().rposition(|e| e.file == file) {
                idx.remove(pos);
            }
            idx.push(HistoryEntry {
                ts: now,
                first_ts: Some(anchor),
                file: file.into(),
                hash: h.clone(),
                size: content.len(),
                label: None,
                added,
                removed,
            });
            let text: String = idx.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|s| s + "\n").collect();
            crate::util::write_atomic(&index_path(root), text.as_bytes())?;
            if old_hash != h && !idx.iter().any(|e| e.hash == old_hash) {
                let _ = std::fs::remove_file(obj_path(root, &old_hash));
            }
            return Ok(true);
        }
    }
    let prev = last.and_then(|l| load(root, &l.hash).ok()).unwrap_or_default();
    let (added, removed) = line_stats(&prev, content);
    let h = store(root, content)?;
    append_index(
        root,
        &HistoryEntry { ts: now, first_ts: None, file: file.into(), hash: h, size: content.len(), label: None, added, removed },
    )?;
    Ok(true)
}

/// Record a file's original content before its first edit (labelled, so it is never coalesced away).
pub fn add_baseline(root: &Path, file: &str, content: &str) -> anyhow::Result<()> {
    let h = store(root, content)?;
    append_index(
        root,
        &HistoryEntry {
            ts: crate::util::now_ms() - 1,
            first_ts: None,
            file: file.into(),
            hash: h,
            size: content.len(),
            label: Some("Before first edit in VellTeX".into()),
            added: 0,
            removed: 0,
        },
    )
}

/// Pin one file's current content as a labelled version that later saves never coalesce away
/// (used before restoring an old version). Skips the write if the latest version of the file
/// already holds exactly this content under a label.
pub fn checkpoint(root: &Path, file: &str, content: &str, label: &str) -> anyhow::Result<bool> {
    let index = read_index(root);
    let last = index.iter().rev().find(|e| e.file == file);
    let hash = blake3::hash(content.as_bytes()).to_hex()[..32].to_string();
    if let Some(l) = last {
        if l.hash == hash && l.label.is_some() {
            return Ok(false);
        }
    }
    let prev = last.and_then(|l| load(root, &l.hash).ok()).unwrap_or_default();
    let (added, removed) = line_stats(&prev, content);
    let h = store(root, content)?;
    append_index(
        root,
        &HistoryEntry { ts: crate::util::now_ms(), first_ts: None, file: file.into(), hash: h, size: content.len(), label: Some(label.into()), added, removed },
    )?;
    Ok(true)
}

/// Label the current state of every text file (a named project version).
pub fn add_label(root: &Path, label: &str) -> anyhow::Result<usize> {
    let mut batch = Vec::new();
    let ts = crate::util::now_ms();
    for e in walkdir::WalkDir::new(root).into_iter().filter_entry(|e| {
        let n = e.file_name().to_string_lossy();
        e.depth() == 0 || !(n.starts_with('.') || n == "node_modules")
    }).flatten() {
        if e.file_type().is_file() && crate::util::is_text_file(e.path()) {
            let rel = crate::util::rel_path(root, e.path());
            if let Ok(content) = crate::project::read_text(root, &rel) {
                let h = store(root, &content)?;
                batch.push(HistoryEntry { ts, first_ts: None, file: rel, hash: h, size: content.len(), label: Some(label.into()), added: 0, removed: 0 });
            }
        }
    }
    let n = batch.len();
    if n > 0 {
        std::fs::create_dir_all(hist_dir(root))?;
        let f = std::fs::OpenOptions::new().create(true).append(true).open(index_path(root))?;
        let mut w = std::io::BufWriter::new(f);
        for entry in &batch {
            writeln!(w, "{}", serde_json::to_string(entry)?)?;
        }
        w.flush()?;
    }
    Ok(n)
}

pub fn diff(old: &str, new: &str) -> Vec<DiffLine> {
    let d = similar::TextDiff::from_lines(old, new);
    let mut out = Vec::new();
    for c in d.iter_all_changes() {
        let kind = match c.tag() {
            similar::ChangeTag::Equal => "eq",
            similar::ChangeTag::Insert => "add",
            similar::ChangeTag::Delete => "del",
        };
        out.push(DiffLine {
            kind: kind.into(),
            old_line: c.old_index().map(|i| i as u32 + 1),
            new_line: c.new_index().map(|i| i as u32 + 1),
            text: c.value().trim_end_matches(['\n', '\r']).to_string(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalescing_anchors_window_and_gcs_superseded_object() {
        let root = std::env::temp_dir().join(format!("vt_test_hist_{}", crate::util::now_ms()));
        std::fs::create_dir_all(&root).unwrap();
        assert!(snapshot(&root, "main.tex", "v1\n", 120_000).unwrap());
        let e1 = read_index(&root).pop().unwrap();
        let obj1 = obj_path(&root, &e1.hash);
        assert!(obj1.is_file());
        // Save within the 2-minute coalescing window: replaces e1 and removes orphan obj1.
        assert!(snapshot(&root, "main.tex", "v2\n", 120_000).unwrap());
        let idx = read_index(&root);
        assert_eq!(idx.len(), 1);
        let e2 = idx[0].clone();
        assert_eq!(e2.first_ts, e1.first_ts.or(Some(e1.ts)));
        assert!(!obj1.exists(), "superseded unreferenced .gz should be removed");
        assert_eq!(load(&root, &e2.hash).unwrap(), "v2\n");

        // Simulate an entry whose first_ts is > 2 minutes old even though ts is recent: must NOT coalesce.
        let mut aged = read_index(&root);
        aged.last_mut().unwrap().first_ts = Some(crate::util::now_ms() - 180_000);
        let text: String = aged.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|s| s + "\n").collect();
        crate::util::write_atomic(&index_path(&root), text.as_bytes()).unwrap();
        assert!(snapshot(&root, "main.tex", "v3\n", 120_000).unwrap());
        let all = read_index(&root);
        assert_eq!(all.len(), 2);
        assert_eq!(load(&root, &all[1].hash).unwrap(), "v3\n");
        assert!(obj_path(&root, &e2.hash).is_file());
        let _ = std::fs::remove_dir_all(&root);
    }
}
