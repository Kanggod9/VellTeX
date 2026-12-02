//! LaTeX-aware prose extraction plus the text-mode structural/style checks.
//!
//! A single linear scan over the document body produces:
//!
//! * [`Chunk`]s: independent units of prose (paragraphs, section titles, footnotes, captions,
//!   table cells, ...) where every character carries the source byte range it came from, so
//!   that spelling/grammar results map back exactly;
//! * diagnostics for rules that need to know whether a character is in text mode
//!   (`&`, `_`, `"`, `...`, `$$`, unclosed math, `\label` placement, ...).
//!
//! Commands, comments, math, verbatim-like environments and non-prose arguments are removed.
//! Inline/display math becomes a neutral placeholder word (`x`) so sentences stay grammatical.

use std::collections::HashMap;

use crate::latex::{self, Arg, Class, CmdSpec, EnvKind, MATH_PLACEHOLDER};
use crate::rules;
use crate::{RawDiag, Severity};

/// Upper bound (bytes) when searching for the end of a skipped argument, so that unbalanced
/// input cannot make the scan quadratic.
const MAX_ARG_LEN: usize = 100_000;
/// Upper bound (bytes) for optional `[...]` arguments.
const MAX_OPT_LEN: usize = 4_000;

/// A unit of extracted prose.
#[derive(Debug, Clone, Default)]
pub(crate) struct Chunk {
    /// The prose text handed to the spelling/grammar checker.
    pub text: String,
    /// For every `char` of `text`: the source byte range `[from, to)` it stands for.
    pub map: Vec<(u32, u32)>,
    /// Sorted char indices of placeholder characters (standing in for math, code,
    /// references, ...). Grammar results touching them are unreliable.
    pub placeholders: Vec<u32>,
}

impl Chunk {
    /// Maps a char range `[start, end)` of `text` to a source byte range.
    pub(crate) fn source_range(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        if start >= end || end > self.map.len() {
            return None;
        }
        let from = self.map[start].0 as usize;
        let to = self.map[end - 1].1 as usize;
        Some((from, to.max(from)))
    }

    /// Whether any placeholder char lies in `[start, end)`.
    pub(crate) fn has_placeholder(&self, start: usize, end: usize) -> bool {
        let i = self.placeholders.partition_point(|&p| (p as usize) < start);
        self.placeholders
            .get(i)
            .is_some_and(|&p| (p as usize) < end)
    }
}

/// Result of [`extract`].
#[derive(Debug, Default)]
pub(crate) struct Extraction {
    pub chunks: Vec<Chunk>,
    pub diags: Vec<RawDiag>,
}

/// Extracts prose chunks (if `want_prose`) and text-mode diagnostics (if `want_diags`).
pub(crate) fn extract(src: &str, want_prose: bool, want_diags: bool) -> Extraction {
    let (start, end) = body_range(src);
    let mut sc = Scanner::new(src, start, end, want_prose, want_diags);
    sc.run();
    sc.finish()
}

/// The part of the file that is typeset: after `\begin{document}` up to `\end{document}`, or
/// the whole file when there is no (uncommented) `\begin{document}`.
pub(crate) fn body_range(src: &str) -> (usize, usize) {
    const BEGIN: &str = "\\begin{document}";
    const END: &str = "\\end{document}";
    let start = find_uncommented(src, BEGIN, 0)
        .map(|i| i + BEGIN.len())
        .unwrap_or(0);
    let end = find_uncommented(src, END, start).unwrap_or(src.len());
    (start, end)
}

/// Finds the first occurrence of `pat` at or after `from` that is not inside a `%` comment.
pub(crate) fn find_uncommented(src: &str, pat: &str, from: usize) -> Option<usize> {
    let hay = src.get(from..)?;
    hay.match_indices(pat)
        .map(|(i, _)| from + i)
        .find(|&i| !is_commented(src, i))
}

/// Is byte position `idx` inside a comment (an unescaped `%` earlier on the same line)?
pub(crate) fn is_commented(src: &str, idx: usize) -> bool {
    let b = src.as_bytes();
    let idx = idx.min(b.len());
    let line_start = b[..idx]
        .iter()
        .rposition(|&c| c == b'\n')
        .map(|i| i + 1)
        .unwrap_or(0);
    let mut i = line_start;
    while i < idx {
        match b[i] {
            b'\\' => i += 2,
            b'%' => return true,
            _ => i += 1,
        }
    }
    false
}

/// 1-based line number of a byte offset.
pub(crate) fn line_of(src: &str, idx: usize) -> usize {
    let idx = idx.min(src.len());
    src.as_bytes()[..idx]
        .iter()
        .filter(|&&c| c == b'\n')
        .count()
        + 1
}

