//! Small, dependency-free path helpers shared by the log parser, SyncTeX and the word counter.
//!
//! All helpers work on strings with forward slashes so that results are stable across platforms and
//! independent of whether the file actually exists.

use std::path::Path;

/// Returns `true` when path comparisons should ignore case (Windows file systems).
#[inline]
pub(crate) fn case_insensitive() -> bool {
    cfg!(windows)
}

/// Strips the Windows verbatim prefix (`\\?\` / `//?/`) that `canonicalize` produces.
fn strip_verbatim(s: &str) -> &str {
    if let Some(rest) = s.strip_prefix("//?/UNC/") {
        // Keep it as a UNC path: caller re-adds "//".
        return rest;
    }
    s.strip_prefix("//?/").unwrap_or(s)
}

/// Is the (already slash-normalized or raw) path string absolute?
pub(crate) fn is_absolute_str(p: &str) -> bool {
    let b = p.as_bytes();
    if b.first() == Some(&b'/') || b.first() == Some(&b'\\') {
        return true;
    }
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')
}

/// Lexically normalizes a path string: converts `\` to `/`, removes `.` segments and duplicate
/// separators, and resolves `..` segments where possible. A leading `/`, `//` (UNC) or drive
/// prefix (`C:/`) is preserved. Never touches the file system.
pub(crate) fn normalize(p: &str) -> String {
    let replaced = p.trim().replace('\\', "/");
    let unc_verbatim = replaced.starts_with("//?/UNC/");
    let s = strip_verbatim(&replaced);
    let (prefix, rest): (String, &str) = if unc_verbatim {
        ("//".to_string(), s)
    } else if let Some(r) = s.strip_prefix("//") {
        ("//".to_string(), r)
    } else if s.len() >= 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' {
        let drive = s[..1].to_ascii_uppercase();
        if s[2..].starts_with('/') {
            (format!("{drive}:/"), &s[3..])
        } else {
            (format!("{drive}:"), &s[2..])
        }
    } else if let Some(r) = s.strip_prefix('/') {
        ("/".to_string(), r)
    } else {
        (String::new(), s)
    };
    let absolute = !prefix.is_empty();
    let mut segs: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if matches!(segs.last(), Some(last) if *last != "..") {
                    segs.pop();
                } else if !absolute {
                    segs.push("..");
                }
            }
            other => segs.push(other),
        }
    }
    let joined = segs.join("/");
    if prefix.is_empty() && joined.is_empty() {
        ".".to_string()
    } else {
        format!("{prefix}{joined}")
    }
}

/// Converts a `Path` to a normalized forward-slash string.
pub(crate) fn normalize_path(p: &Path) -> String {
    normalize(&p.to_string_lossy())
}

/// Makes `p` absolute (resolving relative paths against `base`) and normalizes it.
pub(crate) fn absolutize(p: &str, base: &str) -> String {
    if is_absolute_str(p) {
        normalize(p)
    } else {
        normalize(&format!("{}/{}", base, p))
    }
}

/// Normalized absolute form of a directory given as a `Path` (relative paths are resolved against
/// the process's current directory when possible).
pub(crate) fn abs_dir(p: &Path) -> String {
    let s = p.to_string_lossy();
    if is_absolute_str(&s) {
        return normalize(&s);
    }
    match std::path::absolute(p) {
        Ok(a) => normalize_path(&a),
        Err(_) => normalize(&s),
    }
}

/// Comparison key for a normalized path (lowercased on case-insensitive platforms).
pub(crate) fn key(p: &str) -> String {
    if case_insensitive() {
        p.to_lowercase()
    } else {
        p.to_string()
    }
}

/// If `path` (normalized, absolute) lies inside `root` (normalized, absolute), returns the
/// relative remainder (without leading slash).
pub(crate) fn strip_root<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    if root == "/" {
        return path.strip_prefix('/').filter(|r| !r.is_empty());
    }
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return None;
    }
    if !case_insensitive() {
        return path.strip_prefix(root)?.strip_prefix('/');
    }
    // Compare segment-by-segment so Unicode case-length differences (e.g. `İ` vs `i\u{307}`, `ẞ` vs `ß`)
    // never slice at a wrong byte offset.
    let root_segs: Vec<&str> = root.split('/').collect();
    let mut rest = path;
    for rseg in &root_segs {
        let (pseg, after) = rest.split_once('/')?;
        let eq = pseg.eq_ignore_ascii_case(rseg) || pseg.to_lowercase() == rseg.to_lowercase();
        if !eq {
            return None;
        }
        rest = after;
    }
    if rest.is_empty() { None } else { Some(rest) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_basic() {
        assert_eq!(normalize("./main.tex"), "main.tex");
        assert_eq!(normalize(".\\chapters\\c1.tex"), "chapters/c1.tex");
        assert_eq!(normalize("D:/a/./b/../c.tex"), "D:/a/c.tex");
        assert_eq!(normalize("d:\\a\\\\b"), "D:/a/b");
        assert_eq!(normalize("/usr/./share//x"), "/usr/share/x");
        assert_eq!(normalize("../x/./y"), "../x/y");
        assert_eq!(normalize("\\\\?\\D:\\proj\\main.tex"), "D:/proj/main.tex");
        assert_eq!(normalize("/.."), "/");
        assert_eq!(normalize(""), ".");
    }

    #[test]
    fn strip_root_works() {
        assert_eq!(strip_root("D:/p/x/main.tex", "D:/p/x"), Some("main.tex"));
        assert_eq!(strip_root("D:/p/xy/main.tex", "D:/p/x"), None);
        assert_eq!(strip_root("/a.tex", "/"), Some("a.tex"));
        assert_eq!(strip_root("/", "/"), None);
        if case_insensitive() {
            assert_eq!(strip_root("d:/P/X/a.tex", "D:/p/x"), Some("a.tex"));
        }
    }
}
