//! texcount-like word counting for LaTeX documents.
//!
//! Counts words in running text, section headings and float captions, the number of headings,
//! floats and math formulas, with a per-section breakdown. Comments, the preamble, math,
//! command and environment names, the arguments of `\label`/`\ref`/`\cite`-like commands and
//! verbatim-like environments are ignored. Text inside formatting commands (`\textbf{...}`,
//! `\emph{...}`, footnotes, ...) is counted. [`count_project`] follows `\input`, `\include`,
//! `\subfile`, `\import` and `\subimport` recursively (cycle-safe, `.tex` optional).

use crate::pathutil;
use anyhow::{Context, Result};
use once_cell::sync::Lazy;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Word count of one section (text words only, excluding the heading itself).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionCount {
    pub title: String,
    /// 0 = part (or text before the first heading), 1 = chapter, 2 = section, 3 = subsection,
    /// 4 = subsubsection, 5 = paragraph, 6 = subparagraph.
    pub level: u8,
    pub words: u32,
}

/// Result of a word count.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WordCount {
    /// Words in running text (texcount "words in text").
    pub words: u32,
    /// Words in section titles.
    pub header_words: u32,
    /// Words in float captions.
    pub caption_words: u32,
    pub headers: u32,
    pub floats: u32,
    pub math_inline: u32,
    pub math_display: u32,
    /// Characters (letters/digits) in counted words of text, headings and captions.
    pub characters: u32,
    pub sections: Vec<SectionCount>,
    /// Files that were counted (project-relative, forward slashes).
    pub files: Vec<String>,
}

/// Title used for text that appears before the first heading.
pub const PREAMBLE_SECTION_TITLE: &str = "(before first heading)";

const MAX_DEPTH: usize = 64;
const MAX_FILES: usize = 2000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dest {
    Text,
    Header,
    Caption,
    /// Inside a float: only captions (and math) are counted.
    Float,
}

// ---------------------------------------------------------------------------------------------
// Knowledge tables
// ---------------------------------------------------------------------------------------------

/// Argument specifications: `o` optional `[..]` ignored, `O` optional counted as text, `i`
/// mandatory ignored, `t` mandatory counted (must be last), `c` caption, `h` heading words.
static ARG_SPECS: Lazy<HashMap<&'static str, &'static str>> = Lazy::new(|| {
    let cite = "ooi";
    #[rustfmt::skip]
    let pairs: &[(&str, &str)] = &[
        ("label", "i"), ("ref", "i"), ("eqref", "i"), ("pageref", "i"), ("autoref", "i"),
        ("cref", "i"), ("Cref", "i"), ("crefrange", "ii"), ("Crefrange", "ii"), ("cpageref", "i"),
        ("vref", "i"), ("nameref", "i"), ("cite", cite), ("citep", cite), ("citet", cite),
        ("citealt", cite), ("citealp", cite), ("citeauthor", cite), ("citeyear", cite),
        ("citeyearpar", cite), ("parencite", cite), ("textcite", cite), ("autocite", cite),
        ("footcite", cite), ("fullcite", cite), ("smartcite", cite), ("supercite", cite),
        ("Textcite", cite), ("Parencite", cite), ("Autocite", cite), ("Citet", cite),
        ("Citep", cite), ("cites", cite), ("citetitle", cite), ("nocite", "i"), ("url", "i"),
        ("path", "i"), ("href", "it"), ("includegraphics", "oi"), ("includesvg", "oi"),
        ("includepdf", "oi"), ("usepackage", "oi"), ("RequirePackage", "oi"),
        ("documentclass", "oi"), ("bibliography", "i"), ("bibliographystyle", "i"),
        ("addbibresource", "oi"), ("printbibliography", "o"), ("setlength", "ii"),
        ("addtolength", "ii"), ("setcounter", "ii"), ("addtocounter", "ii"), ("stepcounter", "i"),
        ("refstepcounter", "i"), ("newcounter", "io"), ("vspace", "i"), ("hspace", "i"),
        ("rule", "oii"), ("color", "oi"), ("textcolor", "oit"), ("colorbox", "oit"),
        ("fcolorbox", "oiit"), ("pagecolor", "oi"), ("definecolor", "iii"), ("colorlet", "ii"),
        ("fontsize", "ii"), ("pagestyle", "i"), ("thispagestyle", "i"), ("pagenumbering", "i"),
        ("newtheorem", "ioio"), ("theoremstyle", "i"), ("graphicspath", "i"), ("hypersetup", "i"),
        ("geometry", "i"), ("newgeometry", "i"), ("sisetup", "i"), ("captionsetup", "oi"),
        ("lstset", "i"), ("index", "i"), ("bibitem", "oi"), ("newlength", "i"),
        ("settowidth", "ii"), ("settoheight", "ii"), ("resizebox", "iit"), ("scalebox", "iot"),
        ("rotatebox", "oit"), ("parbox", "oooit"), ("makebox", "oot"), ("framebox", "oot"),
        ("raisebox", "ioot"), ("multicolumn", "iit"), ("multirow", "oioiot"), ("SI", "oii"),
        ("si", "oi"), ("num", "oi"), ("qty", "oii"), ("unit", "oi"), ("ang", "oi"),
        ("numrange", "oii"), ("SIrange", "oiii"), ("qtyrange", "oiii"), ("hyperref", "ot"),
        ("hyperlink", "it"), ("hypertarget", "it"), ("footnote", "ot"), ("footnotemark", "o"),
        ("footnotetext", "ot"), ("marginpar", "ot"), ("todo", "oi"), ("gls", "oi"), ("Gls", "oi"),
        ("glspl", "oi"), ("Glspl", "oi"), ("acrshort", "oi"), ("acrlong", "oi"), ("acrfull", "oi"),
        ("ac", "i"), ("acs", "i"), ("acl", "i"), ("acf", "i"), ("acp", "i"), ("newacronym", "oiii"),
        ("newglossaryentry", "ii"), ("usetikzlibrary", "i"), ("tikzset", "i"), ("pgfplotsset", "i"),
        ("tikz", "oi"), ("setmainfont", "oio"), ("setsansfont", "oio"), ("setmonofont", "oio"),
        ("newfontfamily", "ioio"), ("titleformat", "ioiiio"), ("titlespacing", "iiii"),
        ("DeclareMathOperator", "ii"), ("numberwithin", "oii"), ("setcitestyle", "i"),
        ("lstinputlisting", "oi"), ("inputminted", "oii"), ("mintinline", "oii"), ("author", "oi"),
        ("date", "i"), ("title", "oh"), ("address", "i"), ("email", "i"), ("affiliation", "oi"),
        ("affil", "oi"), ("thanks", "t"), ("tag", "i"), ("phantom", "i"), ("hphantom", "i"),
        ("vphantom", "i"), ("enlargethispage", "i"), ("addcontentsline", "iii"),
        ("addtocontents", "ii"), ("markboth", "ii"), ("markright", "i"), ("setlist", "oi"),
        ("newcolumntype", "ioi"), ("selectlanguage", "i"), ("foreignlanguage", "oit"),
        ("includeonly", "i"), ("cline", "i"), ("newline", ""), ("linebreak", "o"),
        ("pagebreak", "o"), ("nopagebreak", "o"), ("item", "O"), ("caption", "oc"),
        ("captionof", "ioc"), ("subcaption", "oc"), ("frametitle", "h"), ("pgfmathsetmacro", "ii"),
        ("hspace*", "i"), ("vspace*", "i"), ("PassOptionsToPackage", "ii"), ("ExecuteBibliographyOptions", "i"),
        ("DeclareFieldFormat", "oii"), ("definecolorset", "iiii"), ("hyphenation", "i"),
        ("glossary", "i"), ("nomenclature", "oii"), ("printnomenclature", "o"), ("crefname", "iii"),
        ("Crefname", "iii"), ("newfloat", "iii"), ("floatname", "ii"), ("captionlistentry", "oi"),
        ("lettrine", "oit"), ("ce", "i"), ("orcidlink", "i"), ("qrcode", "oi"),
    ];
    pairs.iter().copied().collect()
});

