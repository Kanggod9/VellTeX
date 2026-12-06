//! Parser for TeX engine logs (`.log`) and BibTeX/biber logs (`.blg`).
//!
//! The LaTeX log parser works line by line on a log that has first been *unwrapped* (TeX wraps log
//! lines at `max_print_line`, 79 characters by default). It keeps a stack of open input files by
//! tracking `(file` / `)` pairs, while skipping lines that belong to messages (error context lines,
//! overfull box displays, warning continuations) so that parentheses inside user text do not corrupt
//! the stack. Recognized messages become [`LogEntry`] values; summary flags (rerun needed, undefined
//! references, bibliography tool wanted, ...) are collected into a [`LogSummary`].

use crate::hints::hint_for;
use crate::pathutil;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Serialize;
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::Path;

/// Severity of a log entry. Serialized as lowercase strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    /// A TeX/LaTeX/BibTeX error.
    Error,
    /// A warning (LaTeX, package, class, font, BibTeX, biber).
    Warning,
    /// Overfull/underfull `\hbox`/`\vbox` messages.
    Typesetting,
    /// Informational entries (e.g. a missing `.bbl` file on the first run).
    Info,
}

/// A human-oriented explanation of a log entry with concrete fixes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hint {
    /// Short human title, e.g. "Undefined control sequence".
    pub title: String,
    /// What it means, in plain language (1-3 sentences).
    pub explanation: String,
    /// Concrete fixes, most likely first.
    pub suggestions: Vec<String>,
    /// Optional documentation link.
    pub url: Option<String>,
}

/// One message from a TeX, BibTeX or biber log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub level: LogLevel,
    /// One-line cleaned message.
    pub message: String,
    /// Full raw block including context lines (`l.12 ...`).
    pub content: String,
    /// Project-relative path with forward slashes when the file is inside the project; otherwise as
    /// printed (with normalized slashes).
    pub file: Option<String>,
    /// 1-based line number.
    pub line: Option<u32>,
    /// `"latex"`, `"bibtex"`, `"biber"` or `"makeindex"`.
    pub source: String,
    /// Package or class that issued the message, if any.
    pub package: Option<String>,
    /// Missing file name (e.g. `"foo.sty"`) for "file not found" errors.
    pub missing_file: Option<String>,
    pub hint: Option<Hint>,
}

impl LogEntry {
    /// Creates an entry with the given level and message (source `"latex"`, everything else empty).
    pub fn new(level: LogLevel, message: impl Into<String>) -> Self {
        let message = message.into();
        LogEntry {
            level,
            content: message.clone(),
            message,
            file: None,
            line: None,
            source: "latex".to_string(),
            package: None,
            missing_file: None,
            hint: None,
        }
    }
}

/// Result of parsing a LaTeX log.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogSummary {
    pub entries: Vec<LogEntry>,
    pub errors: usize,
    pub warnings: usize,
    pub typesetting: usize,
    /// "Rerun to get cross-references right", "Label(s) may have changed", rerunfilecheck, ...
    pub rerun_needed: bool,
    pub undefined_references: bool,
    pub undefined_citations: bool,
    /// "No file main.bbl" / biblatex "Please (re)run Biber/BibTeX".
    pub missing_bbl: bool,
    /// biblatex (biber backend) is in use or asked for biber.
    pub wants_biber: bool,
    /// A `.bbl` is used without biblatex (classic `\bibliography`), or biblatex asked for BibTeX.
    pub wants_bibtex: bool,
    /// "Emergency stop", "Fatal error occurred", no PDF produced.
    pub fatal: bool,
}

// ---------------------------------------------------------------------------------------------
// Regexes
// ---------------------------------------------------------------------------------------------

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: Lazy<Regex> = Lazy::new(|| Regex::new($pat).expect("valid regex"));
    };
}

