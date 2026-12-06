//! Project-wide search and replace (fast: parallel-free but streaming, .gitignore aware).

use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub file: String,
    pub line: u32,
    /// UTF-16 column offsets inside the line (CodeMirror friendly)
    pub from: u32,
    pub to: u32,
    /// UTF-16 offset of the first character in the bounded preview.
    pub preview_from: u32,
    pub text: String,
}

fn pattern(query: &str, regex: bool, case_sensitive: bool, whole_word: bool) -> anyhow::Result<regex::Regex> {
    let mut pat = if regex { query.to_string() } else { regex::escape(query) };
    if whole_word {
        pat = format!(r"\b(?:{pat})\b");
    }
    Ok(regex::RegexBuilder::new(&pat).case_insensitive(!case_sensitive).build()?)
}

pub fn search(root: &Path, query: &str, regex: bool, case_sensitive: bool, whole_word: bool, limit: usize) -> anyhow::Result<Vec<SearchHit>> {
    if query.is_empty() || limit == 0 {
        return Ok(vec![]);
    }
    let re = pattern(query, regex, case_sensitive, whole_word)?;
    let mut hits = Vec::new();
    let walker = ignore::WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .filter_entry(|e| {
            let n = e.file_name().to_string_lossy();
            n != ".velltex" && n != "node_modules"
        })
        .build();
    for e in walker.flatten() {
        if !e.file_type().map(|t| t.is_file()).unwrap_or(false) || !crate::util::is_text_file(e.path()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        let rel = crate::util::rel_path(root, e.path());
        for (i, line) in text.lines().enumerate() {
            for m in re.find_iter(line) {
                let from = line[..m.start()].encode_utf16().count() as u32;
                let to = from + line[m.start()..m.end()].encode_utf16().count() as u32;
                let start = line[..m.start()].char_indices().rev().nth(29).map_or(0, |(i, _)| i);
                let preview_from = from - line[start..m.start()].encode_utf16().count() as u32;
                let shown: String = line[start..].chars().take(300).collect();
                hits.push(SearchHit { file: rel.clone(), line: i as u32 + 1, from, to, preview_from, text: shown });
                if hits.len() >= limit {
                    return Ok(hits);
                }
            }
        }
    }
    Ok(hits)
}

/// Replace in all files; returns number of replacements. Files are written atomically.
pub fn replace_all(root: &Path, query: &str, replacement: &str, regex: bool, case_sensitive: bool, whole_word: bool) -> anyhow::Result<usize> {
    replace_all_with_hooks(root, query, replacement, regex, case_sensitive, whole_word, |_, _, _, _| {}, |_, _, _| {})
}

/// Replace in all files, invoking `on_before_write(abs, rel, old_text, new_text)` before each
/// atomic write and `on_after_write(abs, rel, new_text)` afterward.
#[allow(clippy::too_many_arguments)]
pub fn replace_all_with_hooks<B, A>(
    root: &Path,
    query: &str,
    replacement: &str,
    regex: bool,
    case_sensitive: bool,
    whole_word: bool,
    mut on_before_write: B,
    mut on_after_write: A,
) -> anyhow::Result<usize>
where
    B: FnMut(&Path, &str, &str, &str),
    A: FnMut(&Path, &str, &str),
{
    if query.is_empty() {
        return Ok(0);
    }
    let re = pattern(query, regex, case_sensitive, whole_word)?;
    let rep = if regex { replacement.to_string() } else { replacement.replace('$', "$$") };
    let mut n = 0;
    let walker = ignore::WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            name != ".velltex" && name != "node_modules"
        })
        .build();
    for e in walker.flatten() {
        if !e.file_type().map(|t| t.is_file()).unwrap_or(false) || !crate::util::is_text_file(e.path()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        let mut count = 0;
        let mut new = String::new();
        // Search previews match individual lines. Use identical subjects for anchors and captures,
        // preserving the original mix of CRLF, LF and unterminated final lines.
        for raw in text.split_inclusive('\n') {
            let line = raw.strip_suffix("\r\n").or_else(|| raw.strip_suffix('\n')).unwrap_or(raw);
            let mut end = 0;
            for caps in re.captures_iter(line) {
                let m = caps.get(0).unwrap();
                new.push_str(&line[end..m.start()]);
                caps.expand(&rep, &mut new);
                end = m.end();
                count += 1;
            }
            new.push_str(&raw[end..]);
        }
        if count > 0 {
            let rel = crate::util::rel_path(root, e.path());
            on_before_write(e.path(), &rel, &text, &new);
            crate::util::write_atomic(e.path(), new.as_bytes())?;
            on_after_write(e.path(), &rel, &new);
            n += count;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_matches_replacement_with_alternation_anchors_and_crlf() {
        let dir = std::env::temp_dir().join(format!("vt-search-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("main.tex");
        std::fs::write(&file, "category bobcat dogma hotdog\r\ncat\ndog").unwrap();
        assert!(search(&dir, "cat", false, true, false, 0).unwrap().is_empty());
        assert_eq!(search(&dir, "cat|dog", true, true, true, 100).unwrap().len(), 2);
        assert_eq!(replace_all(&dir, "^(cat|dog)$", "<$1>", true, true, false).unwrap(), 2);
        assert_eq!(std::fs::read_to_string(file).unwrap(), "category bobcat dogma hotdog\r\n<cat>\n<dog>");
        std::fs::write(dir.join("long.tex"), format!("{}needle", "🦀".repeat(320))).unwrap();
        let hits = search(&dir, "needle", false, true, false, 1).unwrap();
        assert_eq!(hits[0].from, 640);
        assert_eq!(hits[0].preview_from, 580);
        assert!(hits[0].text.ends_with("needle"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replace_all_ignores_empty_query_and_internal_dirs() {
        let dir = std::env::temp_dir().join(format!("vt_test_search_{}", crate::util::now_ms()));
        std::fs::create_dir_all(dir.join(".velltex")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(dir.join("main.tex"), "hello world").unwrap();
        std::fs::write(dir.join(".velltex/project.json"), r#"{"name":"hello"}"#).unwrap();
        std::fs::write(dir.join("node_modules/pkg.txt"), "hello").unwrap();

        assert_eq!(replace_all(&dir, "", "X", false, false, false).unwrap(), 0);
        assert_eq!(std::fs::read_to_string(dir.join("main.tex")).unwrap(), "hello world");

        let n = replace_all(&dir, "hello", "hi", false, false, false).unwrap();
        assert_eq!(n, 1);
        assert_eq!(std::fs::read_to_string(dir.join("main.tex")).unwrap(), "hi world");
        assert!(std::fs::read_to_string(dir.join(".velltex/project.json")).unwrap().contains("hello"));
        assert_eq!(std::fs::read_to_string(dir.join("node_modules/pkg.txt")).unwrap(), "hello");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