/// Sectioning commands and their levels.
fn section_level(name: &str) -> Option<u8> {
    Some(match name {
        "part" => 0,
        "chapter" | "addchap" => 1,
        "section" | "addsec" => 2,
        "subsection" => 3,
        "subsubsection" => 4,
        "paragraph" => 5,
        "subparagraph" => 6,
        _ => return None,
    })
}

#[rustfmt::skip]
const DISPLAY_MATH_ENVS: &[&str] = &[
    "equation", "equation*", "align", "align*", "gather", "gather*", "multline", "multline*",
    "flalign", "flalign*", "alignat", "alignat*", "eqnarray", "eqnarray*", "displaymath", "dmath",
    "dmath*", "dgroup", "dgroup*", "IEEEeqnarray", "IEEEeqnarray*", "empheq",
];

#[rustfmt::skip]
const SKIPPED_ENVS: &[&str] = &[
    "verbatim", "verbatim*", "Verbatim", "Verbatim*", "BVerbatim", "LVerbatim", "lstlisting",
    "minted", "comment", "filecontents", "filecontents*", "tikzpicture", "tikzcd", "pgfpicture",
    "circuitikz", "forest", "thebibliography", "pycode", "sagesilent", "asy", "gnuplot",
    "lstinline", "spverbatim", "alltt*", "dot2tex", "codebox",
];

#[rustfmt::skip]
const FLOAT_ENVS: &[&str] = &[
    "figure", "figure*", "table", "table*", "wrapfigure", "wraptable", "sidewaysfigure",
    "sidewaystable", "SCfigure", "SCtable", "algorithm", "algorithm*", "listing", "marginfigure",
    "margintable",
];

/// Arguments of `\begin{env}` to skip.
fn env_args(env: &str) -> &'static str {
    match env {
        "tabular" | "array" | "longtable" | "tblr" | "longtblr" => "oi",
        "tabular*" | "tabularx" | "tabulary" => "ioi",
        "minipage" => "oooi",
        "multicols" | "multicols*" => "io",
        "subfigure" | "subtable" => "oi",
        "adjustbox" | "otherlanguage" | "letter" => "i",
        "list" => "ii",
        "itemize" | "enumerate" | "description" | "frame" | "tcolorbox" | "block" => "o",
        "theorem" | "lemma" | "definition" | "corollary" | "proposition" | "remark" | "example"
        | "proof" => "O",
        _ => "",
    }
}

// ---------------------------------------------------------------------------------------------
// Text helpers
// ---------------------------------------------------------------------------------------------

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF)
}