re!(FLE_RE, r"^(.+?):(\d+): (.*)$");
re!(
    LATEX_WARN_RE,
    r"^(LaTeX Font|LaTeX|LaTeX3|Babel|pdfTeX|XeTeX|LuaTeX) [Ww]arning: ?(.*)$"
);
re!(
    PKG_WARN_RE,
    r"^(?:Package|Class|Module) ([^\s:]+) [Ww]arning: ?(.*)$"
);
re!(
    INFO_RE,
    r"^(?:(?:Package|Class|Module) ([^\s:]+)|LaTeX(?: Font)?|LaTeX3) Info: "
);
re!(
    BOX_RE,
    r"^(?:Over|Under)full \\[hv]box \([^)]*\) (?:in paragraph at lines (\d+)--(\d+)|in alignment at lines (\d+)--(\d+)|detected at line (\d+)|has occurred while \\output is active)"
);
re!(CONTEXT_LINE_RE, r"^l\.(\d+)(?: |$)");
re!(
    CONTEXT_LABEL_RE,
    r"^<(?:argument|to be read again|recently read|inserted text|output|write|template|everypar|everymath|everydisplay|everyhbox|everyvbox|everyjob|everycr|mark|export|\*|read [^>]*)>"
);
re!(INPUT_LINE_RE, r"on input line (\d+)");
re!(AT_LINES_RE, r"\bat lines? (\d+)");
re!(
    ERR_PKG_RE,
    r"^(?:Fatal )?(?:Package|Class|Module) ([^\s:]+) Error"
);
re!(CONT_RE, r"^\(([A-Za-z][A-Za-z0-9@_.\-]*)\)(\s*)(.*)$");
re!(NO_FILE_RE, r"^No file (.+)\.([A-Za-z]+)\.\s*$");
re!(MISSING_FILE_RE, r#"[Ff]ile [`'"]([^'"`]+)['"] not found"#);
re!(CANT_FIND_RE, r"I can't find file [`']([^']+)'");
re!(
    TFM_RE,
    r"Font \\?\S+=(\S+?)(?: at [^ ]+| scaled \d+)? not loadable: Metric \(TFM\) file"
);
re!(
    UNDEF_REF_RE,
    r#"(?:Hyper r|R)eference [`'"]([^'"]+)['"] on page \S+ undefined"#
);
re!(
    UNDEF_CITE_RE,
    r#"Citation [`'"]([^'"]+)['"](?: on page \S+)? undefined"#
);

// BibTeX / biber
re!(BIBTEX_LOC_RE, r"^(.*?)-{2,3}line (\d+) of file (.+?)\s*$");
re!(BIBTEX_WHILE_RE, r"^(.*?)---while reading file (.+?)\s*$");
re!(
    BIBER_RE,
    r"^(?:\[\d+\]\s+)?(?:[^\s>]+>\s+)?(INFO|WARN|ERROR|FATAL) - (.*)$"
);
re!(
    BIBER_SUBSYS_RE,
    r"BibTeX subsystem: (.+?), line (\d+), (.*)$"
);
re!(
    BIBER_FILE_RE,
    r"(?i)(?:in file|file|entry '[^']*' \()\s*'?([^'()]+?\.bib)'?"
);
re!(BIBER_SOURCE_RE, r"Found BibTeX data source '(.+)'");
re!(BIBER_LINE_RE, r"\bline (\d+)\b");
re!(
    BIBER_CANNOT_FIND_RE,
    r"Cannot find (?:file |control file )?'([^']+)'"
);
re!(
    BIBTEX_COULDNT_OPEN_RE,
    r"I couldn't open (?:database |style |auxiliary )?file (?:name )?[`']?([^'\s]+)'?"
);

// ---------------------------------------------------------------------------------------------
// Line unwrapping
// ---------------------------------------------------------------------------------------------

/// Default `max_print_line` of TeX distributions.
const DEFAULT_WRAP: usize = 79;

fn char_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().count()
    }
}

/// Detects whether the log was hard-wrapped by TeX and returns the wrap width.
fn detect_wrap_width(raw: &[&str]) -> Option<usize> {
    // Histogram of line lengths (chars); a few lines (memory statistics, font lists) are written
    // without wrapping, so a small number of longer lines is tolerated.
    const MAXW: usize = 256;
    let mut hist = [0usize; MAXW + 1];
    for l in raw.iter().skip(1) {
        let c = char_len(l).min(MAXW);
        hist[c] += 1;
        if l.len() != c && l.len() < MAXW && !l.is_ascii() {
            // pdfTeX counts bytes, XeTeX counts characters: record both.
            hist[l.len()] += 1;
        }
    }
    let longer = |w: usize| hist[w + 1..].iter().sum::<usize>();
    let qualifies = |w: usize, min: usize| hist[w] >= min && longer(w) * 3 <= hist[w];
    if qualifies(DEFAULT_WRAP, 1) {
        return Some(DEFAULT_WRAP);
    }
    // Some other fixed width (e.g. a custom max_print_line): many lines of exactly that length.
    (40..MAXW)
        .filter(|&w| qualifies(w, 5))
        .max_by_key(|&w| hist[w])
}

/// Lines that clearly start a new message; used to avoid joining them onto a wrapped line.
fn starts_new_message(l: &str) -> bool {
    l.starts_with("! ")
        || l.starts_with("LaTeX Warning:")
        || l.starts_with("LaTeX Font Warning:")
        || l.starts_with("Package ")
        || l.starts_with("Class ")
        || l.starts_with("Overfull \\")
        || l.starts_with("Underfull \\")
        || CONTEXT_LINE_RE.is_match(l)
        || FLE_RE.captures(l).is_some_and(|c| is_file_like(&c[1]))
}

/// Splits the log into lines and undoes TeX's hard wrapping at `max_print_line`.
fn unwrap_lines(log: &str) -> Vec<Cow<'_, str>> {
    let raw: Vec<&str> = log
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let Some(width) = detect_wrap_width(&raw) else {
        return raw.into_iter().map(Cow::Borrowed).collect();
    };
    let is_full = |l: &str| l.len() == width || (!l.is_ascii() && char_len(l) == width);
    let mut out: Vec<Cow<'_, str>> = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let first = raw[i];
        if i == 0 || !is_full(first) {
            out.push(Cow::Borrowed(first));
            i += 1;
            continue;
        }
        let mut cur = String::from(first);
        let mut last_full = true;
        i += 1;
        while last_full && i < raw.len() {
            let next = raw[i];
            if !next.is_empty() && starts_new_message(next) {
                break;
            }
            cur.push_str(next);
            last_full = is_full(next);
            i += 1;
        }
        out.push(Cow::Owned(cur));
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// Collapses whitespace runs into single spaces and trims.
fn clean_message(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(ch);
        }
    }
    out
}

/// Does a token printed after `(` look like a file name?
fn is_file_like(name: &str) -> bool {
    if name.is_empty() || name.len() > 1024 {
        return false;
    }
    let b = name.as_bytes();
    if name.starts_with("./") || name.starts_with("../") || name.starts_with(".\\") {
        return true;
    }
    if (b[0] == b'/' || b[0] == b'\\' || name.starts_with("~/")) && name.len() > 2 {
        return true;
    }
    if b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')
    {
        return true;
    }
    // bare name with an extension: "main.tex", "chapters/c1.tex"
    if let Some(dot) = name.rfind('.') {
        let ext = &name[dot + 1..];
        let stem = &name[..dot];
        if !stem.is_empty()
            && !ext.is_empty()
            && ext.len() <= 10
            && ext.as_bytes()[0].is_ascii_alphabetic()
            && ext
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            && !name.contains([',', ';', '=', '\'', '`', '{', '}', '"'])
        {
            return true;
        }
    }
    false
}

