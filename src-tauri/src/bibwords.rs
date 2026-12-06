//! Words the spell checker accepts in a project because the project's bibliography contains them:
//! the names and title words of the `.bib` files and of `thebibliography` blocks. Cached per
//! project and per file (by modification time and size); the project folder is re-scanned at
//! most every [`RESCAN`].

use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use vt_lint::{bibliography_words, BibSource, WordSet};

const RESCAN: Duration = Duration::from_secs(15);
/// Files larger than this are skipped (a bibliography is far smaller).
const MAX_FILE: u64 = 20 * 1024 * 1024;
/// At most this many directory entries are visited per scan.
const MAX_ENTRIES: usize = 20_000;

#[derive(Default)]
pub struct BibWordsCache {
    projects: Mutex<HashMap<String, Project>>,
}

struct Project {
    scanned: Instant,
    files: HashMap<PathBuf, FileWords>,
    words: Arc<WordSet>,
}

#[derive(Clone)]
struct FileWords {
    modified: Option<SystemTime>,
    len: u64,
    words: Arc<Vec<String>>,
}

/// Folders that never hold the project's own bibliography.
fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "node_modules" | "_minted" | "__pycache__" | "build" | "out" | "_build")
}

impl BibWordsCache {
    pub fn invalidate(&self, root: &Path) {
        let key = crate::util::normalize_for_compare(root);
        self.projects.lock().remove(&key);
    }

    /// The bibliography words of the project at `root` (empty if it has none).
    pub fn words(&self, root: &Path) -> Arc<WordSet> {
        let key = crate::util::normalize_for_compare(root);
        {
            let map = self.projects.lock();
            if let Some(p) = map.get(&key) {
                if p.scanned.elapsed() < RESCAN {
                    return p.words.clone();
                }
            }
        }
        let old = self.projects.lock().get(&key).map(|p| p.files.clone()).unwrap_or_default();
        let files = scan(root, &old);
        let mut all: Vec<String> = Vec::new();
        for f in files.values() {
            all.extend(f.words.iter().cloned());
        }
        let words = Arc::new(WordSet::new(all));
        let mut map = self.projects.lock();
        // Keep the cache small: a handful of recently linted projects.
        if map.len() > 16 {
            map.retain(|_, p| p.scanned.elapsed() < Duration::from_secs(600));
        }
        map.insert(key, Project { scanned: Instant::now(), files, words: words.clone() });
        words
    }
}

fn scan(root: &Path, old: &HashMap<PathBuf, FileWords>) -> HashMap<PathBuf, FileWords> {
    let mut out = HashMap::new();
    let walker = walkdir::WalkDir::new(root)
        .max_depth(8)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !(e.file_type().is_dir() && skip_dir(&e.file_name().to_string_lossy())));
    for entry in walker.take(MAX_ENTRIES).flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let source = match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()) {
            Some(e) if e == "bib" => BibSource::BibTeX,
            Some(e) if e == "tex" || e == "ltx" || e == "bbl" => BibSource::LaTeX,
            _ => continue,
        };
        let Ok(meta) = entry.metadata() else { continue };
        if meta.len() > MAX_FILE {
            continue;
        }
        let modified = meta.modified().ok();
        if let Some(prev) = old.get(path) {
            if prev.modified == modified && prev.len == meta.len() {
                out.insert(path.to_path_buf(), prev.clone());
                continue;
            }
        }
        let Ok(bytes) = std::fs::read(path) else { continue };
        let text = String::from_utf8_lossy(&bytes);
        let words = if source == BibSource::LaTeX && !text.contains("thebibliography") {
            Vec::new()
        } else {
            bibliography_words(&text, source)
        };
        out.insert(path.to_path_buf(), FileWords { modified, len: meta.len(), words: Arc::new(words) });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_bib_and_thebibliography_words() {
        let root = std::env::temp_dir().join(format!("vt_bibwords_{}_{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir_all(root.join("refs")).unwrap();
        std::fs::create_dir_all(root.join(".velltex")).unwrap();
        std::fs::write(root.join("refs/lib.bib"), "@article{a, author = {Okonkwoeze, G. M.}, title = {Magnonics revisited}}").unwrap();
        std::fs::write(root.join("main.tex"), "\\begin{thebibliography}{9}\\bibitem{b} P. Tamurakawa, Rep.\\end{thebibliography}").unwrap();
        std::fs::write(root.join(".velltex/x.bib"), "@misc{c, author = {Hiddenname, A.}}").unwrap();
        let cache = BibWordsCache::default();
        let w = cache.words(&root);
        assert!(w.contains("Okonkwoeze") && w.contains("Magnonics") && w.contains("Tamurakawa"));
        assert!(!w.contains("Hiddenname"), "hidden folders are skipped");
        // Cached: a new file is only seen after the rescan interval.
        std::fs::write(root.join("more.bib"), "@misc{d, author = {Laterauthor, B.}}").unwrap();
        assert!(!cache.words(&root).contains("Laterauthor"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
