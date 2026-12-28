//! Which files of a project folder are shared, and safe reading/writing of them.
//!
//! Paths in the shared document come from other computers, so every path is checked before it
//! touches the disk: project-relative, forward slashes, no `..`, no drive letters or alternate data
//! streams, no Windows device names, and never VellTeX/Git metadata or build artifacts.

use std::path::{Path, PathBuf};

/// Largest text file shared as editable text (bigger text files are shared as binary).
pub const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
/// Largest binary file shared (figures, PDFs, data).
pub const MAX_BINARY_BYTES: u64 = 100 * 1024 * 1024;
/// Most files shared from one project.
pub const MAX_FILES: usize = 5000;

const SKIP_DIRS: &[&str] = &[".velltex", ".git", ".svn", ".hg", "node_modules", "__pycache__", ".vscode", ".idea", "_minted"];
const SKIP_EXT: &[&str] = &[
    "aux", "log", "synctex", "fdb_latexmk", "fls", "bcf", "blg", "out", "toc", "lof", "lot", "xdv", "dvi", "nav", "snm",
    "vrb", "idx", "ilg", "ind", "glg", "glo", "gls", "ist", "run", "vt-tmp", "tmp", "swp", "bak",
];
const SKIP_NAMES: &[&str] = &[".ds_store", "thumbs.db", "desktop.ini", ".gitkeep"];
const WINDOWS_DEVICES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Is `rel` a well-formed project-relative path that is shared? (Checked for every path that
/// arrives from another computer, and for every local file before it is shared.)
pub fn is_shared_path(rel: &str) -> bool {
    if rel.is_empty() || rel.len() > 400 || rel.starts_with('/') || rel.contains('\\') || rel.contains(':') {
        return false;
    }
    let segs: Vec<&str> = rel.split('/').collect();
    if segs.len() > 16 {
        return false;
    }
    for (i, seg) in segs.iter().enumerate() {
        if seg.is_empty() || *seg == "." || *seg == ".." || seg.len() > 200 {
            return false;
        }
        if seg.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*')) {
            return false;
        }
        // Windows silently strips trailing dots/spaces, so "a.tex." would alias "a.tex".
        if seg.ends_with('.') || seg.ends_with(' ') || seg.starts_with(' ') {
            return false;
        }
        let lower = seg.to_lowercase();
        let stem = lower.split('.').next().unwrap_or("");
        if WINDOWS_DEVICES.contains(&stem) {
            return false;
        }
        let last = i == segs.len() - 1;
        if SKIP_DIRS.contains(&lower.as_str()) {
            return false;
        }
        if last {
            if SKIP_NAMES.contains(&lower.as_str()) || lower.starts_with("~$") || lower.ends_with('~') || lower.starts_with(".#") {
                return false;
            }
            if lower.ends_with(".synctex.gz") || lower.ends_with(".run.xml") || lower.ends_with(".synctex(busy)") {
                return false;
            }
            if let Some(ext) = lower.rsplit_once('.').map(|(_, e)| e) {
                if SKIP_EXT.contains(&ext) {
                    return false;
                }
            }
        }
    }
    true
}

/// Absolute path of a shared file, or `None` if the path is not allowed or escapes the project
/// (including through a symlink or junction inside it).
pub fn resolve(root: &Path, rel: &str) -> Option<PathBuf> {
    if !is_shared_path(rel) {
        return None;
    }
    crate::util::resolve_in(root, rel).ok()
}

/// The name two paths have in common when they differ only in letter case or Unicode form
/// (`Fig.tex` and `fig.tex`; `é` written as one character or as `e` plus an accent): one file on
/// Windows and (by default) macOS, two on Linux. Of such names only one is shared.
pub fn fold(rel: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    rel.nfc().collect::<String>().to_lowercase()
}