/// Reads a file token starting at byte `start` (just after `(`). Returns (name, end index).
fn file_token(line: &str, start: usize) -> Option<(&str, usize)> {
    let rest = line.get(start..)?;
    if let Some(q) = rest.strip_prefix('"') {
        let end = q.find('"')?;
        let name = &q[..end];
        return if is_file_like(name) {
            Some((name, start + 1 + end + 1))
        } else {
            None
        };
    }
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '<' || c == '>')
        .unwrap_or(rest.len());
    let name = &rest[..end];
    if is_file_like(name) {
        Some((name, start + end))
    } else {
        None
    }
}

/// Cheap pre-filter for file-line-error lines: contains `:<digits>: `.
fn has_line_number_colon(line: &str) -> bool {
    let b = line.as_bytes();
    let mut i = 0;
    while let Some(p) = b[i..].iter().position(|&c| c == b':') {
        let mut j = i + p + 1;
        let start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > start && b.get(j) == Some(&b':') && b.get(j + 1) == Some(&b' ') {
            return true;
        }
        i = i + p + 1;
    }
    false
}

/// Does the file part of a file-line-error line look like a path?
fn looks_like_path(p: &str) -> bool {
    if p.is_empty() || p.starts_with(' ') || p.len() > 1024 {
        return false;
    }
    let b = p.as_bytes();
    p.starts_with("./")
        || p.starts_with("../")
        || p.starts_with('/')
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'/' || b[2] == b'\\'))
        || is_file_like(p)
}

/// Extracts the text of a `(pkg)   continuation` line if it belongs to a message from `name`.
fn continuation_text<'l>(line: &'l str, name: Option<&str>) -> Option<&'l str> {
    let c = CONT_RE.captures(line)?;
    let n = c.get(1)?.as_str();
    let pad = c.get(2).map_or(0, |m| m.len());
    let text = c.get(3).map_or("", |m| m.as_str());
    let name_ok = name.is_some_and(|x| x.eq_ignore_ascii_case(n))
        || matches!(n, "Font" | "LaTeX" | "LaTeX3")
        || (pad >= 2 && n.len() + pad >= 8);
    if name_ok {
        Some(text)
    } else {
        None
    }
}

fn parse_u32(s: &str) -> Option<u32> {
    s.parse::<u32>().ok().filter(|&n| n > 0)
}

/// Extracts the name of a missing file from an error message.
fn missing_file_from(msg: &str) -> Option<String> {
    if let Some(c) = MISSING_FILE_RE.captures(msg) {
        return Some(c[1].trim().to_string());
    }
    if let Some(c) = CANT_FIND_RE.captures(msg) {
        let n = c[1].trim();
        return Some(if n.contains('.') {
            n.to_string()
        } else {
            format!("{n}.tex")
        });
    }
    if let Some(c) = TFM_RE.captures(msg) {
        return Some(format!("{}.tfm", &c[1]));
    }
    None
}

/// Converts a path as printed in a log into a project-relative path when it lies inside the
/// project, else returns it normalized.
fn relativize(raw: &str, root: &str) -> String {
    let raw = raw.trim().trim_matches('"');
    let norm = pathutil::normalize(raw);
    if pathutil::is_absolute_str(&norm) {
        if let Some(rel) = pathutil::strip_root(&norm, root) {
            return rel.to_string();
        }
    }
    norm
}

// ---------------------------------------------------------------------------------------------
// LaTeX log parser
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct LatexParser {
    root: String,
    stack: Vec<String>,
    entries: Vec<LogEntry>,
    pending_runaway: Vec<String>,
    rerun: bool,
    undef_refs: bool,
    undef_cites: bool,
    no_bbl: bool,
    bbl_seen: bool,
    biblatex: bool,
    biblatex_bibtex: bool,
    biber_requested: bool,
    bibtex_requested: bool,
    fatal: bool,
}

/// Parses a LaTeX engine log. `project_root` is used to turn absolute paths into
/// project-relative ones.
pub fn parse_latex_log(log: &str, project_root: &Path) -> LogSummary {
    let lines = unwrap_lines(log);
    let mut p = LatexParser {
        root: pathutil::abs_dir(project_root),
        ..Default::default()
    };
    let mut i = 0;
    while i < lines.len() {
        let next = p.step(&lines, i);
        i = next.max(i + 1);
    }
    p.finish()
}

impl LatexParser {
    fn current_file(&self) -> Option<String> {
        self.stack.last().map(|f| relativize(f, &self.root))
    }