/// Counts words and characters: a word is a run of letters/digits, possibly joined by single
/// internal `-`, `'`, `’` or `.`; each CJK ideograph/kana/hangul syllable counts as one word.
fn count_words(s: &str) -> (u32, u32) {
    let mut words = 0u32;
    let mut chars = 0u32;
    let mut in_word = false;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if is_cjk(c) {
            words += 1;
            chars += 1;
            in_word = false;
        } else if c.is_alphanumeric() {
            if !in_word {
                words += 1;
                in_word = true;
            }
            chars += 1;
        } else if in_word && matches!(c, '-' | '\'' | '\u{2019}' | '.') {
            let next_is_word = it
                .peek()
                .is_some_and(|n| n.is_alphanumeric() && !is_cjk(*n));
            if !next_is_word {
                in_word = false;
            }
        } else {
            in_word = false;
        }
    }
    (words, chars)
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Removes `%` comments (TeX semantics: the comment also eats the line end and the next line's
/// leading spaces). Keeps `\%`, verbatim environments, and `\verb`/`\Verb`/`\lstinline`/`\mintinline`.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let b = text.as_bytes();
    let mut i = 0;
    let mut seg_start = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => {
                // Skip verbatim environments so `%` inside them never eats `\end{verbatim}`.
                if text[i..].starts_with("\\begin{") {
                    if let Some(rel_end) = text[i + 7..].find('}') {
                        let env = &text[i + 7..i + 7 + rel_end];
                        if SKIPPED_ENVS.contains(&env) {
                            let end_tag = format!("\\end{{{env}}}");
                            if let Some(pos) = text[i + 7 + rel_end + 1..].find(&end_tag) {
                                i = i + 7 + rel_end + 1 + pos + end_tag.len();
                                continue;
                            } else {
                                break;
                            }
                        }
                    }
                }
                let skip_inline_delim = |mut j: usize, allow_opt: bool, allow_lang: bool| -> Option<usize> {
                    if allow_opt {
                        while j < b.len() && matches!(b[j], b' ' | b'\t') {
                            j += 1;
                        }
                        if b.get(j) == Some(&b'[') {
                            let mut d = 0usize;
                            while j < b.len() {
                                if b[j] == b'[' {
                                    d += 1;
                                } else if b[j] == b']' {
                                    d -= 1;
                                    if d == 0 {
                                        j += 1;
                                        break;
                                    }
                                }
                                j += 1;
                            }
                        }
                    }
                    if allow_lang {
                        while j < b.len() && matches!(b[j], b' ' | b'\t') {
                            j += 1;
                        }
                        if b.get(j) == Some(&b'{') {
                            let mut d = 0usize;
                            while j < b.len() {
                                if b[j] == b'{' {
                                    d += 1;
                                } else if b[j] == b'}' {
                                    d -= 1;
                                    if d == 0 {
                                        j += 1;
                                        break;
                                    }
                                }
                                j += 1;
                            }
                        }
                    }
                    while allow_opt && j < b.len() && matches!(b[j], b' ' | b'\t') {
                        j += 1;
                    }
                    match b.get(j) {
                        Some(&b'{') if allow_opt => {
                            let mut d = 0usize;
                            while j < b.len() {
                                if b[j] == b'{' {
                                    d += 1;
                                } else if b[j] == b'}' {
                                    d -= 1;
                                    if d == 0 {
                                        return Some(j + 1);
                                    }
                                }
                                j += 1;
                            }
                            Some(b.len())
                        }
                        Some(&d) if !d.is_ascii_alphabetic() && d != b'\n' && d.is_ascii() => {
                            let close = b[j + 1..]
                                .iter()
                                .position(|&c| c == d || c == b'\n')
                                .map_or(b.len(), |p| j + 1 + p + 1);
                            Some(close.min(b.len()))
                        }
                        _ => None,
                    }
                };
                if text[i + 1..].starts_with("verb") || text[i + 1..].starts_with("Verb") {
                    let mut j = i + 5;
                    if b.get(j) == Some(&b'*') {
                        j += 1;
                    }
                    if let Some(next_i) = skip_inline_delim(j, text[i + 1..].starts_with("Verb"), false) {
                        i = next_i;
                    } else {
                        i += 1;
                    }
                } else if text[i + 1..].starts_with("lstinline")
                    && !b.get(i + 10).is_some_and(|c| c.is_ascii_alphabetic())
                {
                    if let Some(next_i) = skip_inline_delim(i + 10, true, false) {
                        i = next_i;
                    } else {
                        i += 1;
                    }
                } else if text[i + 1..].starts_with("mintinline")
                    && !b.get(i + 11).is_some_and(|c| c.is_ascii_alphabetic())
                {
                    if let Some(next_i) = skip_inline_delim(i + 11, true, true) {
                        i = next_i;
                    } else {
                        i += 1;
                    }
                } else {
                    i += 2;
                }
            }
            b'%' => {
                out.push_str(&text[seg_start..i]);
                // skip to end of line, the newline and the next line's leading blanks
                let mut j = i;
                while j < b.len() && b[j] != b'\n' {
                    j += 1;
                }
                if j < b.len() {
                    j += 1;
                    while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                        j += 1;
                    }
                }
                i = j;
                seg_start = j;
            }
            _ => i += 1,
        }
    }
    if seg_start < b.len() {
        // `i` may have overshot by one byte after a trailing backslash
        out.push_str(&text[seg_start..]);
    }
    out
}

/// The document body (between `\begin{document}` and `\end{document}`), or the whole text when
/// there is no `\begin{document}`; truncated at `\endinput`.
fn extract_body(text: &str) -> &str {
    let mut body = text;
    if let Some(p) = body.find("\\begin{document}") {
        body = &body[p + "\\begin{document}".len()..];
        if let Some(e) = body.find("\\end{document}") {
            body = &body[..e];
        }
    } else if let Some(e) = body.find("\\end{document}") {
        body = &body[..e];
    }
    if let Some(e) = find_endinput(body) {
        body = &body[..e];
    }
    body
}

fn find_endinput(s: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(p) = s[from..].find("\\endinput") {
        let at = from + p;
        let after = at + "\\endinput".len();
        if !s
            .as_bytes()
            .get(after)
            .is_some_and(|c| c.is_ascii_alphabetic())
        {
            return Some(at);
        }
        from = after;
    }
    None
}

/// Reads a balanced `{...}` group starting at `pos` (which must be `{`). Returns
/// `(content_start, content_end, after)`.
fn read_group(s: &str, pos: usize) -> (usize, usize, usize) {
    read_balanced(s, pos, b'{', b'}')
}