/// Finds the `}` matching the `{` at `open` (comment and escape aware). Gives up after
/// `limit` bytes or at the end of `b[..end]`.
pub(crate) fn find_group_end(b: &[u8], open: usize, end: usize, limit: usize) -> Option<usize> {
    let end = end.min(b.len()).min(open.saturating_add(limit));
    let mut depth = 0usize;
    let mut i = open;
    while i < end {
        match b[i] {
            b'\\' => i += 2,
            b'%' => {
                while i < end && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// Accumulates one chunk; whitespace is collapsed to single spaces.
#[derive(Default)]
struct Builder {
    text: String,
    map: Vec<(u32, u32)>,
    placeholders: Vec<u32>,
    pending_space: Option<(u32, u32)>,
}

impl Builder {
    fn push(&mut self, c: char, from: usize, to: usize) {
        if let Some(sp) = self.pending_space.take() {
            if !self.text.is_empty() {
                self.text.push(' ');
                self.map.push(sp);
            }
        }
        self.text.push(c);
        self.map.push((from as u32, to as u32));
    }

    fn push_placeholder(&mut self, c: char, from: usize, to: usize) {
        self.push(c, from, to);
        self.placeholders.push((self.map.len() - 1) as u32);
    }

    fn space(&mut self, from: usize, to: usize) {
        match &mut self.pending_space {
            Some((_, b)) => *b = to as u32,
            None => self.pending_space = Some((from as u32, to as u32)),
        }
    }

    fn take(&mut self) -> Option<Chunk> {
        self.pending_space = None;
        if self.text.chars().all(|c| !c.is_alphabetic()) {
            self.text.clear();
            self.map.clear();
            self.placeholders.clear();
            return None;
        }
        Some(Chunk {
            text: std::mem::take(&mut self.text),
            map: std::mem::take(&mut self.map),
            placeholders: std::mem::take(&mut self.placeholders),
        })
    }
}

/// An open environment.
struct EnvFrame {
    name: String,
    align: bool,
    known_text: bool,
    float: bool,
    caption_seen: bool,
    pending_label: Option<(usize, usize)>,
}

/// What closes a math region.
#[derive(Clone, Copy)]
enum Closer<'n> {
    Dollar,
    DoubleDollar,
    Paren,
    Bracket,
    Env(&'n str),
}

struct Scanner<'a> {
    src: &'a str,
    b: &'a [u8],
    pos: usize,
    body_start: usize,
    end: usize,
    want_prose: bool,
    want_diags: bool,
    /// Stack of chunk builders; `builders[0]` is the running text, the others are open
    /// separate-prose arguments (footnotes, captions, titles, ...).
    builders: Vec<Builder>,
    /// Brace depth at which `builders[i + 1]` is closed.
    frames: Vec<usize>,
    depth: usize,
    chunks: Vec<Chunk>,
    envs: Vec<EnvFrame>,
    diags: Vec<RawDiag>,
    labels: HashMap<String, usize>,
    /// A `\\` with only whitespace after it so far (for the end-of-paragraph check).
    pending_linebreak: Option<(usize, usize)>,
    /// Position of the closing `"` already covered by a straight-quote diagnostic.
    quote_close: Option<usize>,
    /// `_`/`^` before this position are already covered by a diagnostic.
    script_covered_until: usize,
}

impl<'a> Scanner<'a> {
    fn new(src: &'a str, start: usize, end: usize, want_prose: bool, want_diags: bool) -> Self {
        Self {
            src,
            b: src.as_bytes(),
            pos: start,
            body_start: start,
            end,
            want_prose,
            want_diags,
            builders: vec![Builder::default()],
            frames: Vec::new(),
            depth: 0,
            chunks: Vec::new(),
            envs: Vec::new(),
            diags: Vec::new(),
            labels: HashMap::new(),
            pending_linebreak: None,
            quote_close: None,
            script_covered_until: 0,
        }
    }

    fn finish(mut self) -> Extraction {
        while let Some(mut b) = self.builders.pop() {
            if let Some(c) = b.take() {
                self.chunks.push(c);
            }
        }
        Extraction {
            chunks: self.chunks,
            diags: self.diags,
        }
    }

    // ----------------------------------------------------------------------------------------
    // small helpers

    fn peek(&self, at: usize) -> Option<u8> {
        if at < self.end {
            Some(self.b[at])
        } else {
            None
        }
    }

    fn char_at(&self, at: usize) -> Option<char> {
        if at >= self.end {
            return None;
        }
        self.src.get(at..).and_then(|s| s.chars().next())
    }

    fn diag(&mut self, d: RawDiag) {
        if self.want_diags {
            self.diags.push(d);
        }
    }

    fn top(&mut self) -> &mut Builder {
        if self.builders.is_empty() {
            self.builders.push(Builder::default());
        }
        let last = self.builders.len() - 1;
        &mut self.builders[last]
    }

    fn emit(&mut self, c: char, from: usize, to: usize) {
        if !c.is_whitespace() {
            self.pending_linebreak = None;
        }
        if self.want_prose {
            self.top().push(c, from, to);
        }
    }

    fn emit_str(&mut self, s: &str, from: usize, to: usize) {
        for c in s.chars() {
            if c == ' ' {
                self.space(from, to);
            } else {
                self.emit(c, from, to);
            }
        }
    }

    /// Emits placeholder text standing for the source range `[from, to)`.
    fn emit_placeholder(&mut self, s: &str, from: usize, to: usize) {
        self.pending_linebreak = None;
        if !self.want_prose {
            return;
        }
        for c in s.chars() {
            if c == ' ' {
                self.space(from, to);
            } else {
                self.top().push_placeholder(c, from, to);
            }
        }
    }

    fn space(&mut self, from: usize, to: usize) {
        if self.want_prose {
            self.top().space(from, to);
        }
    }

    /// Ends the current prose unit.
    fn flush(&mut self) {
        self.pending_linebreak = None;
        if !self.want_prose {
            return;
        }
        if let Some(c) = self.top().take() {
            self.chunks.push(c);
        }
    }

    fn paragraph_break(&mut self) {
        if let Some((a, b)) = self.pending_linebreak.take() {
            self.diag(
                RawDiag::new(
                    a,
                    b,
                    Severity::Warning,
                    "style",
                    rules::LINEBREAK_END_OF_PARAGRAPH,
                    "`\\\\` at the end of a paragraph has no line to end (causes an \"Underfull \\hbox\" warning); remove it",
                )
                .with_suggestions([""]),
            );
        }
        self.flush();
    }

    fn skip_spaces(&self, mut p: usize) -> usize {
        while p < self.end && matches!(self.b[p], b' ' | b'\t' | b'\r') {
            p += 1;
        }
        p
    }

    /// Skips spaces and at most one newline (not a paragraph break).
    fn skip_arg_space(&self, p: usize) -> usize {
        let p = self.skip_spaces(p);
        if self.peek(p) == Some(b'\n') {
            let q = self.skip_spaces(p + 1);
            if self.peek(q) == Some(b'\n') {
                return p;
            }
            return q;
        }
        p
    }

    fn in_alignment(&self) -> bool {
        self.envs.iter().any(|e| e.align)
    }

    /// Whether text-mode errors should be reported here: only when the innermost environment
    /// is a well-known text environment (custom environments may switch modes).
    fn text_mode_checks(&self) -> bool {
        self.want_diags && self.envs.last().is_none_or(|e| e.known_text)
    }

    // ----------------------------------------------------------------------------------------
    // main loop

    fn run(&mut self) {
        while self.pos < self.end {
            let start = self.pos;
            match self.b[start] {
                b'%' => self.comment(),
                b'\\' => self.command(),
                b'$' => self.dollar(),
                b'{' => {
                    self.depth += 1;
                    self.pos += 1;
                }
                b'}' => self.close_brace(),
                b'~' => {
                    self.space(start, start + 1);
                    self.pos += 1;
                }
                b'&' => self.ampersand(),
                b'_' | b'^' => self.script(),
                b'"' => self.straight_quote(),
                b'.' if self.src[start..self.end].starts_with("...") => self.ellipsis(),
                b'-' => {
                    let n = self.b[start..self.end]
                        .iter()
                        .take(3)
                        .take_while(|&&c| c == b'-')
                        .count();
                    let c = match n {
                        3 => '—',
                        2 => '–',
                        _ => '-',
                    };
                    self.emit(c, start, start + n);
                    self.pos += n;
                }
                b'`' | b'\'' => {
                    let q = self.b[start];
                    if self.peek(start + 1) == Some(q) {
                        self.emit('"', start, start + 2);
                        self.pos += 2;
                    } else {
                        self.emit('\'', start, start + 1);
                        self.pos += 1;
                    }
                }
                b'\n' => self.newline(),
                b' ' | b'\t' | b'\r' => {
                    self.space(start, start + 1);
                    self.pos += 1;
                }
                _ => match self.char_at(start) {
                    Some(c) => {
                        let len = c.len_utf8();
                        self.emit(c, start, start + len);
                        self.pos += len;
                    }
                    None => self.pos += 1,
                },
            }
        }
    }

    fn comment(&mut self) {
        let nl = self.b[self.pos..self.end].iter().position(|&c| c == b'\n');
        match nl {
            None => self.pos = self.end,
            Some(i) => {
                // TeX eats the newline and the next line's leading spaces.
                self.pos = self.skip_spaces(self.pos + i + 1);
                if self.peek(self.pos) == Some(b'\n') {
                    self.pos += 1;
                    self.paragraph_break();
                }
            }
        }
    }

    fn newline(&mut self) {
        let start = self.pos;
        self.pos += 1;
        let p = self.skip_spaces(self.pos);
        if self.peek(p) == Some(b'\n') {
            self.pos = p + 1;
            self.paragraph_break();
        } else {
            self.space(start, start + 1);
        }
    }

    fn close_brace(&mut self) {
        self.pos += 1;
        if self.frames.last() == Some(&self.depth) {
            self.frames.pop();
            if self.builders.len() > 1 {
                if let Some(mut b) = self.builders.pop() {
                    if let Some(c) = b.take() {
                        if self.want_prose {
                            self.chunks.push(c);
                        }
                    }
                }
            }
        }
        self.depth = self.depth.saturating_sub(1);
    }

    /// Opens a separate prose unit for the `{...}` argument at the current position.
    fn open_separate(&mut self) {
        let p = self.skip_arg_space(self.pos);
        if self.peek(p) == Some(b'{') {
            self.pos = p + 1;
            self.depth += 1;
            self.frames.push(self.depth);
            self.builders.push(Builder::default());
        }
    }

    /// Skips an optional `[...]` argument if present. Returns whether one was skipped.
    fn skip_opt(&mut self) -> bool {
        let p = self.skip_spaces(self.pos);
        if self.peek(p) != Some(b'[') {
            return false;
        }
        let limit = self.end.min(p + MAX_OPT_LEN);
        let mut depth = 0usize;
        let mut i = p;
        while i < limit {
            match self.b[i] {
                b'\\' => i += 2,
                b'{' => match find_group_end(self.b, i, self.end, MAX_OPT_LEN) {
                    Some(e) => i = e + 1,
                    None => return false,
                },
                b'[' => {
                    depth += 1;
                    i += 1;
                }
                b']' => {
                    depth = depth.saturating_sub(1);
                    i += 1;
                    if depth == 0 {
                        self.pos = i;
                        return true;
                    }
                }
                b'\n' if self.peek(self.skip_spaces(i + 1)) == Some(b'\n') => return false,
                _ => i += 1,
            }
        }
        false
    }

    /// Skips a mandatory argument. Returns the content range for a braced argument.
    fn skip_req(&mut self) -> Option<(usize, usize)> {
        let p = self.skip_arg_space(self.pos);
        match self.peek(p)? {
            b'{' => {
                let close = find_group_end(self.b, p, self.end, MAX_ARG_LEN)?;
                self.pos = close + 1;
                Some((p + 1, close))
            }
            b'\\' => {
                // A control sequence as the argument (`\newcommand\foo`).
                let mut q = p + 1;
                if q < self.end && self.b[q].is_ascii_alphabetic() {
                    while q < self.end && (self.b[q].is_ascii_alphabetic() || self.b[q] == b'@') {
                        q += 1;
                    }
                } else {
                    q += self.char_at(q).map_or(1, char::len_utf8);
                }
                self.pos = q.min(self.end);
                None
            }
            b'}' | b'%' | b'\n' | b'[' | b'$' => None,
            _ => {
                let len = self.char_at(p).map_or(1, char::len_utf8);
                self.pos = (p + len).min(self.end);
                None
            }
        }
    }

    // ----------------------------------------------------------------------------------------
    // commands

    fn command(&mut self) {
        let start = self.pos;
        let p = start + 1;
        let Some(c) = self.peek(p) else {
            self.pos = self.end;
            return;
        };
        if c.is_ascii_alphabetic() {
            let mut q = p;
            while q < self.end && self.b[q].is_ascii_alphabetic() {
                q += 1;
            }
            let src = self.src;
            let name = &src[p..q];
            self.pos = q;
            self.letter_command(start, name);
        } else {
            self.pos = p + self.char_at(p).map_or(1, char::len_utf8);
            self.symbol_command(start, c);
        }
    }

    fn symbol_command(&mut self, start: usize, c: u8) {
        match c {
            b'\\' => {
                if self.peek(self.pos) == Some(b'*') {
                    self.pos += 1;
                }
                if self.peek(self.pos) == Some(b'[') {
                    self.skip_opt();
                }
                if self.in_alignment() {
                    self.flush();
                } else {
                    self.space(start, self.pos);
                    self.pending_linebreak = Some((start, self.pos));
                }
            }
            b'%' | b'&' | b'$' | b'#' | b'_' | b'{' | b'}' => {
                self.emit(c as char, start, self.pos);
            }
            b' ' | b'\n' | b'\t' | b',' | b';' | b':' | b'>' => self.space(start, self.pos),
            b'(' => self.math(start, Closer::Paren),
            b'[' => self.math(start, Closer::Bracket),
            b')' | b']' => {
                let (open, close) = if c == b')' {
                    ("\\(", "\\)")
                } else {
                    ("\\[", "\\]")
                };
                self.diag(RawDiag::new(
                    start,
                    self.pos,
                    Severity::Error,
                    "syntax",
                    rules::UNMATCHED_MATH_CLOSE,
                    format!("`{close}` without a matching `{open}`"),
                ));
            }
            c if latex::is_symbol_accent(c) => {
                let src = self.src;
                let acc = &src[start + 1..self.pos];
                self.accent(start, acc);
            }
            _ => {}
        }
    }

    /// Parses the base of an accent macro and emits the composed character.
    fn accent(&mut self, start: usize, accent: &str) {
        let p = self.skip_spaces(self.pos);
        let (base, after) = match self.peek(p) {
            Some(b'{') => {
                let Some(close) = find_group_end(self.b, p, self.end, 64) else {
                    return;
                };
                let inner = self.src[p + 1..close].trim();
                let base = match inner {
                    "\\i" => Some('ı'),
                    "\\j" => Some('ȷ'),
                    s => {
                        let mut it = s.chars();
                        match (it.next(), it.next()) {
                            (Some(c), None) if c.is_alphabetic() => Some(c),
                            _ => None,
                        }
                    }
                };
                (base, close + 1)
            }
            Some(b'\\')
                if matches!(self.peek(p + 1), Some(b'i') | Some(b'j'))
                    && !self.peek(p + 2).is_some_and(|c| c.is_ascii_alphabetic()) =>
            {
                let base = if self.peek(p + 1) == Some(b'i') {
                    'ı'
                } else {
                    'ȷ'
                };
                (Some(base), p + 2)
            }
            Some(c) if c.is_ascii_alphabetic() => (Some(c as char), p + 1),
            _ => (None, self.pos),
        };
        let Some(base) = base else {
            return;
        };
        self.pos = after;
        let c = latex::compose_accent(accent, base).unwrap_or(base);
        self.emit(c, start, after);
    }

    fn letter_command(&mut self, start: usize, name: &str) {
        // Letter accents (`\c{c}`, `\v s`) take a base letter, not a star.
        if latex::is_letter_accent(name) {
            let p = self.skip_spaces(self.pos);
            if self
                .peek(p)
                .is_some_and(|c| c == b'{' || c.is_ascii_alphabetic())
            {
                self.accent(start, name);
                return;
            }
        }
        if self.peek(self.pos) == Some(b'*') {
            self.pos += 1;
        }
        let name_end = self.pos;
        match name {
            "begin" => return self.begin_env(start),
            "end" => return self.end_env(),
            "verb" => return self.verb(start),
            "lstinline" => {
                self.skip_opt();
                if self.peek(self.pos) == Some(b'{') {
                    self.skip_req();
                    self.emit_placeholder(MATH_PLACEHOLDER, start, self.pos);
                } else {
                    self.verb(start);
                }
                return;
            }
            "iffalse" => {
                let mut p = self.pos;
                loop {
                    match self.src[p..self.end].find("\\fi") {
                        Some(i) => {
                            let after = p + i + 3;
                            if self.peek(after).is_some_and(|c| c.is_ascii_alphabetic()) {
                                p = after;
                                continue;
                            }
                            self.pos = after;
                        }
                        None => self.pos = self.end,
                    }
                    break;
                }
                return;
            }
            "def" | "gdef" | "edef" | "xdef" => return self.skip_def(),
            "cmidrule" => {
                self.skip_opt();
                let p = self.skip_spaces(self.pos);
                if self.peek(p) == Some(b'(') {
                    if let Some(i) = self.b[p..self.end.min(p + 32)]
                        .iter()
                        .position(|&c| c == b')')
                    {
                        self.pos = p + i + 1;
                    }
                }
                self.skip_req();
                return;
            }
            _ => {}
        }

        if let Some((text_cmd, decl)) = latex::deprecated_font(name) {
            self.deprecated_font(start, name_end, name, text_cmd, decl);
            return;
        }
        if let Some(t) = latex::command_text(name) {
            self.emit_str(t, start, name_end);
            return;
        }
        if let Some(spec) = latex::command_spec(name) {
            self.apply_spec(start, name, spec);
            return;
        }
        if latex::is_space_command(name) {
            self.space(start, name_end);
            return;
        }
        if latex::is_cite(name) {
            let lower = name.to_ascii_lowercase();
            let placeholder = if lower.starts_with("foot") {
                None
            } else if lower.contains("year") {
                Some("2020")
            } else if lower.contains("author")
                || lower.starts_with("citet")
                || lower.starts_with("textcite")
                || lower.starts_with("citealt")
            {
                Some("Smith")
            } else {
                Some("[1]")
            };
            let spec = CmdSpec {
                args: &[Arg::Opt, Arg::Opt, Arg::Skip],
                placeholder,
                class: Class::Cite,
            };
            self.apply_spec(start, name, spec);
            // Multi-cite commands (`\cites[..]{a}[..]{b}`) take further groups.
            if lower.ends_with("cites") {
                while matches!(self.peek(self.pos), Some(b'[') | Some(b'{')) {
                    if self.peek(self.pos) == Some(b'[') {
                        if !self.skip_opt() {
                            break;
                        }
                    } else if self.skip_req().is_none() {
                        break;
                    }
                }
            }
            return;
        }
        // Unknown command: skip an optional argument directly attached to it; braced
        // arguments are treated as prose (braces are transparent).
        if self.peek(self.pos) == Some(b'[') {
            self.skip_opt();
        }
    }

    fn apply_spec(&mut self, start: usize, name: &str, spec: CmdSpec) {
        let name_end = self.pos;
        match spec.class {
            Class::Break => self.flush(),
            Class::Footnote => self.check_space_before_footnote(start),
            Class::Caption => self.caption_seen(),
            Class::Ref | Class::Cite => {
                if matches!(
                    name,
                    "ref" | "eqref" | "pageref" | "cite" | "citep" | "parencite" | "autocite"
                ) {
                    self.check_nbsp(start, name_end, name);
                }
            }
            _ => {}
        }

        let mut first_content: Option<(usize, usize)> = None;
        for arg in spec.args {
            match arg {
                Arg::Opt => {
                    self.skip_opt();
                }
                Arg::Skip => {
                    let r = self.skip_req();
                    if first_content.is_none() {
                        first_content = r;
                    }
                }
                Arg::Prose => {
                    // Leave the `{` for the main loop: braces are transparent in prose.
                    self.pos = self.skip_arg_space(self.pos);
                }
                Arg::Separate => self.open_separate(),
            }
        }

        match spec.class {
            Class::Label => {
                if let Some((a, b)) = first_content {
                    self.label(start, a, b);
                }
            }
            Class::Ref | Class::Cite => {
                if let Some((a, b)) = first_content {
                    let content = &self.src[a..b];
                    if content.chars().all(|c| c.is_whitespace() || c == ',') {
                        self.diag(RawDiag::new(
                            start,
                            self.pos,
                            Severity::Warning,
                            "syntax",
                            rules::EMPTY_REFERENCE,
                            format!("Empty `\\{name}{{}}`: the key is missing"),
                        ));
                    }
                }
            }
            _ => {}
        }

        if let Some(ph) = spec.placeholder {
            self.emit_placeholder(ph, start, self.pos);
        }
    }

    fn verb(&mut self, start: usize) {
        let Some(delim) = self.char_at(self.pos) else {
            return;
        };
        if delim.is_alphabetic() || delim.is_whitespace() {
            return;
        }
        let from = self.pos + delim.len_utf8();
        let line_end = self.b[from.min(self.end)..self.end]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(self.end, |i| from + i);
        let close = self.src.get(from..line_end).and_then(|s| s.find(delim));
        match close {
            Some(i) => {
                self.pos = from + i + delim.len_utf8();
                self.emit_placeholder(MATH_PLACEHOLDER, start, self.pos);
            }
            None => self.pos = line_end,
        }
    }

    fn skip_def(&mut self) {
        let p = self.skip_spaces(self.pos);
        self.pos = p;
        if self.peek(p) == Some(b'\\') {
            self.skip_req();
        }
        // parameter text (`#1#2`) up to the body
        while self.pos < self.end && !matches!(self.b[self.pos], b'{' | b'\n' | b'%') {
            self.pos += 1;
        }
        if self.peek(self.pos) == Some(b'{') {
            self.skip_req();
        }
    }

    fn deprecated_font(
        &mut self,
        start: usize,
        name_end: usize,
        name: &str,
        text_cmd: &str,
        decl: &str,
    ) {
        if !self.want_diags {
            return;
        }
        let msg =
            format!("`\\{name}` is a deprecated font switch; use `{text_cmd}{{...}}` or `{decl}`");
        // `{\bf text}` → offer `\textbf{text}` for the whole group.
        if start > 0 && self.b[start - 1] == b'{' {
            if let Some(close) = find_group_end(self.b, start - 1, self.end, 2_000) {
                let inner = self.src[name_end..close].trim_start();
                if !inner.contains("\n\n") {
                    let d = RawDiag::new(
                        start - 1,
                        close + 1,
                        Severity::Info,
                        "style",
                        rules::DEPRECATED_FONT,
                        msg,
                    )
                    .with_suggestions([
                        format!("{text_cmd}{{{inner}}}"),
                        format!("{{{decl} {inner}}}"),
                    ]);
                    self.diags.push(d);
                    return;
                }
            }
        }
        let d = RawDiag::new(
            start,
            name_end,
            Severity::Info,
            "style",
            rules::DEPRECATED_FONT,
            msg,
        )
        .with_suggestions([decl.to_string()]);
        self.diags.push(d);
    }

    fn check_nbsp(&mut self, start: usize, name_end: usize, name: &str) {
        if !self.want_diags {
            return;
        }
        let mut p = start;
        while p > self.body_start && matches!(self.b[p - 1], b' ' | b'\t') {
            p -= 1;
        }
        if p == start || p <= self.body_start {
            return;
        }
        let prev = self.b[p - 1];
        if !(prev.is_ascii_alphanumeric() || prev >= 0x80) || is_commented(self.src, p) {
            return;
        }
        let cmd = &self.src[start..name_end];
        self.diags.push(
            RawDiag::new(
                p,
                name_end,
                Severity::Hint,
                "style",
                rules::NBSP_BEFORE_REF,
                format!(
                    "Use a non-breaking space (`~`) before `\\{name}` so it is not separated from the preceding word by a line break"
                ),
            )
            .with_suggestions([format!("~{cmd}")]),
        );
    }

    fn check_space_before_footnote(&mut self, start: usize) {
        if !self.want_diags {
            return;
        }
        let mut p = start;
        while p > self.body_start && matches!(self.b[p - 1], b' ' | b'\t' | b'\r' | b'\n') {
            p -= 1;
        }
        if p == start || p <= self.body_start {
            return;
        }
        let ws = &self.src[p..start];
        if ws.matches('\n').count() > 1 || (ws.contains('\n') && is_commented(self.src, p)) {
            return;
        }
        self.diags.push(
            RawDiag::new(
                p,
                start,
                Severity::Info,
                "style",
                rules::SPACE_BEFORE_FOOTNOTE,
                "Space before `\\footnote`: the footnote mark will be separated from the preceding word",
            )
            .with_suggestions([""]),
        );
    }

    fn caption_seen(&mut self) {
        let mut found = None;
        if let Some(f) = self.envs.iter_mut().rev().find(|e| e.float) {
            f.caption_seen = true;
            found = f.pending_label.take();
        }
        if let Some((a, b)) = found {
            self.diag(RawDiag::new(
                a,
                b,
                Severity::Warning,
                "style",
                rules::LABEL_BEFORE_CAPTION,
                "`\\label` placed before `\\caption`: references will point to the enclosing section instead of this float. Move the `\\label` after (or into) the `\\caption`",
            ));
        }
    }

    fn label(&mut self, cmd_start: usize, a: usize, b: usize) {
        let key = self.src[a..b].trim();
        if key.is_empty() {
            self.diag(RawDiag::new(
                cmd_start,
                self.pos,
                Severity::Warning,
                "syntax",
                rules::EMPTY_REFERENCE,
                "Empty `\\label{}`: the key is missing",
            ));
            return;
        }
        let cmd_end = self.pos;
        if let Some(f) = self.envs.iter_mut().rev().find(|e| e.float) {
            if !f.caption_seen && f.pending_label.is_none() {
                f.pending_label = Some((cmd_start, cmd_end));
            }
        }
        self.register_label(key.to_string(), a, b);
    }

    fn register_label(&mut self, key: String, a: usize, b: usize) {
        if !self.want_diags {
            return;
        }
        match self.labels.get(&key) {
            Some(&first) => {
                let line = line_of(self.src, first);
                self.diags.push(RawDiag::new(
                    a,
                    b,
                    Severity::Warning,
                    "syntax",
                    rules::DUPLICATE_LABEL,
                    format!("Duplicate label `{key}` (already defined on line {line})"),
                ));
            }
            None => {
                self.labels.insert(key, a);
            }
        }
    }

    // ----------------------------------------------------------------------------------------
    // environments

    /// Reads `{name}` after `\begin`/`\end`. Returns the name and the position after `}`.
    fn read_env_name(&self) -> Option<(&'a str, usize)> {
        let p = self.skip_spaces(self.pos);
        if self.peek(p) != Some(b'{') {
            return None;
        }
        let limit = self.end.min(p + 128);
        let close = self.b[p + 1..limit].iter().position(|&c| c == b'}')? + p + 1;
        let name = self.src.get(p + 1..close)?.trim();
        if name.is_empty() || name.contains(['{', '\\', '\n']) {
            return None;
        }
        Some((name, close + 1))
    }

    fn begin_env(&mut self, start: usize) {
        let Some((name, after)) = self.read_env_name() else {
            return;
        };
        let name_start = self.src[..after - 1].rfind(name).unwrap_or(start);
        self.pos = after;
        match latex::env_kind(name) {
            EnvKind::Math => {
                if name.starts_with("eqnarray") {
                    let repl = if name.ends_with('*') {
                        "align*"
                    } else {
                        "align"
                    };
                    self.diag(
                        RawDiag::new(
                            name_start,
                            name_start + name.len(),
                            Severity::Warning,
                            "style",
                            rules::EQNARRAY,
                            format!("`{name}` gives inconsistent spacing around `=`; use `{repl}` from amsmath (also change the matching `\\end`)"),
                        )
                        .with_suggestions([repl]),
                    );
                }
                self.math(start, Closer::Env(name));
            }
            EnvKind::Verbatim => {
                self.flush();
                let pat = format!("\\end{{{name}}}");
                match self.src[self.pos..self.end].find(&pat) {
                    Some(i) => self.pos += i + pat.len(),
                    None => self.pos = self.end,
                }
            }
            EnvKind::Text => {
                self.flush();
                self.envs.push(EnvFrame {
                    name: name.to_string(),
                    align: latex::is_alignment_env(name),
                    known_text: latex::is_known_text_env(name),
                    float: latex::is_float_env(name),
                    caption_seen: false,
                    pending_label: None,
                });
                for arg in latex::env_args(name) {
                    match arg {
                        Arg::Opt => {
                            self.skip_opt();
                        }
                        Arg::Skip => {
                            self.skip_req();
                        }
                        Arg::Prose => {}
                        Arg::Separate => self.open_separate(),
                    }
                }
            }
        }
    }

    fn end_env(&mut self) {
        let Some((name, after)) = self.read_env_name() else {
            return;
        };
        self.pos = after;
        self.flush();
        if let Some(i) = self.envs.iter().rposition(|e| e.name == name) {
            self.envs.truncate(i);
        }
    }

    // ----------------------------------------------------------------------------------------
    // math

    fn dollar(&mut self) {
        let start = self.pos;
        if self.peek(start + 1) == Some(b'$') {
            self.pos = start + 2;
            self.math(start, Closer::DoubleDollar);
        } else {
            self.pos = start + 1;
            self.math(start, Closer::Dollar);
        }
    }

    /// Handles a math region whose opener spans `[start, self.pos)`.
    fn math(&mut self, start: usize, closer: Closer<'_>) {
        let open_end = self.pos;
        let stop_at_blank = match closer {
            Closer::Env(name) => {
                let pat = format!("\\end{{{name}}}");
                !self.src[open_end..self.end].contains(&pat)
            }
            _ => true,
        };
        match self.scan_math(open_end, closer, stop_at_blank) {
            Ok((content_end, after)) => {
                self.pos = after;
                if let Closer::DoubleDollar = closer {
                    let content = &self.src[open_end..content_end];
                    self.diag(
                        RawDiag::new(
                            start,
                            after,
                            Severity::Info,
                            "style",
                            rules::DISPLAY_MATH_DOLLARS,
                            "`$$...$$` is plain TeX and gives inconsistent spacing in LaTeX; use `\\[...\\]`",
                        )
                        .with_suggestions([format!("\\[{content}\\]")]),
                    );
                }
                self.math_placeholder(start, open_end, content_end, after);
            }
            Err(stop) => {
                let (msg, sugg): (String, Vec<String>) = match closer {
                    Closer::Dollar => (
                        "Unclosed inline math: this `$` has no matching `$` in the paragraph (use `\\$` for a dollar sign)".into(),
                        vec!["\\$".into()],
                    ),
                    Closer::DoubleDollar => (
                        "Unclosed display math: `$$` has no matching `$$` in the paragraph".into(),
                        vec![],
                    ),
                    Closer::Paren => ("`\\(` is never closed by `\\)`".into(), vec![]),
                    Closer::Bracket => ("`\\[` is never closed by `\\]`".into(), vec![]),
                    Closer::Env(_) => {
                        // Reported by the environment balance check.
                        self.pos = stop.max(open_end);
                        return;
                    }
                };
                self.diag(
                    RawDiag::new(
                        start,
                        open_end,
                        Severity::Error,
                        "syntax",
                        rules::UNCLOSED_MATH,
                        msg,
                    )
                    .with_suggestions(sugg),
                );
                self.pos = stop.max(open_end);
            }
        }
    }

    /// Scans math content starting at `from`. Returns `(content_end, after_closer)`, or
    /// `Err(stop)` when the closer is missing.
    fn scan_math(
        &mut self,
        from: usize,
        closer: Closer<'_>,
        stop_at_blank: bool,
    ) -> Result<(usize, usize), usize> {
        let mut p = from;
        while p < self.end {
            match self.b[p] {
                b'%' => {
                    while p < self.end && self.b[p] != b'\n' {
                        p += 1;
                    }
                }
                b'\\' => {
                    let q = p + 1;
                    match self.peek(q) {
                        Some(c) if c.is_ascii_alphabetic() => {
                            let mut r = q;
                            while r < self.end && self.b[r].is_ascii_alphabetic() {
                                r += 1;
                            }
                            let name = &self.src[q..r];
                            match name {
                                "end" => {
                                    if let Closer::Env(env) = closer {
                                        let saved = self.pos;
                                        self.pos = r;
                                        let found = self.read_env_name();
                                        self.pos = saved;
                                        if let Some((n, after)) = found {
                                            if n == env {
                                                return Ok((p, after));
                                            }
                                        }
                                    }
                                    p = r;
                                }
                                "label" => {
                                    let s = self.skip_spaces(r);
                                    if self.peek(s) == Some(b'{') {
                                        if let Some(close) =
                                            find_group_end(self.b, s, self.end, 512)
                                        {
                                            let key = self.src[s + 1..close].trim().to_string();
                                            if !key.is_empty() {
                                                self.register_label(key, s + 1, close);
                                            }
                                            p = close + 1;
                                            continue;
                                        }
                                    }
                                    p = r;
                                }
                                _ => p = r,
                            }
                        }
                        Some(b')') if matches!(closer, Closer::Paren) => return Ok((p, q + 1)),
                        Some(b']') if matches!(closer, Closer::Bracket) => return Ok((p, q + 1)),
                        Some(_) => p = q + 1,
                        None => p = q,
                    }
                }
                b'$' => match closer {
                    Closer::Dollar => return Ok((p, p + 1)),
                    Closer::DoubleDollar if self.peek(p + 1) == Some(b'$') => {
                        return Ok((p, p + 2))
                    }
                    _ => p += 1,
                },
                b'\n' if stop_at_blank => {
                    let q = self.skip_spaces(p + 1);
                    if q >= self.end || self.b[q] == b'\n' {
                        return Err(p);
                    }
                    p += 1;
                }
                _ => p += 1,
            }
        }
        Err(self.end)
    }

    /// Emits the placeholder for a math region `[start, after)` with content
    /// `[content_start, content_end)`, keeping trailing sentence punctuation.
    fn math_placeholder(
        &mut self,
        start: usize,
        content_start: usize,
        content_end: usize,
        after: usize,
    ) {
        if !self.want_prose {
            return;
        }
        let punct = trailing_punct(&self.src[content_start..content_end])
            .map(|(c, i)| (c, content_start + i));
        // A letter right after the math (`$k$th`) would merge with the placeholder.
        let next_is_letter = self.peek(after).is_some_and(|c| c.is_ascii_alphabetic());
        let ph = if next_is_letter {
            "n"
        } else {
            MATH_PLACEHOLDER
        };
        match punct {
            Some((c, at)) => {
                self.emit_placeholder(ph, start, at);
                self.emit(c, at, at + 1);
            }
            None => self.emit_placeholder(ph, start, after),
        }
    }

    // ----------------------------------------------------------------------------------------
    // text-mode characters

    fn ampersand(&mut self) {
        let start = self.pos;
        self.pos += 1;
        if self.in_alignment() {
            self.flush();
            return;
        }
        if self.text_mode_checks() {
            self.diags.push(
                RawDiag::new(
                    start,
                    start + 1,
                    Severity::Error,
                    "syntax",
                    rules::MISPLACED_ALIGNMENT_TAB,
                    "Misplaced alignment tab character `&`: use `\\&` for an ampersand, or put it inside a tabular/align environment",
                )
                .with_suggestions(["\\&"]),
            );
        }
        self.emit('&', start, start + 1);
    }

    fn script(&mut self) {
        let start = self.pos;
        let c = self.b[start] as char;
        self.pos += 1;
        if self.text_mode_checks() && start >= self.script_covered_until {
            // The "word" around the script: `x_1`, `H^{2}`, `a_b^c`.
            let mut ws = start;
            while ws > self.body_start && self.b[ws - 1].is_ascii_alphanumeric() {
                ws -= 1;
            }
            let mut we = start;
            while we < self.end && matches!(self.b[we], b'_' | b'^') {
                we += 1;
                if self.peek(we) == Some(b'{') {
                    match find_group_end(self.b, we, self.end, 200) {
                        Some(close) => we = close + 1,
                        None => break,
                    }
                } else {
                    while we < self.end && self.b[we].is_ascii_alphanumeric() {
                        we += 1;
                    }
                }
            }
            let word = &self.src[ws..we];
            let escaped = word.replace('_', "\\_").replace('^', "\\^{}");
            let what = if c == '_' {
                "Subscript `_`"
            } else {
                "Superscript `^`"
            };
            self.diags.push(
                RawDiag::new(
                    ws,
                    we,
                    Severity::Error,
                    "syntax",
                    rules::TEXT_MODE_SCRIPT,
                    format!("{what} is only allowed in math mode (\"Missing $ inserted\"): wrap it in `$...$` or escape it"),
                )
                .with_suggestions([format!("${word}$"), escaped]),
            );
            self.script_covered_until = we;
        }
        self.emit(c, start, start + 1);
    }

    fn straight_quote(&mut self) {
        let start = self.pos;
        self.pos += 1;
        if self.quote_close == Some(start) {
            self.quote_close = None;
            self.emit('"', start, start + 1);
            return;
        }
        if self.want_diags {
            let limit = self.end.min(start + 2_000);
            let mut close = None;
            let mut i = start + 1;
            while i < limit {
                match self.b[i] {
                    b'"' => {
                        close = Some(i);
                        break;
                    }
                    b'\\' => i += 2,
                    b'\n' if self.peek(self.skip_spaces(i + 1)) == Some(b'\n') => break,
                    _ => i += 1,
                }
            }
            let msg = "Straight double quotes `\"` give two closing quotes in LaTeX; use ``` `` ``` and `''`";
            let d = match close {
                Some(c) => {
                    self.quote_close = Some(c);
                    let inner = &self.src[start + 1..c];
                    RawDiag::new(
                        start,
                        c + 1,
                        Severity::Info,
                        "style",
                        rules::STRAIGHT_QUOTES,
                        msg,
                    )
                    .with_suggestions([format!("``{inner}''")])
                }
                None => RawDiag::new(
                    start,
                    start + 1,
                    Severity::Info,
                    "style",
                    rules::STRAIGHT_QUOTES,
                    msg,
                )
                .with_suggestions(["``", "''"]),
            };
            self.diags.push(d);
        }
        self.emit('"', start, start + 1);
    }

    fn ellipsis(&mut self) {
        let start = self.pos;
        self.pos += 3;
        if self.want_diags {
            let sugg = if self.peek(self.pos).is_some_and(|c| c == b' ' || c == b'\n') {
                "\\dots{}"
            } else {
                "\\dots"
            };
            self.diags.push(
                RawDiag::new(
                    start,
                    start + 3,
                    Severity::Info,
                    "style",
                    rules::ELLIPSIS,
                    "Use `\\dots` for an ellipsis: `...` is spaced too tightly",
                )
                .with_suggestions([sugg]),
            );
        }
        self.emit('…', start, start + 3);
    }
}

/// Trailing sentence punctuation of display-math content (`E = mc^2.` → `.`), ignoring
/// trailing `\label{..}`, `\nonumber`, `\notag` and `\\`. Returns the char and its byte index.
fn trailing_punct(content: &str) -> Option<(char, usize)> {
    let mut s = content.trim_end();
    for _ in 0..4 {
        let before = s.len();
        for suffix in ["\\nonumber", "\\notag", "\\\\"] {
            if let Some(rest) = s.strip_suffix(suffix) {
                s = rest.trim_end();
            }
        }
        if s.ends_with('}') {
            if let Some(i) = s.rfind("\\label{") {
                if !s[i..].contains('\n') {
                    s = s[..i].trim_end();
                }
            }
        }
        if s.len() == before {
            break;
        }
    }
    let last = s.chars().last()?;
    if !matches!(last, '.' | ',' | ';' | ':') {
        return None;
    }
    let idx = s.len() - 1;
    if idx > 0 && s.as_bytes()[idx - 1] == b'\\' {
        return None;
    }
    Some((last, idx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prose(src: &str) -> Vec<String> {
        extract(src, true, false)
            .chunks
            .into_iter()
            .map(|c| c.text)
            .collect()
    }

    fn joined(src: &str) -> String {
        prose(src).join(" | ")
    }

    #[test]
    fn map_is_consistent() {
        let src = "Caf\\'e na\\\"ive {\\\"u} --- ``quoted'' text~here $x^2$ and 中文 😀.";
        for c in extract(src, true, false).chunks {
            assert_eq!(c.text.chars().count(), c.map.len());
            for &(a, b) in &c.map {
                assert!(a <= b && (b as usize) <= src.len());
                assert!(src.is_char_boundary(a as usize) && src.is_char_boundary(b as usize));
            }
            for &p in &c.placeholders {
                assert!((p as usize) < c.map.len());
            }
        }
    }

    #[test]
    fn placeholders_are_tracked() {
        let c = &extract("See $x$ and \\cite{a} here.", true, false).chunks[0];
        assert_eq!(c.text, "See x and [1] here.");
        assert_eq!(c.placeholders, vec![4, 10, 11, 12]);
        assert!(c.has_placeholder(4, 5));
        assert!(!c.has_placeholder(5, 10));
        assert!(c.has_placeholder(0, 20));
    }

    #[test]
    fn accents_and_ligatures() {
        assert_eq!(
            joined("Caf\\'e na\\\"ive {\\\"u}ber Se\\~nor \\c{c}a gro\\ss{} \\'{\\i}"),
            "Café naïve über Señor ça groß í"
        );
    }

    #[test]
    fn quotes_dashes_tilde() {
        assert_eq!(
            joined("``Hi'' --- she said -- see Fig.~1."),
            "\"Hi\" — she said – see Fig. 1."
        );
    }

    #[test]
    fn comments_skipped() {
        assert_eq!(
            joined("Hello % a comment\nworld 50\\% off."),
            "Hello world 50% off."
        );
        assert_eq!(joined("Hello%\nworld."), "Helloworld.");
    }

    #[test]
    fn preamble_skipped() {
        let src = "\\documentclass{article}\n\\usepackage{amsmath}\n\\title{Ignored Titel}\n\\begin{document}\nBody text.\n\\end{document}\nafter end";
        assert_eq!(joined(src), "Body text.");
    }

    #[test]
    fn math_placeholder() {
        assert_eq!(
            joined("The value $x_1 + y$ is small."),
            "The value x is small."
        );
        assert_eq!(joined("We have \\[ E = mc^2. \\] Then"), "We have x. Then");
        assert_eq!(
            joined("Thus\n\\begin{equation}\n a = b, \\label{eq:a}\n\\end{equation}\nwhere"),
            "Thus x, where"
        );
        assert_eq!(joined("the $k$th entry"), "the nth entry");
        assert_eq!(joined("see \\(a\\) here"), "see x here");
    }

    #[test]
    fn skipped_arguments() {
        let src = "See~\\ref{fig:a} and \\cite[p.~3]{knuth84}. \\label{sec:x}Use \\url{http://x.org} or \\href{http://y.org}{this link}. \\includegraphics[width=3cm]{fig_a.png}";
        assert_eq!(joined(src), "See 1 and [1]. Use x or this link.");
    }

    #[test]
    fn prose_commands_checked() {
        let src = "A \\textbf{bold} and \\emph{emphasized} word.\\footnote{A footnote here.} \\section*{The Title}\nText.";
        let chunks = prose(src);
        assert!(
            chunks.contains(&"A bold and emphasized word.".to_string()),
            "{chunks:?}"
        );
        assert!(chunks.contains(&"A footnote here.".to_string()));
        assert!(chunks.contains(&"The Title".to_string()));
        assert!(chunks.contains(&"Text.".to_string()));
    }

    #[test]
    fn environments() {
        let src = "Intro.\n\\begin{verbatim}\nnot prose teh\n\\end{verbatim}\n\\begin{itemize}\n\\item First item.\n\\item[b)] Second item.\n\\end{itemize}\n\\begin{tabular}{lc}\nName & Value \\\\\n\\end{tabular}";
        assert_eq!(
            prose(src),
            vec!["Intro.", "First item.", "Second item.", "Name", "Value"]
        );
    }

    #[test]
    fn definitions_skipped() {
        let src =
            "\\newcommand{\\foo}[1]{bar #1 baz}\\def\\x#1{qux}Text \\textcolor{red}{colored}.";
        assert_eq!(joined(src), "Text colored.");
    }

    #[test]
    fn trailing_punct_detection() {
        assert_eq!(trailing_punct(" a = b. "), Some(('.', 6)));
        assert_eq!(trailing_punct(" a = b, \\label{x}"), Some((',', 6)));
        assert_eq!(trailing_punct(" a = b \\\\"), None);
        assert_eq!(trailing_punct("a\\,"), None);
    }

    #[test]
    fn body_detection() {
        assert_eq!(body_range("% \\begin{document}\nabc"), (0, 22));
        let s = "x\\begin{document}y\\end{document}z";
        let (a, b) = body_range(s);
        assert_eq!(&s[a..b], "y");
    }
}