/// Ask Windows for the stored name of one entry, without listing all its siblings.
/// Only an exact long-name match is conclusive. Aliases and errors use the normal
/// directory walk, including its treatment of short names and Unicode variants.
#[cfg(windows)]
fn exact_name(dir: &Path, seg: &str) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};

    let path: Vec<u16> = dir.join(seg).as_os_str().encode_wide().chain([0]).collect();
    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: the path is NUL-terminated, the output buffer is valid for the call,
    // and each successful search handle is closed exactly once.
    unsafe {
        let handle = FindFirstFileW(path.as_ptr(), &mut data);
        if handle == INVALID_HANDLE_VALUE {
            return false;
        }
        FindClose(handle);
    }
    data.cFileName.iter().copied().take_while(|&c| c != 0).eq(seg.encode_utf16())
}

/// Where `rel` is on disk and whether it is spelled exactly so: `None` when there is no such file
/// in any spelling; `(path, false)` when the disk has it under another spelling, which on Windows
/// and macOS is the same file.
pub fn disk_spelling(root: &Path, rel: &str) -> Option<(PathBuf, bool)> {
    let full = resolve(root, rel)?;
    std::fs::symlink_metadata(&full).ok()?;
    let mut dir = root.to_path_buf();
    let mut exact = true;
    'segments: for seg in rel.split('/') {
        #[cfg(windows)]
        if exact_name(&dir, seg) {
            dir.push(seg);
            continue;
        }
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == seg {
                dir.push(seg);
                continue 'segments;
            }
            names.push(name);
        }
        let f = fold(seg);
        match names.into_iter().find(|n| fold(n) == f) {
            Some(n) => {
                exact = false;
                dir.push(n);
            }
            None => dir.push(seg),
        }
    }
    Some((dir, exact))
}

/// Every shared file currently in the project folder (project-relative, forward slashes).
pub fn scan(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let walker = walkdir::WalkDir::new(root).max_depth(16).follow_links(false).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        let n = e.file_name().to_string_lossy().to_lowercase();
        !SKIP_DIRS.contains(&n.as_str())
    });
    for e in walker.flatten() {
        if !e.file_type().is_file() {
            continue;
        }
        let rel = crate::util::rel_path(root, e.path());
        if is_shared_path(&rel) {
            out.push(rel);
            if out.len() >= MAX_FILES {
                break;
            }
        }
    }
    out.sort();
    out
}

/// What a file on disk is shared as.
pub enum Content {
    Text(String),
    Binary { hash: [u8; 32], size: u64 },
}

/// Read a shared file. `None` if it is missing, a directory or too large.
pub fn read(path: &Path) -> Option<Content> {
    let md = std::fs::metadata(path).ok()?;
    if !md.is_file() || md.len() > MAX_BINARY_BYTES {
        return None;
    }
    let mut bytes = std::fs::read(path).ok()?;
    if crate::util::is_text_file(path) && bytes.len() <= MAX_TEXT_BYTES {
        match String::from_utf8(bytes) {
            Ok(s) => return Some(Content::Text(s)),
            Err(e) => bytes = e.into_bytes(),
        }
    }
    Some(Content::Binary { hash: *blake3::hash(&bytes).as_bytes(), size: bytes.len() as u64 })
}

/// How a binary file is recorded in the shared document: `blake3:<hex>:<size>`.
pub fn blob_ref(hash: &[u8; 32], size: u64) -> String {
    format!("blake3:{}:{size}", hex_encode(hash))
}

pub fn parse_blob_ref(s: &str) -> Option<([u8; 32], u64)> {
    let mut it = s.strip_prefix("blake3:")?.splitn(2, ':');
    let hex = it.next()?;
    let size = it.next()?.parse().ok()?;
    let bytes = hex_decode(hex)?;
    Some((bytes.try_into().ok()?, size))
}