fn read_balanced(s: &str, pos: usize, open: u8, close: u8) -> (usize, usize, usize) {
    let b = s.as_bytes();
    let mut depth = 0usize;
    let mut brace = 0usize;
    let mut i = pos;
    while i < b.len() {
        let c = b[i];
        if c == b'\\' {
            i += 2;
            continue;
        }
        if open != b'{' {
            if c == b'{' {
                brace += 1;
            } else if c == b'}' {
                brace = brace.saturating_sub(1);
            }
        }
        if brace == 0 || open == b'{' {
            if c == open {
                depth += 1;
            } else if c == close {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return (pos + 1, i, i + 1);
                }
            }
        }
        i += 1;
    }
    let end = b.len();
    ((pos + 1).min(end), end, end)
}

fn skip_ws(s: &str, mut i: usize) -> usize {
    let b = s.as_bytes();
    let mut newlines = 0;
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t' || b[i] == b'\n' || b[i] == b'\r') {
        if b[i] == b'\n' {
            newlines += 1;
            if newlines > 1 {
                break;
            }
        }
        i += 1;
    }
    i
}

/// Reads a mandatory argument at `i` (after optional whitespace): a group, a control sequence
/// or a single character. Returns `(content_range, after)`.
fn read_arg(s: &str, i: usize) -> Option<((usize, usize), usize)> {
    let j = skip_ws(s, i);
    let b = s.as_bytes();
    if j >= b.len() {
        return None;
    }
    match b[j] {
        b'{' => {
            let (a, e, after) = read_group(s, j);
            Some(((a, e), after))
        }
        b'\\' => {
            let mut k = j + 1;
            if k < b.len() && b[k].is_ascii_alphabetic() {
                while k < b.len() && (b[k].is_ascii_alphabetic() || b[k] == b'@') {
                    k += 1;
                }
            } else if k < b.len() {
                k += s[k..].chars().next().map_or(1, char::len_utf8);
            }
            Some(((j, k), k))
        }
        b'}' => None,
        _ => {
            let len = s[j..].chars().next().map_or(1, char::len_utf8);
            Some(((j, j + len), j + len))
        }
    }
}

/// Reads an optional `[...]` argument at `i` (after optional spaces).
fn read_opt(s: &str, i: usize) -> Option<((usize, usize), usize)> {
    let j = skip_ws(s, i);
    if s.as_bytes().get(j) == Some(&b'[') {
        let (a, e, after) = read_balanced(s, j, b'[', b']');
        Some(((a, e), after))
    } else {
        None
    }
}

/// Finds the matching `\end{env}` for an environment whose content starts at `from`
/// (handles nesting of the same environment). Returns `(content_end, after_end)`.
fn find_env_end(s: &str, from: usize, env: &str, nested: bool) -> (usize, usize) {
    let begin = format!("\\begin{{{env}}}");
    let end = format!("\\end{{{env}}}");
    let mut depth = 1usize;
    let mut pos = from;
    loop {
        let next_end = s[pos..].find(&end).map(|p| pos + p);
        let Some(e) = next_end else {
            return (s.len(), s.len());
        };
        if nested {
            let next_begin = s[pos..e].find(&begin).map(|p| pos + p);
            if let Some(b) = next_begin {
                depth += 1;
                pos = b + begin.len();
                continue;
            }
        }
        depth -= 1;
        if depth == 0 {
            return (e, e + end.len());
        }
        pos = e + end.len();
    }
}

/// Finds the closing delimiter of inline/display math starting at `from`; skips escaped chars.
fn find_math_close(s: &str, from: usize, close: &str) -> (usize, usize) {
    let b = s.as_bytes();
    let cb = close.as_bytes();
    let mut i = from;
    while i < b.len() {
        if b[i..].starts_with(cb) {
            return (i, i + cb.len());
        }
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        i += 1;
    }
    (b.len(), b.len())
}

// ---------------------------------------------------------------------------------------------
// Counter
// ---------------------------------------------------------------------------------------------

struct Project {
    root: PathBuf,
    root_str: String,
    root_canon: String,
    visited: HashSet<String>,
    cur_dir: PathBuf,
}

struct Counter {
    wc: WordCount,
    text_buf: String,
    header_buf: String,
    caption_buf: String,
    current_section: Option<usize>,
    pre_section_words: u32,
    depth: usize,
    project: Option<Project>,
}

impl Counter {
    fn new(project: Option<Project>) -> Self {
        Counter {
            wc: WordCount::default(),
            text_buf: String::new(),
            header_buf: String::new(),
            caption_buf: String::new(),
            current_section: None,
            pre_section_words: 0,
            depth: 0,
            project,
        }
    }

    fn buf(&mut self, dest: Dest) -> Option<&mut String> {
        match dest {
            Dest::Text => Some(&mut self.text_buf),
            Dest::Header => Some(&mut self.header_buf),
            Dest::Caption => Some(&mut self.caption_buf),
            Dest::Float => None,
        }
    }

    fn push_char(&mut self, dest: Dest, c: char) {
        if let Some(b) = self.buf(dest) {
            b.push(c);
        }
    }

    fn sep(&mut self, dest: Dest) {
        self.push_char(dest, ' ');
    }

    fn flush_text(&mut self) {
        if self.text_buf.is_empty() {
            return;
        }
        let (w, c) = count_words(&self.text_buf);
        self.text_buf.clear();
        self.wc.words += w;
        self.wc.characters += c;
        match self.current_section {
            Some(i) => {
                if let Some(s) = self.wc.sections.get_mut(i) {
                    s.words += w;
                }
            }
            None => self.pre_section_words += w,
        }
    }