    /// Tracks `(file` and `)` on a regular log line.
    fn scan_parens(&mut self, line: &str) {
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut local_open = 0usize;
        while i < bytes.len() {
            match bytes[i] {
                b'(' => {
                    if let Some((name, end)) = file_token(line, i + 1) {
                        self.open_file(name);
                        i = end.max(i + 1);
                        continue;
                    }
                    local_open += 1;
                }
                b')' => {
                    if local_open > 0 {
                        local_open -= 1;
                    } else {
                        self.stack.pop();
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn open_file(&mut self, name: &str) {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with("biblatex.sty") {
            self.biblatex = true;
        } else if lower.ends_with("blx-bibtex.def") {
            self.biblatex_bibtex = true;
        } else if lower.ends_with(".bbl") {
            self.bbl_seen = true;
        }
        self.stack.push(name.to_string());
    }

    /// Processes the line at `i` (and possibly following lines). Returns the next line index.
    fn step(&mut self, lines: &[Cow<'_, str>], i: usize) -> usize {
        let line: &str = &lines[i];
        if line.is_empty() {
            return i + 1;
        }
        let first = line.as_bytes()[0];

        // --- errors ---------------------------------------------------------------------
        if first == b'!' {
            let rest = line[1..].trim();
            if rest.starts_with("==> Fatal error occurred") {
                self.fatal = true;
                return i + 1;
            }
            return self.parse_error(lines, i, None, None, rest);
        }
        if has_line_number_colon(line) {
            if let Some(c) = FLE_RE.captures(line) {
                let file = c.get(1).map_or("", |m| m.as_str());
                if looks_like_path(file) {
                    if let Some(n) = c.get(2).and_then(|m| parse_u32(m.as_str())) {
                        let msg = c.get(3).map_or("", |m| m.as_str());
                        if msg.trim_start().starts_with("==> Fatal error occurred") {
                            self.fatal = true;
                            return i + 1;
                        }
                        let file = file.to_string();
                        let msg = msg.to_string();
                        return self.parse_error(lines, i, Some(&file), Some(n), &msg);
                    }
                }
            }
        }
        if line.starts_with("Runaway ") && line.trim_end().ends_with('?') {
            let mut j = i;
            let mut block = Vec::new();
            while j < lines.len() && block.len() < 12 {
                let l: &str = &lines[j];
                if j > i && self.is_message_start(l) {
                    break;
                }
                block.push(l.to_string());
                j += 1;
            }
            self.pending_runaway = block;
            return j;
        }

        // --- overfull / underfull boxes ---------------------------------------------------
        if first == b'O' || first == b'U' {
            if let Some(c) = BOX_RE.captures(line) {
                return self.parse_box(lines, i, &c);
            }
        }

        // --- warnings ---------------------------------------------------------------------
        let has_warning = line.contains("arning");
        if let Some(c) = has_warning.then(|| PKG_WARN_RE.captures(line)).flatten() {
            let pkg = c[1].to_string();
            let msg = c.get(2).map_or("", |m| m.as_str()).to_string();
            return self.parse_warning(lines, i, Some(pkg), &msg);
        }
        if let Some(c) = has_warning.then(|| LATEX_WARN_RE.captures(line)).flatten() {
            let kind = &c[1];
            if kind == "pdfTeX" || kind == "XeTeX" || kind == "LuaTeX" {
                // fall through to the engine warning handling below
            } else {
                let msg = c.get(2).map_or("", |m| m.as_str()).to_string();
                let pkg = if kind == "Babel" {
                    Some("babel".to_string())
                } else {
                    None
                };
                let kind_name = if kind == "LaTeX Font" {
                    "Font"
                } else {
                    "LaTeX"
                };
                return self.parse_warning_named(lines, i, pkg, kind_name, &msg);
            }
        }

        // --- info blocks (skipped, but inspected for biblatex) -----------------------------
        if let Some(c) = line
            .contains(" Info: ")
            .then(|| INFO_RE.captures(line))
            .flatten()
        {
            let pkg = c.get(1).map(|m| m.as_str().to_string());
            if pkg.as_deref() == Some("biblatex") {
                self.biblatex = true;
                if line.contains("backend=bibtex") || line.contains("bibtex backend") {
                    self.biblatex_bibtex = true;
                }
            }
            let mut j = i + 1;
            while j < lines.len() {
                if continuation_text(&lines[j], pkg.as_deref().or(Some("Font"))).is_some() {
                    j += 1;
                } else {
                    break;
                }
            }
            return j;
        }

        // --- engine warnings and misc -----------------------------------------------------
        const ENGINE_WARNINGS: [&str; 5] = [
            "pdfTeX warning",
            "XeTeX warning",
            "LuaTeX warning",
            "dvipdfmx:warning",
            "xdvipdfmx:warning",
        ];
        let engines: &[&str] = if has_warning { &ENGINE_WARNINGS } else { &[] };
        for &eng in engines {
            if let Some(pos) = line.find(eng) {
                if pos > 0 {
                    self.scan_parens(&line[..pos]);
                }
                let msg = clean_message(&line[pos..]);
                let mut e = LogEntry::new(LogLevel::Warning, msg);
                e.content = line[pos..].to_string();
                e.file = self.current_file();
                self.entries.push(e);
                return skip_context(lines, i + 1);
            }
        }
        if let Some(rest) = line.strip_prefix("Missing character: ") {
            let mut e = LogEntry::new(
                LogLevel::Warning,
                format!("Missing character: {}", rest.trim()),
            );
            e.content = line.to_string();
            e.file = self.current_file();
            self.entries.push(e);
            return i + 1;
        }
        if first == b'N' {
            if let Some(c) = NO_FILE_RE.captures(line) {
                let ext = c[2].to_ascii_lowercase();
                if ext == "bbl" {
                    self.no_bbl = true;
                    let mut e = LogEntry::new(LogLevel::Info, line.trim().to_string());
                    e.file = self.current_file();
                    self.entries.push(e);
                }
                return i + 1;
            }
            if line.starts_with("No pages of output.") {
                self.fatal = true;
                let mut e = LogEntry::new(LogLevel::Warning, "No pages of output.");
                e.content = line.to_string();
                self.entries.push(e);
                return i + 1;
            }
        }
        if (first == b'l' && CONTEXT_LINE_RE.is_match(line))
            || (first == b'<' && CONTEXT_LABEL_RE.is_match(line))
        {
            // A stray context pair (e.g. after an engine warning): skip it and its second line.
            let mut j = i + 1;
            if j < lines.len() && (lines[j].starts_with(' ') || lines[j].is_empty()) {
                j += 1;
            }
            return j;
        }
        if line.starts_with("File: ")
            || line.starts_with("Package: ")
            || line.starts_with("Document Class: ")
            || line.starts_with("Language: ")
            || line.starts_with("Dictionary: ")
            || (first == b'\\' && line.contains('='))
        {
            return i + 1;
        }
        self.scan_parens(line);
        i + 1
    }

    fn is_message_start(&self, l: &str) -> bool {
        if l.starts_with('!') || l.starts_with("Runaway ") {
            return true;
        }
        if l.starts_with("Overfull \\") || l.starts_with("Underfull \\") {
            return true;
        }
        if l.starts_with("LaTeX Warning:")
            || l.starts_with("LaTeX Font Warning:")
            || PKG_WARN_RE.is_match(l)
        {
            return true;
        }
        if has_line_number_colon(l) {
            if let Some(c) = FLE_RE.captures(l) {
                return looks_like_path(c.get(1).map_or("", |m| m.as_str()));
            }
        }
        false
    }

    /// Lines that are regular log output (file opens/closes, page shipouts) and therefore cannot
    /// be part of an error's help text.
    fn is_log_structure(l: &str) -> bool {
        if l.starts_with(')') {
            return true;
        }
        if let Some(rest) = l.strip_prefix('[') {
            return rest.starts_with(|c: char| c.is_ascii_digit());
        }
        if l.starts_with('(') {
            return file_token(l, 1).is_some();
        }
        false
    }

    fn parse_error(
        &mut self,
        lines: &[Cow<'_, str>],
        i: usize,
        file: Option<&str>,
        line_no: Option<u32>,
        msg: &str,
    ) -> usize {
        let n = lines.len();
        let mut content: Vec<String> = std::mem::take(&mut self.pending_runaway);
        content.push(lines[i].to_string());
        let package = ERR_PKG_RE.captures(msg).map(|c| c[1].to_string());
        let mut message = msg.to_string();
        let mut j = i + 1;
        // multi-line errors: "(pkg)   more text" or an indented \MessageBreak continuation
        while j < n {
            let l: &str = &lines[j];
            let t = continuation_text(l, package.as_deref()).or_else(|| {
                (l.starts_with("    ")
                    && !l.trim().is_empty()
                    && !l.trim_start().starts_with("..."))
                .then(|| l.trim())
            });
            match t {
                Some(t) => {
                    message.push(' ');
                    message.push_str(t);
                    content.push(l.to_string());
                    j += 1;
                }
                None => break,
            }
        }
        // context lines up to and including "l.<n> ..." (or "<*> ...")
        let mut ctx_line = None;
        let limit = (j + 60).min(n);
        while j < limit {
            let l: &str = &lines[j];
            let is_bottom = if let Some(c) = CONTEXT_LINE_RE.captures(l) {
                ctx_line = parse_u32(&c[1]);
                true
            } else {
                l.starts_with("<*>")
            };
            if is_bottom {
                content.push(l.to_string());
                j += 1;
                // second line of the context pair (text after the error point)
                if j < n && (lines[j].is_empty() || lines[j].starts_with(' ')) {
                    content.push(lines[j].to_string());
                    j += 1;
                }
                // help text until an empty line
                let mut k = 0;
                while j < n && k < 25 {
                    let h: &str = &lines[j];
                    if h.trim().is_empty() || self.is_message_start(h) || Self::is_log_structure(h)
                    {
                        break;
                    }
                    content.push(h.to_string());
                    j += 1;
                    k += 1;
                }
                break;
            }
            if self.is_message_start(l) || Self::is_log_structure(l) {
                break;
            }
            content.push(l.to_string());
            j += 1;
            // The line after a context label ("<write> ...", "<argument> ...") is the second line
            // of the pair (or a continuation when the token list contains newlines); it may look
            // like a message but belongs to this error.
            if CONTEXT_LABEL_RE.is_match(l) && j < limit && !CONTEXT_LINE_RE.is_match(&lines[j]) {
                content.push(lines[j].to_string());
                j += 1;
            }
        }
        // drop trailing blank lines from content
        while content.last().is_some_and(|l| l.trim().is_empty()) {
            content.pop();
        }

        let message = clean_message(&message);
        if message.contains("Emergency stop") || message.starts_with("TeX capacity exceeded") {
            self.fatal = true;
        }
        if message.contains("I can't write on file") {
            self.fatal = true;
        }
        let file = match file {
            Some(f) => Some(relativize(f, &self.root)),
            None => self.current_file(),
        };
        let mut e = LogEntry::new(LogLevel::Error, message.clone());
        e.missing_file = missing_file_from(&message);
        e.content = content.join("\n");
        e.file = file;
        e.line = line_no.or(ctx_line);
        e.package = package;
        self.check_flags(&e);
        self.entries.push(e);
        j
    }

    fn parse_warning(
        &mut self,
        lines: &[Cow<'_, str>],
        i: usize,
        pkg: Option<String>,
        msg: &str,
    ) -> usize {
        let name = pkg.clone();
        self.parse_warning_inner(lines, i, pkg, name.as_deref(), msg)
    }

    fn parse_warning_named(
        &mut self,
        lines: &[Cow<'_, str>],
        i: usize,
        pkg: Option<String>,
        kind: &str,
        msg: &str,
    ) -> usize {
        let name = pkg.clone().unwrap_or_else(|| kind.to_string());
        self.parse_warning_inner(lines, i, pkg, Some(&name), msg)
    }

    fn parse_warning_inner(
        &mut self,
        lines: &[Cow<'_, str>],
        i: usize,
        pkg: Option<String>,
        cont_name: Option<&str>,
        msg: &str,
    ) -> usize {
        let n = lines.len();
        let mut content = vec![lines[i].to_string()];
        let mut message = msg.to_string();
        let mut j = i + 1;
        while j < n && content.len() < 40 {
            let l: &str = &lines[j];
            if let Some(t) = continuation_text(l, cont_name) {
                message.push(' ');
                message.push_str(t);
            } else if l.starts_with("        ")
                && !l.trim().is_empty()
                && !self.is_message_start(l.trim_start())
            {
                message.push(' ');
                message.push_str(l.trim());
            } else {
                break;
            }
            content.push(l.to_string());
            j += 1;
        }
        let message = clean_message(&message);
        let line = INPUT_LINE_RE
            .captures(&message)
            .and_then(|c| parse_u32(&c[1]))
            .or_else(|| {
                AT_LINES_RE
                    .captures(&message)
                    .and_then(|c| parse_u32(&c[1]))
            });
        let mut e = LogEntry::new(LogLevel::Warning, message);
        e.content = content.join("\n");
        e.file = self.current_file();
        e.line = line;
        e.package = pkg;
        self.check_flags(&e);
        self.entries.push(e);
        j
    }

    fn parse_box(&mut self, lines: &[Cow<'_, str>], i: usize, c: &regex::Captures<'_>) -> usize {
        let n = lines.len();
        let line_no = [1, 3, 5]
            .iter()
            .find_map(|&g| c.get(g).and_then(|m| parse_u32(m.as_str())));
        let message = c.get(0).map_or("", |m| m.as_str()).to_string();
        let mut content = vec![lines[i].to_string()];
        let mut j = i + 1;
        // box display lines up to the empty line that ends the diagnostic
        while j < n && content.len() < 40 {
            let l: &str = &lines[j];
            if l.trim().is_empty() || self.is_message_start(l) {
                break;
            }
            content.push(l.to_string());
            j += 1;
        }
        let mut e = LogEntry::new(LogLevel::Typesetting, clean_message(&message));
        e.content = content.join("\n");
        e.file = self.current_file();
        e.line = line_no;
        self.entries.push(e);
        j
    }

    /// Updates summary flags from an entry's message.
    fn check_flags(&mut self, e: &LogEntry) {
        let m = e.message.as_str();
        let pkg = e.package.as_deref().unwrap_or("");
        if UNDEF_REF_RE.is_match(m) || m.contains("There were undefined references") {
            self.undef_refs = true;
        }
        if UNDEF_CITE_RE.is_match(m)
            || m.contains("There were undefined citations")
            || (pkg == "biblatex" && m.contains("could not be found"))
        {
            self.undef_cites = true;
        }
        let rerun = m.contains("Rerun to get")
            || m.contains("Label(s) may have changed")
            || m.contains("Please rerun LaTeX")
            || m.contains("Table widths have changed")
            || m.contains("Temporary extra page added")
            || (m.contains("Rerun LaTeX") && !m.contains("afterwards"))
            || (m.contains("may have changed") && m.contains("Rerun"))
            || (pkg == "rerunfilecheck" && m.contains("has changed"));
        if rerun && e.level == LogLevel::Warning {
            self.rerun = true;
        }
        if m.contains("(re)run Biber") || m.contains("rerun Biber") || m.contains("run Biber on") {
            self.biber_requested = true;
            self.biblatex = true;
        }
        if m.contains("(re)run BibTeX") || m.contains("rerun BibTeX") || m.contains("run BibTeX on")
        {
            self.bibtex_requested = true;
            if pkg == "biblatex" {
                self.biblatex = true;
                self.biblatex_bibtex = true;
            }
        }
        if pkg == "biblatex" {
            self.biblatex = true;
        }
    }

    fn finish(mut self) -> LogSummary {
        if self.fatal && !self.entries.iter().any(|e| e.level == LogLevel::Error) {
            let mut e = LogEntry::new(
                LogLevel::Error,
                "Fatal error occurred, no output PDF file produced!",
            );
            e.content = e.message.clone();
            self.entries.push(e);
        }
        // de-duplicate
        let mut seen: HashSet<(LogLevel, Option<String>, Option<u32>, String)> = HashSet::new();
        let mut entries = Vec::with_capacity(self.entries.len());
        for mut e in self.entries {
            if seen.insert((e.level, e.file.clone(), e.line, e.message.clone())) {
                e.hint = hint_for(&e);
                entries.push(e);
            }
        }
        let count = |l: LogLevel| entries.iter().filter(|e| e.level == l).count();
        let errors = count(LogLevel::Error);
        let warnings = count(LogLevel::Warning);
        let typesetting = count(LogLevel::Typesetting);
        let biblatex = self.biblatex;
        LogSummary {
            errors,
            warnings,
            typesetting,
            rerun_needed: self.rerun,
            undefined_references: self.undef_refs,
            undefined_citations: self.undef_cites,
            missing_bbl: self.no_bbl || self.biber_requested || self.bibtex_requested,
            wants_biber: self.biber_requested || (biblatex && !self.biblatex_bibtex),
            wants_bibtex: (self.bibtex_requested && !self.biber_requested)
                || (biblatex && self.biblatex_bibtex)
                || (!biblatex && (self.no_bbl || self.bbl_seen)),
            fatal: self.fatal,
            entries,
        }
    }
}

/// Skips a TeX context block (`<label> ...` / `l.<n> ...` pairs) starting at `j`.
fn skip_context(lines: &[Cow<'_, str>], mut j: usize) -> usize {
    let n = lines.len();
    let mut k = 0;
    while j < n && k < 20 {
        let l: &str = &lines[j];
        if CONTEXT_LINE_RE.is_match(l) {
            j += 1;
            if j < n && (lines[j].starts_with(' ') || lines[j].is_empty()) {
                j += 1;
            }
            return j;
        }
        if CONTEXT_LABEL_RE.is_match(l) || (l.starts_with(' ') && k > 0) {
            j += 1;
            k += 1;
            continue;
        }
        break;
    }
    j
}

// ---------------------------------------------------------------------------------------------
// BibTeX / biber
// ---------------------------------------------------------------------------------------------

/// Parses a BibTeX or biber `.blg` log (the format is detected automatically).
pub fn parse_bibtex_log(blg: &str, project_root: &Path) -> Vec<LogEntry> {
    let root = pathutil::abs_dir(project_root);
    let is_biber = blg.contains("This is Biber")
        || blg
            .lines()
            .take(20)
            .any(|l| BIBER_RE.is_match(l.trim_end_matches('\r')));
    let mut entries = if is_biber {
        parse_biber(blg, &root)
    } else {
        parse_bibtex(blg, &root)
    };
    let mut seen = HashSet::new();
    entries.retain(|e| seen.insert((e.level, e.file.clone(), e.line, e.message.clone())));
    for e in entries.iter_mut() {
        e.hint = hint_for(e);
    }
    entries
}

fn bib_entry(level: LogLevel, message: &str, source: &str) -> LogEntry {
    let mut e = LogEntry::new(level, clean_message(message));
    e.source = source.to_string();
    e
}

fn parse_bibtex(blg: &str, root: &str) -> Vec<LogEntry> {
    let lines: Vec<&str> = blg.lines().map(|l| l.trim_end_matches('\r')).collect();
    let n = lines.len();
    let mut out = Vec::new();
    let mut i = 0;
    // attaches " : context" and "I'm skipping ..." lines that follow an error
    let take_context = |mut j: usize, content: &mut Vec<String>| -> usize {
        while j < n {
            let l = lines[j];
            if l.starts_with(" : ")
                || l == " :"
                || l.starts_with("I'm skipping whatever remains")
                || l.starts_with("(Error may have been")
            {
                content.push(l.to_string());
                j += 1;
            } else {
                break;
            }
        }
        j
    };
    while i < n {
        let l = lines[i];
        if let Some(rest) = l.strip_prefix("Warning--") {
            let mut e = bib_entry(LogLevel::Warning, rest, "bibtex");
            let mut content = vec![l.to_string()];
            let mut j = i + 1;
            if j < n {
                if let Some(c) = BIBTEX_LOC_RE.captures(lines[j]) {
                    if c[1].trim().is_empty() {
                        e.line = parse_u32(&c[2]);
                        e.file = Some(relativize(&c[3], root));
                        content.push(lines[j].to_string());
                        j += 1;
                    }
                }
            }
            e.content = content.join("\n");
            out.push(e);
            i = j;
            continue;
        }
        if let Some(c) = BIBTEX_LOC_RE.captures(l) {
            let msg = c[1].trim();
            if !msg.is_empty() && !l.starts_with("--line") {
                let mut e = bib_entry(LogLevel::Error, msg, "bibtex");
                e.line = parse_u32(&c[2]);
                e.file = Some(relativize(&c[3], root));
                let mut content = vec![l.to_string()];
                i = take_context(i + 1, &mut content);
                e.content = content.join("\n");
                e.missing_file = BIBTEX_COULDNT_OPEN_RE
                    .captures(msg)
                    .map(|c| c[1].to_string());
                out.push(e);
                continue;
            }
        }
        if let Some(c) = BIBTEX_WHILE_RE.captures(l) {
            let mut e = bib_entry(LogLevel::Error, c[1].trim(), "bibtex");
            e.file = Some(relativize(&c[2], root));
            e.content = l.to_string();
            out.push(e);
            i += 1;
            continue;
        }
        let is_error = l.starts_with("I couldn't open")
            || l.starts_with("I found no")
            || l.starts_with("Sorry---you've exceeded")
            || l.starts_with("Illegal, ")
            || l.starts_with("I was expecting")
            || l.starts_with("Too many commas")
            || l.starts_with("You're missing ")
            || l.starts_with("Unbalanced braces")
            || l.starts_with("Aborted at line");
        if is_error {
            let mut e = bib_entry(LogLevel::Error, l, "bibtex");
            let mut content = vec![l.to_string()];
            let mut j = i + 1;
            if j < n {
                if let Some(c) = BIBTEX_LOC_RE.captures(lines[j]) {
                    if c[1].trim().is_empty() {
                        e.line = parse_u32(&c[2]);
                        e.file = Some(relativize(&c[3], root));
                        content.push(lines[j].to_string());
                        j += 1;
                    }
                }
            }
            j = take_context(j, &mut content);
            e.content = content.join("\n");
            e.missing_file = BIBTEX_COULDNT_OPEN_RE.captures(l).map(|c| c[1].to_string());
            out.push(e);
            i = j;
            continue;
        }
        i += 1;
    }
    out
}

/// Maps biber's temporary UTF-8 copy name (`refs.bib_1234.utf8`) back to the original file name.
fn biber_original_file(path: &str) -> String {
    let norm = path.replace('\\', "/");
    let base = norm.rsplit('/').next().unwrap_or(&norm).to_string();
    static TMP_RE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^(.*\.bib)_\d+\.utf8$").expect("valid regex"));
    if let Some(c) = TMP_RE.captures(&base) {
        return c[1].to_string();
    }
    base
}

fn parse_biber(blg: &str, root: &str) -> Vec<LogEntry> {
    let mut out: Vec<LogEntry> = Vec::new();
    let mut last_was_entry = false;
    let mut current_source: Option<String> = None;
    for raw in blg.lines() {
        let l = raw.trim_end_matches('\r');
        let Some(c) = BIBER_RE.captures(l) else {
            // continuation of a multi-line biber message
            if last_was_entry && !l.trim().is_empty() {
                if let Some(e) = out.last_mut() {
                    if e.content.len() < 4000 {
                        e.content.push('\n');
                        e.content.push_str(l);
                    }
                }
            }
            continue;
        };
        let level = match &c[1] {
            "WARN" => LogLevel::Warning,
            "ERROR" | "FATAL" => LogLevel::Error,
            _ => {
                if let Some(src) = BIBER_SOURCE_RE.captures(&c[2]) {
                    current_source = Some(relativize(&src[1], root));
                }
                last_was_entry = false;
                continue;
            }
        };
        let msg = c[2].trim();
        let mut e = bib_entry(level, msg, "biber");
        e.content = l.to_string();
        if let Some(s) = BIBER_SUBSYS_RE.captures(msg) {
            // biber parses a temporary UTF-8 copy of the .bib; map it back to the data source
            let tmp = &s[1];
            let is_temp = tmp.contains("biber_tmp") || tmp.ends_with(".utf8");
            let file = match (&current_source, is_temp) {
                (Some(src), true) => src.clone(),
                _ => relativize(&biber_original_file(tmp), root),
            };
            e.message = clean_message(&format!(
                "BibTeX subsystem: {}, line {}, {}",
                file, &s[2], &s[3]
            ));
            e.file = Some(file);
            e.line = parse_u32(&s[2]);
        } else {
            if let Some(f) = BIBER_FILE_RE.captures(msg) {
                let f = &f[1];
                let is_temp = f.contains("biber_tmp") || f.ends_with(".utf8");
                e.file = Some(if is_temp {
                    biber_original_file(f)
                } else {
                    relativize(f, root)
                });
            }
            e.line = BIBER_LINE_RE.captures(msg).and_then(|m| parse_u32(&m[1]));
        }
        if let Some(m) = BIBER_CANNOT_FIND_RE.captures(msg) {
            let f = m[1].to_string();
            if !f.ends_with(".bcf") {
                e.missing_file = Some(f);
            }
        }
        out.push(e);
        last_was_entry = true;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root() -> PathBuf {
        PathBuf::from(if cfg!(windows) { "D:/proj" } else { "/proj" })
    }

    #[test]
    fn file_like_tokens() {
        assert!(is_file_like("./main.tex"));
        assert!(is_file_like(
            "D:/texlive/texmf-dist/tex/latex/base/article.cls"
        ));
        assert!(is_file_like("main.aux"));
        assert!(!is_file_like("see"));
        assert!(!is_file_like("e.g."));
        assert!(!is_file_like("v1.2"));
        assert!(!is_file_like("Font"));
        assert!(!is_file_like("DPC,SPQR"));
    }

    #[test]
    fn simple_file_stack_and_fle_error() {
        let log = "This is pdfTeX, Version 3.141592653-2.6-1.40.26 (TeX Live 2024) (preloaded format=pdflatex)\n\
(./main.tex\nLaTeX2e <2024-11-01>\n(D:/texlive/texmf-dist/tex/latex/base/article.cls\nDocument Class: article 2024/06/29 v1.4n Standard LaTeX document class\n)\n\
(./chapters/c1.tex\n./chapters/c1.tex:3: Undefined control sequence.\nl.3 Hello \\foo\n               bar\nThe control sequence at the end of the top line\nof your error message was never \\def'ed.\n\n)\n\
LaTeX Warning: Reference `fig:x' on page 1 undefined on input line 7.\n\n)\n";
        let s = parse_latex_log(log, &root());
        assert_eq!(s.errors, 1);
        let e = &s.entries[0];
        assert_eq!(e.file.as_deref(), Some("chapters/c1.tex"));
        assert_eq!(e.line, Some(3));
        assert!(e.content.contains("l.3 Hello \\foo"));
        let w = s
            .entries
            .iter()
            .find(|e| e.level == LogLevel::Warning)
            .expect("warning");
        assert_eq!(w.file.as_deref(), Some("main.tex"));
        assert_eq!(w.line, Some(7));
        assert!(s.undefined_references);
    }

    #[test]
    fn fle_error_after_79_char_info_line_is_not_swallowed_and_quoted_prose_not_file() {
        let info_79 = format!("Package foo Info: {}", "a".repeat(61));
        assert_eq!(info_79.len(), 79);
        let log = format!(
            "(./main.tex\n\
            (\"not a file path at all\"\n\
            {info_79}\n\
            ./main.tex:12: Undefined control sequence.\n\
            l.12 \\bogus\n\
            \n)\n"
        );
        let s = parse_latex_log(&log, &root());
        assert_eq!(s.errors, 1, "{:?}", s.entries);
        assert_eq!(s.entries[0].file.as_deref(), Some("main.tex"));
        assert_eq!(s.entries[0].line, Some(12));
    }
}