pub fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Remove a file that a collaborator deleted. Goes to the system trash where possible, so a
/// deletion from another computer can always be recovered here.
pub fn remove(path: &Path, use_trash: bool) {
    if !path.is_file() {
        return;
    }
    if use_trash && trash::delete(path).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_paths() {
        for ok in ["main.tex", "chapters/intro.tex", "figures/plot 1.png", "refs.bib", "a/b/c/d.sty", ".latexmkrc"] {
            assert!(is_shared_path(ok), "{ok}");
        }
        for bad in [
            "", "/etc/passwd", "../x.tex", "a/../b.tex", "C:/x.tex", "a\\b.tex", "file.tex:stream", "con.tex", "a/NUL",
            "a.tex.", " a.tex", ".velltex", ".velltex/project.json", ".git", "sub/.git", ".git/config", "main.aux", "main.log", "main.synctex.gz",
            "x.vt-tmp", "~$doc.docx", "a//b.tex", "./a.tex", "a/./b.tex", "x?.tex",
        ] {
            assert!(!is_shared_path(bad), "{bad}");
        }
    }

    #[test]
    fn blob_refs() {
        let h = [0xab; 32];
        let r = blob_ref(&h, 1234);
        assert_eq!(parse_blob_ref(&r), Some((h, 1234)));
        assert_eq!(parse_blob_ref("blake3:zz:1"), None);
        assert_eq!(parse_blob_ref("x"), None);
    }

    #[test]
    fn names_that_are_one_file_on_windows_and_macos() {
        assert_eq!(fold("Chapters/Fig.TEX"), fold("chapters/fig.tex"));
        assert_eq!(fold("caf\u{e9}.tex"), fold("cafe\u{301}.tex"));
        assert_ne!(fold("fig1.tex"), fold("fig2.tex"));
        let d = std::env::temp_dir().join(format!("vt-collab-spelling-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Figs")).unwrap();
        std::fs::write(d.join("Figs/Plot.png"), b"x").unwrap();
        assert_eq!(disk_spelling(&d, "Figs/Plot.png"), Some((d.join("Figs").join("Plot.png"), true)));
        assert_eq!(disk_spelling(&d, "figs/missing.png"), None);
        let insensitive = d.join("figs/plot.png").exists();
        assert_eq!(disk_spelling(&d, "figs/plot.png"), insensitive.then(|| (d.join("Figs").join("Plot.png"), false)));
        // Do not cache directory listings: external saves and case-only renames are observed immediately.
        std::fs::rename(d.join("Figs/Plot.png"), d.join("Figs/café.png")).unwrap();
        assert_eq!(disk_spelling(&d, "Figs/Plot.png"), None);
        let actual = std::fs::read_dir(d.join("Figs")).unwrap().next().unwrap().unwrap().file_name();
        let rel = format!("Figs/{}", actual.to_str().unwrap());
        assert_eq!(disk_spelling(&d, &rel), Some((d.join(&rel), true)));
        if d.join("figs").is_dir() {
            let other = rel.replacen("Figs", "figs", 1);
            assert_eq!(disk_spelling(&d, &other), Some((d.join(&rel), false)));
        }
        assert_eq!(disk_spelling(&d, "Figs/*.png"), None);
        assert_eq!(disk_spelling(&d, "Figs/../Figs/café.png"), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn invalid_utf8_text_stays_binary_with_the_original_bytes() {
        let d = std::env::temp_dir().join(format!("vt-collab-encoding-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let file = d.join("chapter.tex");
        let invalid = b"text\xff\r\n";
        std::fs::write(&file, invalid).unwrap();
        let Some(Content::Binary { hash, size }) = read(&file) else { panic!("expected binary") };
        assert_eq!(hash, *blake3::hash(invalid).as_bytes());
        assert_eq!(size, invalid.len() as u64);
        std::fs::write(&file, "🌐\r\n").unwrap();
        assert!(matches!(read(&file), Some(Content::Text(s)) if s == "🌐\r\n"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn scan_skips_metadata_and_build_files() {
        let d = std::env::temp_dir().join(format!("vt-collab-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in ["main.tex", "fig/a.png", ".velltex/project.json", ".git/HEAD", "sub/.git", "main.aux", "node_modules/x.js"] {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"x").unwrap();
        }
        assert_eq!(scan(&d), vec!["fig/a.png".to_string(), "main.tex".to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