    /// Processes `s` as content for `dest`.
    fn process(&mut self, s: &str, dest: Dest) {
        if self.depth >= MAX_DEPTH {
            return;
        }
        self.depth += 1;
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'\\' => i = self.command(s, i, dest).max(i + 1),
                b'$' => {
                    if b.get(i + 1) == Some(&b'$') {
                        let (_, after) = find_math_close(s, i + 2, "$$");
                        self.wc.math_display += 1;
                        i = after;
                    } else {
                        let (_, after) = find_math_close(s, i + 1, "$");
                        self.wc.math_inline += 1;
                        i = after;
                    }
                    self.sep(dest);
                }
                b'{' | b'}' => i += 1,
                b'%' => {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                }
                b'~' | b'&' | b'#' | b'^' | b'_' => {
                    self.sep(dest);
                    i += 1;
                }
                c if c < 0x80 => {
                    self.push_char(dest, c as char);
                    i += 1;
                }
                _ => {
                    let ch = s[i..].chars().next().unwrap_or(' ');
                    self.push_char(dest, ch);
                    i += ch.len_utf8();
                }
            }
        }
        self.depth -= 1;
    }

    /// Processes a sub-range with a (possibly different) destination.
    fn process_range(&mut self, s: &str, range: (usize, usize), dest: Dest) {
        if let Some(sub) = s.get(range.0..range.1) {
            self.process(sub, dest);
        }
    }

    /// Counts the words of `range` processed as a heading/caption; returns (words, text).
    fn process_isolated(&mut self, s: &str, range: (usize, usize), dest: Dest) -> (u32, String) {
        let saved = std::mem::take(match dest {
            Dest::Header => &mut self.header_buf,
            _ => &mut self.caption_buf,
        });
        self.process_range(s, range, dest);
        let buf = std::mem::replace(
            match dest {
                Dest::Header => &mut self.header_buf,
                _ => &mut self.caption_buf,
            },
            saved,
        );
        let (w, c) = count_words(&buf);
        self.wc.characters += c;
        (w, collapse_ws(&buf))
    }

    /// Handles a backslash at `i`; returns the position after the command and its arguments.
    fn command(&mut self, s: &str, i: usize, dest: Dest) -> usize {
        let b = s.as_bytes();
        let start = i + 1;
        if start >= b.len() {
            return b.len();
        }
        if !b[start].is_ascii_alphabetic() && b[start] != b'@' {
            // control symbol
            let ch = s[start..].chars().next().unwrap_or(' ');
            let after = start + ch.len_utf8();
            return match ch {
                '(' => {
                    let (_, a) = find_math_close(s, after, "\\)");
                    self.wc.math_inline += 1;
                    self.sep(dest);
                    a
                }
                '[' => {
                    let (_, a) = find_math_close(s, after, "\\]");
                    self.wc.math_display += 1;
                    self.sep(dest);
                    a
                }
                '\'' | '"' | '`' | '^' | '~' | '=' | '.' | '-' => after,
                '\\' => {
                    self.sep(dest);
                    let mut a = after;
                    if b.get(a) == Some(&b'*') {
                        a += 1;
                    }
                    if b.get(a) == Some(&b'[') {
                        a = read_balanced(s, a, b'[', b']').2;
                    }
                    a
                }
                _ => {
                    self.sep(dest);
                    after
                }
            };
        }
        let mut j = start;
        while j < b.len() && (b[j].is_ascii_alphabetic() || b[j] == b'@') {
            j += 1;
        }
        let name = &s[start..j];
        let mut pos = j;
        if b.get(pos) == Some(&b'*') {
            pos += 1;
        }

        // letters and accents (join with the surrounding word)
        let letter = match name {
            "ss" => Some('ß'),
            "o" => Some('ø'),
            "O" => Some('Ø'),
            "ae" => Some('æ'),
            "AE" => Some('Æ'),
            "oe" => Some('œ'),
            "OE" => Some('Œ'),
            "aa" => Some('å'),
            "AA" => Some('Å'),
            "l" => Some('ł'),
            "L" => Some('Ł'),
            "i" => Some('ı'),
            "j" => Some('ȷ'),
            _ => None,
        };
        if let Some(c) = letter {
            self.push_char(dest, c);
            // a control word swallows following spaces; `{}` ends it
            let mut p = j;
            while p < b.len() && b[p] == b' ' {
                p += 1;
            }
            if s[p..].starts_with("{}") {
                p += 2;
            }
            return p;
        }
        if matches!(name, "c" | "v" | "u" | "H" | "d" | "b" | "t" | "r" | "k") {
            let mut p = j;
            while p < b.len() && b[p] == b' ' {
                p += 1;
            }
            return p;
        }

        if let Some(level) = section_level(name) {
            return self.section(s, pos, dest, level);
        }
        match name {
            "begin" => return self.begin_env(s, j, dest),
            "end" => {
                self.sep(dest);
                return read_arg(s, j).map_or(j, |(_, a)| a);
            }
            "verb" | "lstinline" | "mintinline" | "Verb" => {
                self.sep(dest);
                return skip_verb(s, pos, name);
            }
            "input" | "include" | "subfile" | "includefrom" | "subincludefrom" | "import"
            | "subimport" | "inputfrom" | "subinputfrom" => {
                self.sep(dest);
                return self.include(s, pos, name, dest);
            }
            "def"
            | "gdef"
            | "edef"
            | "xdef"
            | "let"
            | "newcommand"
            | "renewcommand"
            | "providecommand"
            | "DeclareRobustCommand"
            | "newenvironment"
            | "renewenvironment"
            | "NewDocumentCommand"
            | "RenewDocumentCommand"
            | "ProvideDocumentCommand"
            | "DeclareDocumentCommand"
            | "NewDocumentEnvironment"
            | "RenewDocumentEnvironment" => {
                self.sep(dest);
                return skip_definition(s, pos, name);
            }
            "ensuremath" => {
                self.wc.math_inline += 1;
                self.sep(dest);
                return read_arg(s, pos).map_or(pos, |(_, a)| a);
            }
            "cmidrule" => {
                let mut p = skip_ws(s, pos);
                if b.get(p) == Some(&b'[') {
                    p = read_balanced(s, p, b'[', b']').2;
                }
                if b.get(p) == Some(&b'(') {
                    p = read_balanced(s, p, b'(', b')').2;
                }
                return read_arg(s, p).map_or(p, |(_, a)| a);
            }
            // inline formatting doesn't break words: it\textsc{al}ic is one word
            "textbf" | "textit" | "emph" | "textsc" | "texttt" | "textrm" | "textsf" | "textsl"
            | "textup" | "textmd" | "textnormal" | "underline" | "mbox" | "text"
            | "textsuperscript" | "textsubscript" => return pos,
            _ => {}
        }
        self.sep(dest);
        if let Some(spec) = ARG_SPECS.get(name) {
            return self.apply_spec(s, pos, spec, dest);
        }
        // Unknown command: arguments are processed as normal text; an optional argument that
        // directly follows is skipped.
        if b.get(pos) == Some(&b'[') {
            pos = read_balanced(s, pos, b'[', b']').2;
        }
        pos
    }

    fn apply_spec(&mut self, s: &str, mut pos: usize, spec: &str, dest: Dest) -> usize {
        let n = spec.len();
        for (k, c) in spec.chars().enumerate() {
            match c {
                'o' => {
                    if let Some((_, a)) = read_opt(s, pos) {
                        pos = a;
                    }
                }
                'O' => {
                    if let Some((r, a)) = read_opt(s, pos) {
                        self.process_range(s, r, dest);
                        self.sep(dest);
                        pos = a;
                    }
                }
                'i' => match read_arg(s, pos) {
                    Some((_, a)) => pos = a,
                    None => return pos,
                },
                't' => {
                    if k + 1 == n {
                        // continue linearly: the group's content is ordinary text
                        return pos;
                    }
                    match read_arg(s, pos) {
                        Some((r, a)) => {
                            self.process_range(s, r, dest);
                            pos = a;
                        }
                        None => return pos,
                    }
                }
                'c' => match read_arg(s, pos) {
                    Some((r, a)) => {
                        if dest != Dest::Header {
                            let (w, _) = self.process_isolated(s, r, Dest::Caption);
                            self.wc.caption_words += w;
                        }
                        pos = a;
                    }
                    None => return pos,
                },
                'h' => match read_arg(s, pos) {
                    Some((r, a)) => {
                        if dest == Dest::Text {
                            let (w, _) = self.process_isolated(s, r, Dest::Header);
                            self.wc.header_words += w;
                            self.wc.headers += 1;
                        }
                        pos = a;
                    }
                    None => return pos,
                },
                _ => {}
            }
        }
        pos
    }

    fn section(&mut self, s: &str, mut pos: usize, dest: Dest, level: u8) -> usize {
        if let Some((_, a)) = read_opt(s, pos) {
            pos = a;
        }
        let Some((r, after)) = read_arg(s, pos) else {
            return pos;
        };
        match dest {
            Dest::Text => {
                self.flush_text();
                let (w, title) = self.process_isolated(s, r, Dest::Header);
                self.wc.header_words += w;
                self.wc.headers += 1;
                self.wc.sections.push(SectionCount {
                    title,
                    level,
                    words: 0,
                });
                self.current_section = Some(self.wc.sections.len() - 1);
            }
            Dest::Float => {}
            other => self.process_range(s, r, other),
        }
        after
    }

    fn begin_env(&mut self, s: &str, j: usize, dest: Dest) -> usize {
        let Some(((a, e), after)) = read_arg(s, j) else {
            return j;
        };
        let env = s.get(a..e).unwrap_or("").trim().to_string();
        self.sep(dest);
        if env == "math" {
            self.wc.math_inline += 1;
            return find_env_end(s, after, &env, false).1;
        }
        if DISPLAY_MATH_ENVS.contains(&env.as_str()) {
            self.wc.math_display += 1;
            return find_env_end(s, after, &env, true).1;
        }
        if SKIPPED_ENVS.contains(&env.as_str()) {
            return find_env_end(s, after, &env, false).1;
        }
        if FLOAT_ENVS.contains(&env.as_str()) {
            self.wc.floats += 1;
            let (content_end, end_after) = find_env_end(s, after, &env, true);
            let inner_start = after.min(content_end);
            self.process_range(s, (inner_start, content_end), Dest::Float);
            return end_after;
        }
        let spec = env_args(&env);
        if spec.is_empty() {
            after
        } else {
            self.apply_spec(s, after, spec, dest)
        }
    }

    fn include(&mut self, s: &str, pos: usize, name: &str, dest: Dest) -> usize {
        let b = s.as_bytes();
        let two_args = matches!(
            name,
            "import"
                | "subimport"
                | "inputfrom"
                | "subinputfrom"
                | "includefrom"
                | "subincludefrom"
        );
        let (dir, file, after) = if two_args {
            let Some((r1, a1)) = read_arg(s, pos) else {
                return pos;
            };
            let Some((r2, a2)) = read_arg(s, a1) else {
                return a1;
            };
            (
                Some(s[r1.0..r1.1].trim().to_string()),
                s[r2.0..r2.1].trim().to_string(),
                a2,
            )
        } else {
            let p = skip_ws(s, pos);
            if b.get(p) == Some(&b'{') {
                let (a, e, after) = read_group(s, p);
                (None, s[a..e].trim().to_string(), after)
            } else if name == "input" {
                // TeX primitive syntax: \input file
                let mut q = p;
                while q < b.len()
                    && !b[q].is_ascii_whitespace()
                    && b[q] != b'\\'
                    && b[q] != b'{'
                    && b[q] != b'}'
                {
                    q += 1;
                }
                (None, s[p..q].to_string(), q)
            } else {
                return pos;
            }
        };
        if file.is_empty() || self.project.is_none() {
            return after;
        }
        if let Some(path) = self.resolve(dir.as_deref(), &file, name) {
            self.visit_file(&path, dest);
        }
        after
    }

    fn resolve(&self, dir: Option<&str>, file: &str, cmd: &str) -> Option<PathBuf> {
        let p = self.project.as_ref()?;
        let file = file.trim_matches('"');
        let mut bases: Vec<PathBuf> = Vec::new();
        match (cmd, dir) {
            ("subimport" | "subinputfrom" | "subincludefrom", Some(d)) => {
                bases.push(p.cur_dir.join(d))
            }
            (_, Some(d)) => {
                let dp = Path::new(d);
                if dp.is_absolute() {
                    bases.push(dp.to_path_buf());
                } else {
                    bases.push(p.root.join(d));
                    bases.push(p.cur_dir.join(d));
                }
            }
            (_, None) => {
                bases.push(p.root.clone());
                bases.push(p.cur_dir.clone());
            }
        }
        let fp = Path::new(file);
        for base in bases {
            let cand = if fp.is_absolute() {
                fp.to_path_buf()
            } else {
                base.join(fp)
            };
            let with_tex = PathBuf::from(format!("{}.tex", cand.to_string_lossy()));
            for c in [cand, with_tex] {
                if c.is_file() {
                    // Prevent path traversal (\input{../../...}, absolute paths, or symlinks outside project root).
                    let check = std::fs::canonicalize(&c)
                        .map(|p| pathutil::normalize_path(&p))
                        .unwrap_or_else(|_| pathutil::abs_dir(&c));
                    if pathutil::strip_root(&check, &p.root_canon).is_some() {
                        return Some(c);
                    }
                }
            }
        }
        None
    }

    fn visit_file(&mut self, path: &Path, dest: Dest) {
        let Some(p) = self.project.as_mut() else {
            return;
        };
        if p.visited.len() >= MAX_FILES || self.depth >= MAX_DEPTH {
            return;
        }
        let canon = std::fs::canonicalize(path)
            .map(|c| pathutil::normalize_path(&c))
            .unwrap_or_else(|_| pathutil::abs_dir(path));
        if !p.visited.insert(pathutil::key(&canon)) {
            return;
        }
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let norm = pathutil::abs_dir(path);
        let rel = pathutil::strip_root(&norm, &p.root_str)
            .or_else(|| pathutil::strip_root(&canon, &p.root_str))
            .map(str::to_string)
            .unwrap_or(norm);
        self.wc.files.push(rel);
        let new_dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| p.root.clone());
        let old_dir = std::mem::replace(&mut p.cur_dir, new_dir);
        let stripped = strip_comments(&text);
        let body = extract_body(&stripped);
        if self.wc.files.len() == 1 {
            self.preamble_title(&stripped);
        }
        self.process(body, dest);
        if let Some(p) = self.project.as_mut() {
            p.cur_dir = old_dir;
        }
    }

    /// Like texcount, counts a `\title{...}` given in the preamble as a heading.
    fn preamble_title(&mut self, text: &str) {
        let Some(begin) = text.find("\\begin{document}") else {
            return;
        };
        let pre = &text[..begin];
        let mut from = 0;
        while let Some(p) = pre[from..].find("\\title") {
            let after = from + p + "\\title".len();
            if !pre
                .as_bytes()
                .get(after)
                .is_some_and(|c| c.is_ascii_alphabetic())
            {
                self.apply_spec(pre, after, "oh", Dest::Text);
                return;
            }
            from = after;
        }
    }

    fn finish(mut self) -> WordCount {
        self.flush_text();
        if self.pre_section_words > 0 {
            self.wc.sections.insert(
                0,
                SectionCount {
                    title: PREAMBLE_SECTION_TITLE.to_string(),
                    level: 0,
                    words: self.pre_section_words,
                },
            );
        }
        self.wc
    }
}

