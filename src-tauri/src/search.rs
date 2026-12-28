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
            // find_iter yields non-overlapping matches in order. Count each gap once,
            // even on a whole paragraph exported as one long Unicode line.
            let (mut byte, mut column) = (0, 0);
            for m in re.find_iter(line) {
                let from = column + line[byte..m.start()].encode_utf16().count();
                let to = from + m.as_str().encode_utf16().count();
                (byte, column) = (m.end(), to);
                // Advance by scalar values, retaining the unconsumed slices as byte
                // boundaries. A short prefix or suffix simply exhausts the iterator.
                let mut before = line[..m.start()].chars();
                before.nth_back(29);
                let start = before.as_str().len();
                let preview_from = from - line[start..m.start()].encode_utf16().count();
                let mut rest = line[start..].chars();
                rest.nth(299);
                let shown = line[start..line.len() - rest.as_str().len()].to_string();
                hits.push(SearchHit {
                    file: rel.clone(),
                    line: i as u32 + 1,
                    from: from as u32,
                    to: to as u32,
                    preview_from: preview_from as u32,
                    text: shown,
                });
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
        let (mut offset, mut copied) = (0, 0);
        // Search previews match individual lines. Use identical subjects for anchors and captures,
        // preserving the original mix of CRLF, LF and unterminated final lines.
        for raw in text.split_inclusive('\n') {
            let line = raw.strip_suffix("\r\n").or_else(|| raw.strip_suffix('\n')).unwrap_or(raw);
            for caps in re.captures_iter(line) {
                let m = caps.get(0).unwrap();
                // Copy unchanged spans only when we have a match. Most files need no output.
                new.push_str(&text[copied..offset + m.start()]);
                caps.expand(&rep, &mut new);
                copied = offset + m.end();
                count += 1;
            }
            offset += raw.len();
        }
        if count > 0 {
            new.push_str(&text[copied..]);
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
    fn dense_unicode_hits_keep_code_unit_offsets_and_scalar_previews() {
        let root = std::env::temp_dir().join(format!("vt-search-unicode-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let text = format!("prefix\r\n{}\n🦀e\u{301}ββ\n\nlast🦀", "é🦀β café🦀 ".repeat(440));
        std::fs::write(root.join("main.tex"), &text).unwrap();
        for query in [r"🦀|β+|é", r"^|$|\b", r"é🦀β", r"(?i)cafÉ", r".{307}"] {
            let hits = search(&root, query, true, true, false, 2000).unwrap();
            let mut actual = hits.iter();
            let re = regex::Regex::new(query).unwrap();
            'lines: for (i, line) in text.lines().enumerate() {
                for m in re.find_iter(line) {
                    let hit = actual.next().unwrap();
                    let start = line[..m.start()].chars().count().saturating_sub(30);
                    assert_eq!(hit.line, i as u32 + 1);
                    assert_eq!(hit.from as usize, line[..m.start()].encode_utf16().count());
                    assert_eq!(hit.to as usize, line[..m.end()].encode_utf16().count());
                    assert_eq!(hit.preview_from as usize, line.chars().take(start).map(char::len_utf16).sum::<usize>());
                    assert_eq!(hit.text, line.chars().skip(start).take(300).collect::<String>());
                    if actual.len() == 0 && hits.len() == 2000 {
                        break 'lines;
                    }
                }
            }
            assert!(actual.next().is_none());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sparse_replacements_keep_unmatched_lines_and_original_hook_values() {
        let root = std::env::temp_dir().join(format!("vt-search-hooks-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("main.tex");
        let old = "prefix\r\nunchanged\n🦀catcat\r\n\nspace\ncat\r\ntail";
        let expected = "prefix\r\nunchanged\n🦀<cat><cat>\r\n\nspace\n<cat>\r\ntail";
        std::fs::write(&path, old).unwrap();
        let n = replace_all_with_hooks(&root, "(cat)", "<$1>", true, true, false, |p, _, before, after| {
            assert_eq!(std::fs::read_to_string(p).unwrap(), old);
            assert_eq!((before, after), (old, expected));
        }, |p, _, after| {
            assert_eq!(std::fs::read_to_string(p).unwrap(), expected);
            assert_eq!(after, expected);
        }).unwrap();
        assert_eq!(n, 3);
        assert_eq!(replace_all(&root, r"^$", "$$", true, true, false).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(path).unwrap(), expected.replace("\r\n\n", "\r\n$\n"));
        std::fs::remove_dir_all(root).unwrap();
    }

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