/// Skips `\verb|...|`-like inline verbatim (or a braced argument for `\lstinline{...}`).
fn skip_verb(s: &str, mut pos: usize, name: &str) -> usize {
    let b = s.as_bytes();
    if name == "mintinline" {
        // \mintinline[opts]{lang}{code} or \mintinline{lang}|code|
        if let Some((_, a)) = read_opt(s, pos) {
            pos = a;
        }
        if let Some((_, a)) = read_arg(s, pos) {
            pos = a;
        }
    } else if name == "lstinline" {
        if let Some((_, a)) = read_opt(s, pos) {
            pos = a;
        }
    }
    let Some(&d) = b.get(pos) else { return pos };
    if d == b'{' {
        return read_group(s, pos).2;
    }
    if !d.is_ascii() {
        return pos;
    }
    match b[pos + 1..].iter().position(|&c| c == d || c == b'\n') {
        Some(p) => pos + 1 + p + 1,
        None => b.len(),
    }
}

/// Skips a macro or environment definition including its body.
fn skip_definition(s: &str, mut pos: usize, name: &str) -> usize {
    let b = s.as_bytes();
    match name {
        "def" | "gdef" | "edef" | "xdef" => {
            // \def\name<params>{body}
            if let Some((_, a)) = read_arg(s, pos) {
                pos = a;
            }
            while pos < b.len() && b[pos] != b'{' {
                pos += 1;
            }
            if pos < b.len() {
                pos = read_group(s, pos).2;
            }
            pos
        }
        "let" => {
            // \let\a\b or \let\a=\b
            if let Some((_, a)) = read_arg(s, pos) {
                pos = a;
            }
            let p = skip_ws(s, pos);
            let p = if b.get(p) == Some(&b'=') { p + 1 } else { p };
            read_arg(s, p).map_or(p, |(_, a)| a)
        }
        "newenvironment" | "renewenvironment" => {
            if let Some((_, a)) = read_arg(s, pos) {
                pos = a;
            }
            while let Some((_, a)) = read_opt(s, pos) {
                pos = a;
            }
            for _ in 0..2 {
                if let Some((_, a)) = read_arg(s, pos) {
                    pos = a;
                }
            }
            pos
        }
        "NewDocumentCommand"
        | "RenewDocumentCommand"
        | "ProvideDocumentCommand"
        | "DeclareDocumentCommand" => {
            for _ in 0..3 {
                if let Some((_, a)) = read_arg(s, pos) {
                    pos = a;
                }
            }
            pos
        }
        "NewDocumentEnvironment" | "RenewDocumentEnvironment" => {
            for _ in 0..4 {
                if let Some((_, a)) = read_arg(s, pos) {
                    pos = a;
                }
            }
            pos
        }
        _ => {
            // \newcommand{\name}[n][default]{body}
            if let Some((_, a)) = read_arg(s, pos) {
                pos = a;
            }
            while let Some((_, a)) = read_opt(s, pos) {
                pos = a;
            }
            read_arg(s, pos).map_or(pos, |(_, a)| a)
        }
    }
}

/// Counts words in a LaTeX snippet or document (no file inclusion).
pub fn count_text(text: &str) -> WordCount {
    let mut c = Counter::new(None);
    let stripped = strip_comments(text);
    let body = extract_body(&stripped);
    c.preamble_title(&stripped);
    c.process(body, Dest::Text);
    c.finish()
}

/// Counts words in a project starting from `main_file` (absolute, or relative to `root`),
/// following `\input`, `\include`, `\subfile`, `\import` and `\subimport` recursively.
pub fn count_project(root: &Path, main_file: &Path) -> Result<WordCount> {
    let main = if main_file.is_absolute() {
        main_file.to_path_buf()
    } else {
        root.join(main_file)
    };
    if !main.is_file() {
        // try with .tex appended
        let alt = PathBuf::from(format!("{}.tex", main.to_string_lossy()));
        if !alt.is_file() {
            std::fs::metadata(&main)
                .with_context(|| format!("main file {} not found", main.display()))?;
        }
    }
    let main = if main.is_file() {
        main
    } else {
        PathBuf::from(format!("{}.tex", main.to_string_lossy()))
    };
    let root_abs = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let root_str = pathutil::abs_dir(&root_abs);
    let root_canon = std::fs::canonicalize(&root_abs)
        .map(|p| pathutil::normalize_path(&p))
        .unwrap_or_else(|_| root_str.clone());
    let project = Project {
        root_str,
        root_canon,
        cur_dir: main
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root_abs.clone()),
        root: root_abs,
        visited: HashSet::new(),
    };
    let mut c = Counter::new(Some(project));
    c.visit_file(&main, Dest::Text);
    Ok(c.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_basic() {
        assert_eq!(
            count_words("Hello, world! It's a self-consistent e.g. test 3.14."),
            (8, 37)
        );
        assert_eq!(count_words("漢字テスト"), (5, 5));
    }

    #[test]
    fn simple_document() {
        let doc = r#"\documentclass{article}
\usepackage{amsmath} % preamble words are ignored
\title{Ignored Title}
\begin{document}
\section{Introduction}
This is \textbf{bold} and \emph{emphasised} text. % comment here
See \cite{key} and Figure~\ref{fig:a}. Math $x+y$ and
\begin{equation} E = mc^2 \end{equation}
\begin{figure}
  \centering
  \includegraphics[width=3cm]{fig}
  \caption{A nice caption.}
  \label{fig:a}
\end{figure}
\subsection{Second part}
Na\"ive Stra\ss e.
\begin{verbatim}
not counted words here
\end{verbatim}
\end{document}"#;
        let wc = count_text(doc);
        // "This is bold and emphasised text. See and Figure . Math and" = 11
        // "Naive Strasse" = 2
        assert_eq!(wc.words, 13, "{wc:?}");
        assert_eq!(wc.header_words, 5); // includes the preamble title (texcount does too)
        assert_eq!(wc.caption_words, 3);
        assert_eq!(wc.headers, 3);
        assert_eq!(wc.floats, 1);
        assert_eq!(wc.math_inline, 1);
        assert_eq!(wc.math_display, 1);
        assert_eq!(wc.sections.len(), 2);
        assert_eq!(wc.sections[0].title, "Introduction");
        assert_eq!(wc.sections[0].level, 2);
        assert_eq!(wc.sections[0].words, 11);
        assert_eq!(wc.sections[1].words, 2);
    }

    #[test]
    fn comment_joins_lines() {
        assert_eq!(count_text("foo%\n   bar").words, 1);
        assert_eq!(count_text("100\\% sure").words, 2);
    }

    #[test]
    fn percent_inside_verbatim_and_inline_code_does_not_eat_closing_tag() {
        let doc = "\\begin{document}\nBefore \\begin{verbatim}\n% \\end{verbatim} comment\n\\end{verbatim} after one two.\nInline \\lstinline|100% ok| three four.\n\\end{document}";
        let wc = count_text(doc);
        assert!(wc.words >= 6, "words after verbatim/% must be counted: {wc:?}");
    }

    #[test]
    fn count_project_blocks_path_traversal_includes() {
        let base = std::env::temp_dir().join(format!(
            "vt_wc_escape_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let proj = base.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(base.join("secret.tex"), "secret words outside project root").unwrap();
        let main = proj.join("main.tex");
        std::fs::write(
            &main,
            "\\documentclass{article}\n\\begin{document}\nInside words.\n\\input{../secret}\n\\end{document}\n",
        )
        .unwrap();
        let wc = count_project(&proj, &main).unwrap();
        assert_eq!(wc.words, 2, "must not include words from outside project root: {wc:?}");
        assert_eq!(wc.files.len(), 1, "{:?}", wc.files);
        let _ = std::fs::remove_dir_all(&base);
    }
}
