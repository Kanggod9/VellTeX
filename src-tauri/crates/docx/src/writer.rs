//! LaTeX -> DOCX (built-in writer).
//!
//! Pipeline: tokenize (comments, verbatim, `\begin`/`\end`) -> expand user macros
//! (`\newcommand`, `\def`, `\newenvironment`, ...) -> parse into a small document model
//! (paragraphs, tables, footnotes, images, equations) -> serialise a WordprocessingML package.
//! The writer never panics on odd input: unknown constructs keep their text and add a warning.

use crate::tex2omml::{self, esc};
use crate::{ExportInput, ExportReport};
use anyhow::Context as _;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Text width in inches (Letter paper with 1.25" side margins, or A4 with matching margins).
const TEXT_W_IN: f64 = 6.0;
/// Text width in twips.
const TW: i32 = 8640;
const EMU_IN: f64 = 914_400.0;

/// Convert and write the `.docx` to `out`.
pub fn convert(input: &ExportInput, out: &Path) -> anyhow::Result<ExportReport> {
    let (bytes, warnings) = build(input)?;
    if let Some(dir) = out.parent() {
        if !dir.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    std::fs::write(out, bytes).with_context(|| format!("could not write {}", out.display()))?;
    Ok(ExportReport { warnings })
}

/// Convert to the bytes of a `.docx` package plus warnings (nothing is written to disk).
pub fn build(input: &ExportInput) -> anyhow::Result<(Vec<u8>, Vec<String>)> {
    let mut c = Conv::new(input);
    let blocks = c.run();
    let parts = c.package(&blocks);
    let bytes = zip_parts(&parts)?;
    Ok((bytes, c.final_warnings()))
}

fn zip_parts(parts: &[(String, Vec<u8>)]) -> anyhow::Result<Vec<u8>> {
    let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in parts {
        zw.start_file(name.as_str(), opts)?;
        zw.write_all(data)?;
    }
    Ok(zw.finish()?.into_inner())
}

// =============================================================================================
// Tokens

#[derive(Debug, Clone, PartialEq)]
struct VerbEnv {
    name: String,
    opts: String,
    body: String,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Cmd(String),
    Ch(char),
    Open,
    Close,
    Space,
    Par,
    Param(u8),
    /// Raw text: `\verb` contents, `\url{}`/`\href{}` first argument.
    Verb(String),
    Begin(String),
    End(String),
    VerbEnv(Box<VerbEnv>),
}

const VERB_ENVS: &[&str] = &[
    "verbatim", "verbatim*", "Verbatim", "Verbatim*", "BVerbatim", "LVerbatim", "lstlisting", "minted", "comment",
    "spverbatim",
];

fn skip_ws_after_cmd(c: &[char], i: usize) -> usize {
    let n = c.len();
    let mut k = i;
    while k < n && (c[k] == ' ' || c[k] == '\t') {
        k += 1;
    }
    if k < n && (c[k] == '\n' || c[k] == '\r') {
        let mut m = k + 1;
        if c[k] == '\r' && m < n && c[m] == '\n' {
            m += 1;
        }
        while m < n && (c[m] == ' ' || c[m] == '\t' || c[m] == '\r') {
            m += 1;
        }
        if m >= n || c[m] == '\n' {
            return k; // blank line follows: leave it for the paragraph break
        }
        return m;
    }
    k
}

/// Read a balanced `{...}` starting at `c[i] == '{'`; returns (content, index after `}`).
fn raw_group(c: &[char], i: usize) -> (String, usize) {
    let mut depth = 0;
    let mut k = i;
    while k < c.len() {
        match c[k] {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return (c[i + 1..k].iter().collect(), k + 1);
                }
            }
            '\\' => k += 1,
            _ => {}
        }
        k += 1;
    }
    (c[(i + 1).min(c.len())..].iter().collect(), c.len())
}

fn raw_bracket(c: &[char], i: usize) -> (String, usize) {
    let mut depth = 0;
    let mut k = i + 1;
    while k < c.len() {
        match c[k] {
            '{' => depth += 1,
            '}' => depth -= 1,
            ']' if depth <= 0 => return (c[i + 1..k].iter().collect(), k + 1),
            _ => {}
        }
        k += 1;
    }
    (c[(i + 1).min(c.len())..].iter().collect(), c.len())
}

fn tokenize(src: &str) -> Vec<Tok> {
    let c: Vec<char> = src.chars().collect();
    let n = c.len();
    let mut out: Vec<Tok> = Vec::with_capacity(n / 2);
    let mut i = 0;
    while i < n {
        let ch = c[i];
        match ch {
            '\\' => {
                if i + 1 >= n {
                    out.push(Tok::Ch('\\'));
                    i += 1;
                    continue;
                }
                let nx = c[i + 1];
                if !nx.is_ascii_alphabetic() {
                    out.push(Tok::Cmd(nx.to_string()));
                    i += 2;
                    continue;
                }
                let mut j = i + 1;
                while j < n && (c[j].is_ascii_alphabetic() || c[j] == '@') {
                    j += 1;
                }
                let name: String = c[i + 1..j].iter().collect();
                i = j;
                match name.as_str() {
                    "verb" | "lstinline" | "mintinline" => {
                        if name == "mintinline" {
                            while i < n && (c[i] == ' ' || c[i] == '\t') {
                                i += 1;
                            }
                            if i < n && c[i] == '[' {
                                i = raw_bracket(&c, i).1;
                            }
                            while i < n && (c[i] == ' ' || c[i] == '\t') {
                                i += 1;
                            }
                            if i < n && c[i] == '{' {
                                i = raw_group(&c, i).1;
                            }
                            while i < n && (c[i] == ' ' || c[i] == '\t') {
                                i += 1;
                            }
                        }
                        if name == "lstinline" {
                            while i < n && (c[i] == ' ' || c[i] == '\t') {
                                i += 1;
                            }
                            if i < n && c[i] == '[' {
                                i = raw_bracket(&c, i).1;
                            }
                            while i < n && (c[i] == ' ' || c[i] == '\t') {
                                i += 1;
                            }
                        }
                        if i < n && c[i] == '*' {
                            i += 1;
                        }
                        if i >= n {
                            out.push(Tok::Cmd(name));
                            continue;
                        }
                        let d = c[i];
                        let body: String = if d == '{' {
                            let mut depth = 1usize;
                            let mut k = i + 1;
                            while k < n && c[k] != '\n' {
                                match c[k] {
                                    '{' => depth += 1,
                                    '}' => {
                                        depth -= 1;
                                        if depth == 0 {
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                                k += 1;
                            }
                            let b = c[i + 1..k.min(n)].iter().collect();
                            i = (k + 1).min(n);
                            b
                        } else {
                            let mut k = i + 1;
                            while k < n && c[k] != d && c[k] != '\n' {
                                k += 1;
                            }
                            let b = c[i + 1..k.min(n)].iter().collect();
                            i = (k + 1).min(n);
                            b
                        };
                        out.push(Tok::Cmd("verb".into()));
                        out.push(Tok::Verb(body));
                    }
                    "begin" | "end" => {
                        let mut k = i;
                        while k < n && (c[k] == ' ' || c[k] == '\t') {
                            k += 1;
                        }
                        let mut done = false;
                        if k < n && c[k] == '{' {
                            let mut m = k + 1;
                            while m < n && m < k + 64 && (c[m].is_alphanumeric() || matches!(c[m], '*' | '@' | '-' | '_' | ' ')) {
                                m += 1;
                            }
                            if m < n && c[m] == '}' {
                                let env: String = c[k + 1..m].iter().collect::<String>().trim().to_string();
                                i = m + 1;
                                done = true;
                                if name == "begin" && VERB_ENVS.contains(&env.as_str()) {
                                    let mut opts = String::new();
                                    if i < n && c[i] == '[' {
                                        let (o, e) = raw_bracket(&c, i);
                                        opts = o;
                                        i = e;
                                    }
                                    if env == "minted" && i < n && c[i] == '{' {
                                        let (o, e) = raw_group(&c, i);
                                        opts = if opts.is_empty() { o } else { format!("{o},{opts}") };
                                        i = e;
                                    }
                                    // skip the rest of the \begin line if blank
                                    let mut k2 = i;
                                    while k2 < n && (c[k2] == ' ' || c[k2] == '\t' || c[k2] == '\r') {
                                        k2 += 1;
                                    }
                                    if k2 < n && c[k2] == '\n' {
                                        i = k2 + 1;
                                    }
                                    let pat: Vec<char> = format!("\\end{{{env}}}").chars().collect();
                                    let mut p = i;
                                    let mut found = None;
                                    while p + pat.len() <= n {
                                        if c[p] == '\\' && c[p..p + pat.len()] == pat[..] {
                                            found = Some(p);
                                            break;
                                        }
                                        p += 1;
                                    }
                                    let end = found.unwrap_or(n);
                                    let mut body: String = c[i..end].iter().collect();
                                    // drop trailing whitespace-only last line
                                    while body.ends_with(' ') || body.ends_with('\t') || body.ends_with('\r') {
                                        body.pop();
                                    }
                                    if body.ends_with('\n') {
                                        body.pop();
                                    }
                                    i = if found.is_some() { end + pat.len() } else { n };
                                    if env != "comment" {
                                        out.push(Tok::VerbEnv(Box::new(VerbEnv { name: env, opts, body })));
                                    }
                                } else if name == "begin" {
                                    out.push(Tok::Begin(env));
                                } else {
                                    out.push(Tok::End(env));
                                }
                            }
                        }
                        if !done {
                            out.push(Tok::Cmd(name));
                            i = skip_ws_after_cmd(&c, i);
                        }
                    }
                    "url" | "href" | "path" | "nolinkurl" => {
                        out.push(Tok::Cmd(name));
                        let mut k = i;
                        while k < n && (c[k] == ' ' || c[k] == '\t') {
                            k += 1;
                        }
                        if k < n && c[k] == '{' {
                            let (s, e) = raw_group(&c, k);
                            let has_macro_param = s.as_bytes().windows(2).any(|w| w[0] == b'#' && (b'1'..=b'9').contains(&w[1]));
                            if has_macro_param {
                                i = skip_ws_after_cmd(&c, i);
                            } else {
                                out.push(Tok::Verb(s));
                                i = e;
                            }
                        } else {
                            i = skip_ws_after_cmd(&c, i);
                        }
                    }
                    _ => {
                        out.push(Tok::Cmd(name));
                        i = skip_ws_after_cmd(&c, i);
                    }
                }
            }
            '%' => {
                while i < n && c[i] != '\n' {
                    i += 1;
                }
                if i < n {
                    i += 1;
                    while i < n && (c[i] == ' ' || c[i] == '\t' || c[i] == '\r') {
                        i += 1;
                    }
                    if i < n && c[i] == '\n' {
                        out.push(Tok::Par);
                        while i < n && c[i].is_whitespace() {
                            i += 1;
                        }
                    }
                }
            }
            '{' => {
                out.push(Tok::Open);
                i += 1;
            }
            '}' => {
                out.push(Tok::Close);
                i += 1;
            }
            '#' => {
                if i + 1 < n && c[i + 1].is_ascii_digit() && c[i + 1] != '0' {
                    out.push(Tok::Param(c[i + 1] as u8 - b'0'));
                    i += 2;
                } else {
                    out.push(Tok::Ch('#'));
                    i += 1;
                }
            }
            c0 if c0.is_whitespace() => {
                let mut nl = 0;
                while i < n && c[i].is_whitespace() {
                    if c[i] == '\n' {
                        nl += 1;
                    }
                    i += 1;
                }
                if nl >= 2 {
                    if out.last() == Some(&Tok::Space) {
                        out.pop();
                    }
                    if out.last() != Some(&Tok::Par) {
                        out.push(Tok::Par);
                    }
                } else if !matches!(out.last(), Some(Tok::Space) | Some(Tok::Par)) {
                    out.push(Tok::Space);
                }
            }
            _ => {
                out.push(Tok::Ch(ch));
                i += 1;
            }
        }
    }
    out
}

/// Tokens back to LaTeX source (used for math, which goes through `tex2omml`).
fn detok(toks: &[Tok]) -> String {
    let mut s = String::new();
    for (k, t) in toks.iter().enumerate() {
        match t {
            Tok::Cmd(n) => {
                s.push('\\');
                s.push_str(n);
                if n.chars().all(|c| c.is_ascii_alphabetic() || c == '@')
                    && matches!(toks.get(k + 1), Some(Tok::Ch(c)) if c.is_alphabetic())
                {
                    s.push(' ');
                }
            }
            Tok::Ch(c) => s.push(*c),
            Tok::Open => s.push('{'),
            Tok::Close => s.push('}'),
            Tok::Space | Tok::Par => s.push(' '),
            Tok::Param(n) => {
                s.push('#');
                s.push((b'0' + n) as char);
            }
            Tok::Verb(v) => {
                s.push('{');
                s.push_str(v);
                s.push('}');
            }
            Tok::Begin(n) => {
                s.push_str("\\begin{");
                s.push_str(n);
                s.push('}');
            }
            Tok::End(n) => {
                s.push_str("\\end{");
                s.push_str(n);
                s.push('}');
            }
            Tok::VerbEnv(v) => s.push_str(&v.body),
        }
    }
    s
}

/// Plain characters of a token list (for keys, labels, numbers, paths).
fn plain(toks: &[Tok]) -> String {
    let mut s = String::new();
    for t in toks {
        match t {
            Tok::Ch(c) => s.push(*c),
            Tok::Space | Tok::Par => s.push(' '),
            Tok::Verb(v) => s.push_str(v),
            Tok::Cmd(n) if n.len() == 1 && !n.chars().all(|c| c.is_ascii_alphabetic()) => s.push_str(n),
            _ => {}
        }
    }
    s
}

// =============================================================================================
// Macro expansion

const MAX_EXPAND_TOKENS: usize = 2_000_000;

struct Macro {
    nargs: usize,
    default: Option<Vec<Tok>>,
    body: Vec<Tok>,
    /// Snapshot of a non-macro command via `\let`: emit directly to `out` without re-expanding.
    raw_builtin: Option<String>,
}

struct EnvDef {
    nargs: usize,
    default: Option<Vec<Tok>>,
    begin: Vec<Tok>,
    end: Vec<Tok>,
}

/// Commands whose user (re)definitions are ignored: the converter handles them natively.
const PROTECTED: &[&str] = &[
    "maketitle", "section", "subsection", "subsubsection", "chapter", "part", "paragraph", "subparagraph", "caption",
    "captionof", "cite", "citep", "citet", "footnote", "footnotetext", "footnotemark", "item", "label", "ref", "eqref",
    "includegraphics", "graphicspath", "emph", "textbf", "textit", "textsl", "textup", "textmd", "texttt", "textsc",
    "textsf", "textrm", "textsuperscript", "textsubscript", "textcolor", "color", "definecolor", "underline", "uline",
    "uuline", "uwave", "sout", "st", "xout", "hl", "highlight", "enquote", "textquote", "verb", "title", "author",
    "date", "subtitle", "and", "thanks", "today", "url", "href", "nolinkurl", "path", "begin", "end", "bibliography",
    "printbibliography", "tableofcontents", "appendix", "newpage", "clearpage", "setcounter", "newtheorem",
    "numberwithin", "counterwithin", "lstinputlisting", "inputminted", "VerbatimInput", "LaTeX", "TeX",
];

fn st_skip_space(stack: &mut Vec<Tok>) {
    while matches!(stack.last(), Some(Tok::Space)) {
        stack.pop();
    }
}

fn st_group(stack: &mut Vec<Tok>) -> Vec<Tok> {
    st_skip_space(stack);
    match stack.pop() {
        Some(Tok::Open) => {
            let mut depth = 1;
            let mut v = Vec::new();
            while let Some(t) = stack.pop() {
                match t {
                    Tok::Open => depth += 1,
                    Tok::Close => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                v.push(t);
            }
            v
        }
        Some(t) => vec![t],
        None => Vec::new(),
    }
}

fn st_opt(stack: &mut Vec<Tok>) -> Option<Vec<Tok>> {
    let mut k = stack.len();
    while k > 0 && stack[k - 1] == Tok::Space {
        k -= 1;
    }
    if k == 0 || stack[k - 1] != Tok::Ch('[') {
        return None;
    }
    stack.truncate(k - 1);
    let mut depth = 0;
    let mut v = Vec::new();
    while let Some(t) = stack.pop() {
        match t {
            Tok::Open => depth += 1,
            Tok::Close => depth -= 1,
            Tok::Ch(']') if depth <= 0 => break,
            _ => {}
        }
        v.push(t);
    }
    Some(v)
}

fn subst(body: &[Tok], args: &[Vec<Tok>], limit: usize) -> Option<Vec<Tok>> {
    let mut total = 0usize;
    for t in body {
        let add = match t {
            Tok::Param(k) => args.get((*k as usize).saturating_sub(1)).map_or(0, |a| a.len()),
            _ => 1,
        };
        total = total.checked_add(add)?;
        if total > limit {
            return None;
        }
    }
    let mut v = Vec::with_capacity(total);
    for t in body {
        match t {
            Tok::Param(k) => {
                if let Some(a) = args.get((*k as usize).saturating_sub(1)) {
                    v.extend(a.iter().cloned());
                }
            }
            _ => v.push(t.clone()),
        }
    }
    Some(v)
}

fn macro_name(v: &[Tok]) -> Option<String> {
    v.iter().find_map(|t| match t {
        Tok::Cmd(n) => Some(n.clone()),
        _ => None,
    })
}

fn read_args(stack: &mut Vec<Tok>, nargs: usize, default: &Option<Vec<Tok>>) -> Vec<Vec<Tok>> {
    let mut args = Vec::new();
    let mut need = nargs;
    if let Some(d) = default {
        args.push(st_opt(stack).unwrap_or_else(|| d.clone()));
        need = need.saturating_sub(1);
    }
    for _ in 0..need {
        args.push(st_group(stack));
    }
    args
}

fn expand(toks: Vec<Tok>, warnings: &mut Vec<String>) -> Vec<Tok> {
    let mut macros: HashMap<String, Macro> = HashMap::new();
    let mut envs: HashMap<String, EnvDef> = HashMap::new();
    let mut stack = toks;
    stack.reverse();
    let mut out = Vec::with_capacity(stack.len());
    let mut budget: usize = 200_000;
    let mut warned_budget = false;
    let mut warned_def = false;
    while let Some(t) = stack.pop() {
        let name = match &t {
            Tok::Cmd(n) => n.clone(),
            Tok::Begin(e) if envs.contains_key(e) => {
                if budget > 0 {
                    let d = &envs[e];
                    let args = read_args(&mut stack, d.nargs, &d.default);
                    let limit = MAX_EXPAND_TOKENS.saturating_sub(stack.len().saturating_add(out.len()));
                    if let Some(body) = subst(&d.begin, &args, limit) {
                        budget -= 1;
                        stack.extend(body.into_iter().rev());
                        continue;
                    }
                    budget = 0;
                }
                if !warned_budget {
                    warned_budget = true;
                    warnings.push("Macro expansion stopped early (a macro may be recursive); some commands were kept as written.".into());
                }
                out.push(t);
                continue;
            }
            Tok::End(e) if envs.contains_key(e) => {
                let body_len = envs[e].end.len();
                let used = stack.len().saturating_add(out.len());
                if budget > 0 && used.saturating_add(body_len) <= MAX_EXPAND_TOKENS {
                    budget -= 1;
                    let body = envs[e].end.clone();
                    stack.extend(body.into_iter().rev());
                    continue;
                }
                budget = 0;
                if !warned_budget {
                    warned_budget = true;
                    warnings.push("Macro expansion stopped early (a macro may be recursive); some commands were kept as written.".into());
                }
                out.push(t);
                continue;
            }
            _ => {
                out.push(t);
                continue;
            }
        };
        match name.as_str() {
            "newcommand" | "renewcommand" | "providecommand" | "DeclareRobustCommand" => {
                if stack.last() == Some(&Tok::Ch('*')) {
                    stack.pop();
                }
                let n = macro_name(&st_group(&mut stack));
                let nargs = st_opt(&mut stack).and_then(|v| plain(&v).trim().parse::<usize>().ok()).unwrap_or(0).min(9);
                let default = if nargs > 0 { st_opt(&mut stack) } else { None };
                let body = st_group(&mut stack);
                if let Some(n) = n {
                    let keep = name == "providecommand" && macros.contains_key(&n);
                    if !keep && !PROTECTED.contains(&n.as_str()) {
                        macros.insert(n, Macro { nargs, default, body, raw_builtin: None });
                    }
                }
            }
            "def" | "gdef" | "edef" | "xdef" => {
                st_skip_space(&mut stack);
                let n = match stack.pop() {
                    Some(Tok::Cmd(n)) => n,
                    _ => continue,
                };
                let mut nargs = 0;
                let mut delimited = false;
                let mut param_toks = 0usize;
                let mut found_open = false;
                while let Some(t) = stack.last() {
                    match t {
                        Tok::Open => {
                            found_open = true;
                            break;
                        }
                        Tok::Par => break,
                        Tok::Param(_) => nargs += 1,
                        _ => delimited = true,
                    }
                    stack.pop();
                    param_toks += 1;
                    if param_toks >= 32 {
                        delimited = true;
                        break;
                    }
                }
                if !found_open {
                    continue;
                }
                let body = st_group(&mut stack);
                if delimited {
                    if !warned_def {
                        warnings.push(format!("The macro \\{n} uses delimited parameters and was not expanded."));
                        warned_def = true;
                    }
                } else if !PROTECTED.contains(&n.as_str()) {
                    macros.insert(n, Macro { nargs: nargs.min(9), default: None, body, raw_builtin: None });
                }
            }
            "let" => {
                st_skip_space(&mut stack);
                let a = match stack.pop() {
                    Some(Tok::Cmd(a)) => a,
                    _ => continue,
                };
                st_skip_space(&mut stack);
                if stack.last() == Some(&Tok::Ch('=')) {
                    stack.pop();
                }
                st_skip_space(&mut stack);
                let b = stack.pop();
                if PROTECTED.contains(&a.as_str()) {
                    continue;
                }
                match b {
                    Some(Tok::Cmd(b)) if b == a => {}
                    Some(Tok::Cmd(b)) => {
                        if let Some(m) = macros.get(&b) {
                            let m2 = Macro {
                                nargs: m.nargs,
                                default: m.default.clone(),
                                body: m.body.clone(),
                                raw_builtin: m.raw_builtin.clone(),
                            };
                            macros.insert(a, m2);
                        } else {
                            macros.insert(
                                a,
                                Macro { nargs: 0, default: None, body: Vec::new(), raw_builtin: Some(b) },
                            );
                        }
                    }
                    Some(t) => {
                        macros.insert(a, Macro { nargs: 0, default: None, body: vec![t], raw_builtin: None });
                    }
                    None => {}
                }
            }
            "long" | "protected" | "global" => {}
            "DeclareMathOperator" => {
                let star = stack.last() == Some(&Tok::Ch('*'));
                if star {
                    stack.pop();
                }
                let n = macro_name(&st_group(&mut stack));
                let text = st_group(&mut stack);
                if let Some(n) = n {
                    if !PROTECTED.contains(&n.as_str()) {
                        let mut body = vec![Tok::Cmd("operatorname".into())];
                        if star {
                            body.push(Tok::Ch('*'));
                        }
                        body.push(Tok::Open);
                        body.extend(text);
                        body.push(Tok::Close);
                        macros.insert(n, Macro { nargs: 0, default: None, body, raw_builtin: None });
                    }
                }
            }
            "newenvironment" | "renewenvironment" | "provideenvironment" => {
                if stack.last() == Some(&Tok::Ch('*')) {
                    stack.pop();
                }
                let n = plain(&st_group(&mut stack)).trim().to_string();
                let nargs = st_opt(&mut stack).and_then(|v| plain(&v).trim().parse::<usize>().ok()).unwrap_or(0).min(9);
                let default = if nargs > 0 { st_opt(&mut stack) } else { None };
                let begin = st_group(&mut stack);
                let end = st_group(&mut stack);
                let keep = name == "provideenvironment" && envs.contains_key(&n);
                if !keep && !n.is_empty() && n != "document" {
                    envs.insert(n, EnvDef { nargs, default, begin, end });
                }
            }
            _ => {
                if let Some(m) = macros.get(&name) {
                    if let Some(orig) = &m.raw_builtin {
                        out.push(Tok::Cmd(orig.clone()));
                        continue;
                    }
                    if budget > 0 {
                        let args = read_args(&mut stack, m.nargs, &m.default);
                        let limit = MAX_EXPAND_TOKENS.saturating_sub(stack.len().saturating_add(out.len()));
                        if let Some(body) = subst(&m.body, &args, limit) {
                            budget -= 1;
                            stack.extend(body.into_iter().rev());
                            continue;
                        }
                        budget = 0;
                    }
                    if !warned_budget {
                        warned_budget = true;
                        warnings.push("Macro expansion stopped early (a macro may be recursive); some commands were kept as written.".into());
                    }
                }
                out.push(t);
            }
        }
    }
    out
}

// =============================================================================================
// Document model

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Fmt {
    b: bool,
    i: bool,
    u: bool,
    s: bool,
    sc: bool,
    tt: bool,
    sf: bool,
    sup: bool,
    sub: bool,
    /// Do not convert ``quotes'' and dashes (code, URLs).
    raw: bool,
    hl: bool,
    color: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Jc {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone)]
enum Inline {
    T(String, Fmt),
    Math(String),
    Br,
    PageBr,
    Tab,
    Note(Vec<Block>),
    Link(String, Vec<Inline>),
    Img { media: usize, cx: i64, cy: i64 },
}

#[derive(Debug, Clone, Default)]
struct Para {
    style: Option<&'static str>,
    jc: Option<Jc>,
    num: Option<(u32, u32)>,
    ind: Option<(i32, i32)>,
    keep_next: bool,
    page_break_before: bool,
    tabs: Vec<(&'static str, i32)>,
    inl: Vec<Inline>,
}

#[derive(Debug, Clone)]
enum Block {
    P(Para),
    Table(Table),
    Toc,
    Bib(Option<String>),
}

#[derive(Debug, Clone)]
struct Table {
    grid: Vec<i32>,
    rows: Vec<Row>,
    jc: Option<Jc>,
}

#[derive(Debug, Clone)]
struct Row {
    cells: Vec<Cell>,
    header: bool,
}

#[derive(Debug, Clone)]
struct Cell {
    span: u32,
    /// Some(true) = vMerge restart, Some(false) = continue.
    vmerge: Option<bool>,
    blocks: Vec<Block>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Float {
    Figure,
    Table,
    Algorithm,
    Sub,
}

#[derive(Debug, Clone, Copy)]
struct ListCtx {
    num_id: u32,
    ilvl: u32,
    desc: bool,
    /// Number of enclosing enumerate / itemize lists (including this one).
    enums: u32,
    bullets: u32,
}

#[derive(Debug, Clone)]
struct St {
    fmt: Fmt,
    align: Option<Jc>,
    pstyle: Option<&'static str>,
    list: Option<ListCtx>,
    float: Option<Float>,
    in_note: bool,
    in_table: bool,
    algo: bool,
    /// Inline-only context (inside hyperlinks, headings, captions, titles, `\item[...]`, etc.):
    /// display math emits inline `<m:oMath>` (never `<m:oMathPara>`) and page breaks are suppressed.
    inline_only: bool,
    /// Restricted inline-only mode for untrusted BibTeX strings and metadata fallback:
    /// blocks file-reading, image, macro, environment, and side-effecting commands.
    safe_inline: bool,
    /// Current line width in inches (for relative image widths).
    width: f64,
}

impl Default for St {
    fn default() -> Self {
        St {
            fmt: Fmt::default(),
            align: None,
            pstyle: None,
            list: None,
            float: None,
            in_note: false,
            in_table: false,
            algo: false,
            inline_only: false,
            safe_inline: false,
            width: TEXT_W_IN,
        }
    }
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    cur: Vec<Inline>,
    /// Pending list item: Some(true) = numbered/bulleted, Some(false) = custom label.
    item: Option<bool>,
    line_ind: Option<i32>,
}

fn trim_inlines(v: &mut Vec<Inline>) {
    let mut drop_front = 0usize;
    while drop_front < v.len() {
        match &mut v[drop_front] {
            Inline::T(t, _) => {
                let tt = t.trim_start_matches([' ', '\n', '\t']);
                if tt.is_empty() {
                    drop_front += 1;
                    continue;
                }
                if tt.len() != t.len() {
                    *t = tt.to_string();
                }
                break;
            }
            _ => break,
        }
    }
    if drop_front > 0 {
        v.drain(..drop_front);
    }
    loop {
        match v.last_mut() {
            Some(Inline::T(t, _)) => {
                let tt = t.trim_end_matches([' ', '\n', '\t']);
                if tt.is_empty() {
                    v.pop();
                    continue;
                }
                if tt.len() != t.len() {
                    *t = tt.to_string();
                }
                break;
            }
            Some(Inline::Br) => {
                v.pop();
            }
            _ => break,
        }
    }
}

impl Builder {
    fn text(&mut self, s: &str, f: Fmt) {
        if s.is_empty() {
            return;
        }
        if let Some(Inline::T(t, g)) = self.cur.last_mut() {
            if *g == f {
                t.push_str(s);
                return;
            }
        }
        self.cur.push(Inline::T(s.to_string(), f));
    }

    fn ch(&mut self, c: char, f: Fmt) {
        if let Some(Inline::T(t, g)) = self.cur.last_mut() {
            if *g == f {
                t.push(c);
                return;
            }
        }
        self.cur.push(Inline::T(c.to_string(), f));
    }

    fn space(&mut self, f: Fmt) {
        match self.cur.last() {
            None | Some(Inline::Br) => return,
            Some(Inline::T(t, _)) if t.ends_with(' ') => return,
            _ => {}
        }
        self.text(" ", Fmt { sup: false, sub: false, ..f });
    }

    fn trim_trailing_space(&mut self) {
        if let Some(Inline::T(t, _)) = self.cur.last_mut() {
            while t.ends_with(' ') {
                t.pop();
            }
            if t.is_empty() {
                self.cur.pop();
            }
        }
    }

    fn flush(&mut self, st: &St) {
        trim_inlines(&mut self.cur);
        if self.cur.is_empty() && self.item.is_none() {
            self.line_ind = None;
            return;
        }
        let inl = std::mem::take(&mut self.cur);
        let mut p = Para { inl, style: st.pstyle, jc: st.align, ..Default::default() };
        if let Some(l) = st.list {
            let left = 720 * (l.ilvl as i32 + 1);
            match self.item.take() {
                Some(true) if l.num_id > 0 => p.num = Some((l.num_id, l.ilvl)),
                Some(_) => p.ind = Some((left, 360)),
                None => p.ind = Some((left, 0)),
            }
            if p.style.is_none() {
                p.style = Some("ListParagraph");
            }
        }
        self.item = None;
        if let Some(ind) = self.line_ind.take() {
            p.ind = Some((ind, 0));
        }
        if st.float.is_some() && !st.in_table {
            p.keep_next = true;
        }
        self.blocks.push(Block::P(p));
    }
}

// =============================================================================================
// Argument helpers (token slices)

fn skip_sp(toks: &[Tok], i: &mut usize) {
    while matches!(toks.get(*i), Some(Tok::Space)) {
        *i += 1;
    }
}

fn match_close_checked(toks: &[Tok], open: usize) -> (usize, bool) {
    let mut depth = 0;
    let mut saw_close = false;
    let mut j = open;
    while j < toks.len() {
        match toks[j] {
            Tok::Open => depth += 1,
            Tok::Close => {
                saw_close = true;
                depth -= 1;
                if depth == 0 {
                    return (j, true);
                }
            }
            _ => {}
        }
        j += 1;
    }
    (toks.len(), saw_close)
}

fn match_close(toks: &[Tok], open: usize) -> usize {
    match_close_checked(toks, open).0
}

fn match_end(toks: &[Tok], begin: usize, name: &str) -> usize {
    let mut depth = 0;
    let mut j = begin;
    while j < toks.len() {
        match &toks[j] {
            Tok::Begin(n) if n == name => depth += 1,
            Tok::End(n) if n == name => {
                depth -= 1;
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
        j += 1;
    }
    toks.len()
}

/// Mandatory argument: a group's content or a single token.
fn arg<'t>(toks: &'t [Tok], i: &mut usize) -> &'t [Tok] {
    skip_sp(toks, i);
    match toks.get(*i) {
        Some(Tok::Open) => {
            let j = match_close(toks, *i);
            let s = &toks[*i + 1..j];
            *i = (j + 1).min(toks.len());
            s
        }
        Some(Tok::Close) | Some(Tok::Par) | None => &[],
        Some(_) => {
            *i += 1;
            &toks[*i - 1..*i]
        }
    }
}

/// Optional `[...]` argument (spaces before it are skipped only if it is present).
fn opt<'t>(toks: &'t [Tok], i: &mut usize) -> Option<&'t [Tok]> {
    let mut k = *i;
    skip_sp(toks, &mut k);
    if toks.get(k) != Some(&Tok::Ch('[')) {
        return None;
    }
    let mut depth = 0;
    let mut j = k + 1;
    while j < toks.len() {
        match toks[j] {
            Tok::Open => depth += 1,
            Tok::Close => depth -= 1,
            Tok::Ch(']') if depth <= 0 => {
                *i = j + 1;
                return Some(&toks[k + 1..j]);
            }
            Tok::Par => break,
            _ => {}
        }
        j += 1;
    }
    None
}

fn star(toks: &[Tok], i: &mut usize) -> bool {
    if toks.get(*i) == Some(&Tok::Ch('*')) {
        *i += 1;
        true
    } else {
        false
    }
}

/// `(...)` argument (e.g. `\cmidrule(lr)`).
fn paren(toks: &[Tok], i: &mut usize) {
    let mut k = *i;
    skip_sp(toks, &mut k);
    if toks.get(k) == Some(&Tok::Ch('(')) {
        while k < toks.len() && toks[k] != Tok::Ch(')') {
            k += 1;
        }
        *i = (k + 1).min(toks.len());
    }
}

/// Math source of a token list, without `\label{...}`.
fn math_src(toks: &[Tok]) -> String {
    let mut v = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        if matches!(&toks[i], Tok::Cmd(c) if c == "label") {
            i += 1;
            arg(toks, &mut i);
            continue;
        }
        v.push(toks[i].clone());
        i += 1;
    }
    detok(&v)
}

// =============================================================================================
// Text symbols, accents, colors, lengths, dates

fn text_sym(name: &str) -> Option<&'static str> {
    Some(match name {
        "ss" => "ß",
        "SS" => "SS",
        "o" => "ø",
        "O" => "Ø",
        "ae" => "æ",
        "AE" => "Æ",
        "oe" => "œ",
        "OE" => "Œ",
        "aa" => "å",
        "AA" => "Å",
        "l" => "ł",
        "L" => "Ł",
        "i" => "ı",
        "j" => "ȷ",
        "dh" => "ð",
        "DH" => "Ð",
        "th" => "þ",
        "TH" => "Þ",
        "dag" | "textdagger" => "†",
        "ddag" | "textdaggerdbl" => "‡",
        "S" | "textsection" => "§",
        "P" | "textparagraph" => "¶",
        "copyright" | "textcopyright" => "©",
        "textregistered" => "®",
        "texttrademark" => "™",
        "pounds" | "textsterling" => "£",
        "euro" | "texteuro" | "EUR" => "€",
        "textyen" => "¥",
        "textcent" => "¢",
        "textbackslash" => "\\",
        "textasciitilde" => "~",
        "textasciicircum" => "^",
        "textbar" => "|",
        "textbardbl" => "‖",
        "textless" => "<",
        "textgreater" => ">",
        "textendash" => "–",
        "textemdash" => "—",
        "textquotedblleft" => "“",
        "textquotedblright" => "”",
        "textquoteleft" | "lq" => "‘",
        "textquoteright" | "rq" => "’",
        "textquotesingle" => "'",
        "textquotedbl" => "\"",
        "textbullet" => "•",
        "textdegree" | "degree" => "°",
        "textperiodcentered" => "·",
        "guillemotleft" | "guillemetleft" | "flqq" => "«",
        "guillemotright" | "guillemetright" | "frqq" => "»",
        "ldots" | "dots" | "textellipsis" => "…",
        "LaTeX" => "LaTeX",
        "TeX" => "TeX",
        "LaTeXe" => "LaTeX2ε",
        "BibTeX" => "BibTeX",
        "XeTeX" => "XeTeX",
        "XeLaTeX" => "XeLaTeX",
        "LuaLaTeX" => "LuaLaTeX",
        "pdfLaTeX" => "pdfLaTeX",
        "slash" => "/",
        "%" => "%",
        "&" => "&",
        "_" | "textunderscore" => "_",
        "#" => "#",
        "$" | "textdollar" => "$",
        "{" | "textbraceleft" => "{",
        "}" | "textbraceright" => "}",
        " " => " ",
        "," | "thinspace" => "\u{2009}",
        ";" | ":" | ">" => "\u{2005}",
        "@" | "/" | "-" | "!" => "",
        "checkmark" => "✓",
        "textmu" => "µ",
        "textonehalf" => "½",
        "texttimes" => "×",
        "textdiv" => "÷",
        "textpm" => "±",
        "textminus" => "−",
        "quad" => "\u{2003}",
        "qquad" => "\u{2003}\u{2003}",
        "enspace" | "enskip" => "\u{2002}",
        "nobreakspace" | "nbsp" => "\u{00A0}",
        "textvisiblespace" => "␣",
        "textordfeminine" => "ª",
        "textordmasculine" => "º",
        "textexclamdown" => "¡",
        "textquestiondown" => "¿",
        "textperthousand" => "‰",
        "textnumero" => "№",
        "textasteriskcentered" => "*",
        "textrightarrow" => "→",
        "textleftarrow" => "←",
        "hfill" | "hfil" | "hss" => " ",
        _ => return None,
    })
}

/// (precomposed bases, precomposed results, combining mark) for text accents.
fn accent_table(cmd: &str) -> Option<(&'static str, &'static str, char)> {
    Some(match cmd {
        "'" => ("aeiouyAEIOUYcCnNsSzZlLrRgG", "áéíóúýÁÉÍÓÚÝćĆńŃśŚźŹĺĹŕŔǵǴ", '\u{0301}'),
        "`" => ("aeiouAEIOU", "àèìòùÀÈÌÒÙ", '\u{0300}'),
        "^" => ("aeiouAEIOUcCgGhHjJsSwWyY", "âêîôûÂÊÎÔÛĉĈĝĜĥĤĵĴŝŜŵŴŷŶ", '\u{0302}'),
        "\"" => ("aeiouyAEIOUY", "äëïöüÿÄËÏÖÜŸ", '\u{0308}'),
        "~" => ("anoANOiuIU", "ãñõÃÑÕĩũĨŨ", '\u{0303}'),
        "=" => ("aeiouAEIOU", "āēīōūĀĒĪŌŪ", '\u{0304}'),
        "." => ("cegzCEGZI", "ċėġżĊĖĠŻİ", '\u{0307}'),
        "u" => ("agAGuUeEiIoO", "ăğĂĞŭŬĕĔĭĬŏŎ", '\u{0306}'),
        "v" => ("cdenrstzCDENRSTZ", "čďěňřšťžČĎĚŇŘŠŤŽ", '\u{030C}'),
        "H" => ("oOuU", "őŐűŰ", '\u{030B}'),
        "c" => ("cCsStTgGkKlLnNrR", "çÇşŞţŢģĢķĶļĻņŅŗŖ", '\u{0327}'),
        "k" => ("aAeEiIuU", "ąĄęĘįĮųŲ", '\u{0328}'),
        "r" => ("aAuU", "åÅůŮ", '\u{030A}'),
        "d" => ("", "", '\u{0323}'),
        "b" => ("", "", '\u{0331}'),
        "t" => ("", "", '\u{0361}'),
        _ => return None,
    })
}

fn compose(cmd: &str, base: &str) -> String {
    let Some((bases, res, comb)) = accent_table(cmd) else { return base.to_string() };
    let mut chars = base.chars();
    let Some(first) = chars.next() else { return comb.to_string() };
    let first = match first {
        'ı' => 'i',
        'ȷ' => 'j',
        c => c,
    };
    let rest: String = chars.collect();
    if let Some(pos) = bases.chars().position(|c| c == first) {
        if let Some(r) = res.chars().nth(pos) {
            return format!("{r}{rest}");
        }
    }
    format!("{first}{comb}{rest}")
}

fn named_color(name: &str) -> Option<u32> {
    let base = name.split('!').next().unwrap_or("").trim();
    Some(match base {
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x00A000,
        "blue" => 0x0000FF,
        "cyan" => 0x00FFFF,
        "magenta" => 0xFF00FF,
        "yellow" => 0xFFFF00,
        "gray" | "grey" => 0x808080,
        "darkgray" => 0x404040,
        "lightgray" => 0xBFBFBF,
        "orange" => 0xFF8000,
        "purple" => 0xBF0040,
        "brown" => 0xBF8040,
        "teal" => 0x008080,
        "olive" => 0x808000,
        "violet" => 0x800080,
        "pink" => 0xFFBFBF,
        "lime" => 0xBFFF00,
        _ => return None,
    })
}

/// Parse a LaTeX length into inches. `line` is the current line width in inches.
fn length_in(s: &str, line: f64) -> Option<f64> {
    let s = s.trim().replace(' ', "");
    let idx = s.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+')).unwrap_or(s.len());
    let (num, unit) = s.split_at(idx);
    let v: f64 = if num.is_empty() || num == "-" || num == "+" {
        if num == "-" {
            -1.0
        } else {
            1.0
        }
    } else {
        num.parse().ok()?
    };
    if !v.is_finite() {
        return None;
    }
    let unit = unit.trim_start_matches('\\');
    let k = match unit {
        "linewidth" | "textwidth" | "columnwidth" | "hsize" | "displaywidth" => line,
        "paperwidth" => line + 2.5,
        "textheight" | "vsize" => 9.0,
        "paperheight" => 11.0,
        "baselineskip" | "normalbaselineskip" | "bigskipamount" => 12.0 / 72.27,
        "medskipamount" | "parskip" => 6.0 / 72.27,
        "smallskipamount" => 3.0 / 72.27,
        "parindent" => 15.0 / 72.27,
        "in" => 1.0,
        "cm" => 1.0 / 2.54,
        "mm" => 1.0 / 25.4,
        "pt" => 1.0 / 72.27,
        "bp" => 1.0 / 72.0,
        "pc" => 12.0 / 72.27,
        "em" => 10.0 / 72.27,
        "ex" => 4.3 / 72.27,
        "px" => 1.0 / 96.0,
        "sp" => 1.0 / 72.27 / 65536.0,
        _ => return None,
    };
    let out = v * k;
    out.is_finite().then_some(out)
}

fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn today() -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
        "December",
    ];
    let (y, m, d) = civil(now_secs().div_euclid(86_400));
    format!("{} {}, {}", MONTHS[(m as usize).clamp(1, 12) - 1], d, y)
}

fn iso_now() -> String {
    let s = now_secs();
    let (y, m, d) = civil(s.div_euclid(86_400));
    let r = s.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", r / 3600, (r / 60) % 60, r % 60)
}

fn roman(mut n: u32, upper: bool) -> String {
    if n == 0 || n >= 4000 {
        return n.to_string();
    }
    const T: [(u32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut s = String::new();
    for (v, r) in T {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    if upper {
        s.to_uppercase()
    } else {
        s
    }
}

fn letter(n: u32, upper: bool) -> String {
    if n == 0 {
        return "0".into();
    }
    let base = if upper { b'A' } else { b'a' };
    let mut n = n - 1;
    let mut s = Vec::new();
    loop {
        s.push((base + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    s.iter().rev().collect()
}

// =============================================================================================
// BibTeX

#[derive(Debug, Clone, Default)]
struct BibEntry {
    kind: String,
    key: String,
    fields: HashMap<String, String>,
}

impl BibEntry {
    fn f(&self, name: &str) -> Option<&str> {
        self.fields.get(name).map(|s| s.as_str()).filter(|s| !s.trim().is_empty())
    }
}

fn bib_value(c: &[char], i: &mut usize, strings: &HashMap<String, String>) -> String {
    let n = c.len();
    let mut out = String::new();
    loop {
        while *i < n && c[*i].is_whitespace() {
            *i += 1;
        }
        if *i >= n {
            break;
        }
        match c[*i] {
            '{' => {
                let (s, e) = raw_group(c, *i);
                out.push_str(&s);
                *i = e;
            }
            '"' => {
                let mut k = *i + 1;
                let mut depth = 0;
                while k < n {
                    match c[k] {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        '\\' => k += 1,
                        '"' if depth <= 0 => break,
                        _ => {}
                    }
                    k += 1;
                }
                out.extend(c[(*i + 1).min(n)..k.min(n)].iter());
                *i = (k + 1).min(n);
            }
            _ => {
                let mut k = *i;
                while k < n && !matches!(c[k], ',' | '}' | ')' | '#') && !c[k].is_whitespace() {
                    k += 1;
                }
                let word: String = c[*i..k].iter().collect();
                *i = k;
                if word.is_empty() {
                    break;
                }
                let lw = word.to_lowercase();
                if let Some(s) = strings.get(&lw) {
                    out.push_str(s);
                } else {
                    let month = match lw.as_str() {
                        "jan" => "January",
                        "feb" => "February",
                        "mar" => "March",
                        "apr" => "April",
                        "may" => "May",
                        "jun" => "June",
                        "jul" => "July",
                        "aug" => "August",
                        "sep" => "September",
                        "oct" => "October",
                        "nov" => "November",
                        "dec" => "December",
                        _ => "",
                    };
                    out.push_str(if month.is_empty() { &word } else { month });
                }
            }
        }
        while *i < n && c[*i].is_whitespace() {
            *i += 1;
        }
        if *i < n && c[*i] == '#' {
            *i += 1;
            continue;
        }
        break;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_bib(src: &str, strings: &mut HashMap<String, String>) -> Vec<BibEntry> {
    let c: Vec<char> = src.chars().collect();
    let n = c.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        if c[i] != '@' {
            i += 1;
            continue;
        }
        i += 1;
        let mut k = i;
        while k < n && c[k].is_ascii_alphabetic() {
            k += 1;
        }
        let kind: String = c[i..k].iter().collect::<String>().to_lowercase();
        i = k;
        while i < n && c[i].is_whitespace() {
            i += 1;
        }
        if i >= n || (c[i] != '{' && c[i] != '(') {
            continue;
        }
        let close = if c[i] == '{' { '}' } else { ')' };
        if kind == "comment" || kind == "preamble" {
            i = if c[i] == '{' { raw_group(&c, i).1 } else { i + 1 };
            continue;
        }
        i += 1;
        let mut e = BibEntry { kind: kind.clone(), ..Default::default() };
        if kind != "string" {
            let mut k = i;
            while k < n && c[k] != ',' && c[k] != close && c[k] != '\n' {
                k += 1;
            }
            e.key = c[i..k].iter().collect::<String>().trim().to_string();
            i = k;
        }
        // fields
        loop {
            while i < n && (c[i].is_whitespace() || c[i] == ',') {
                i += 1;
            }
            if i >= n {
                break;
            }
            if c[i] == close {
                i += 1;
                break;
            }
            if c[i] == '@' {
                break; // malformed entry: next one starts
            }
            let mut k = i;
            while k < n && (c[k].is_alphanumeric() || matches!(c[k], '-' | '_' | ':' | '.' | '+')) {
                k += 1;
            }
            let name: String = c[i..k].iter().collect::<String>().to_lowercase();
            i = k;
            while i < n && c[i].is_whitespace() {
                i += 1;
            }
            if i >= n || c[i] != '=' || name.is_empty() {
                // skip junk up to the next comma/close
                while i < n && c[i] != ',' && c[i] != close {
                    i += 1;
                }
                continue;
            }
            i += 1;
            let v = bib_value(&c, &mut i, strings);
            if kind == "string" {
                strings.insert(name, v);
            } else {
                e.fields.insert(name, v);
            }
        }
        if kind != "string" && !e.key.is_empty() {
            out.push(e);
        }
    }
    out
}

/// Split on a word separator (" and ") at brace depth 0, case-insensitive.
fn split_and(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut depth = 0i32;
    let mut start = 0;
    let mut k = 0;
    while k < chars.len() {
        match chars[k] {
            '{' => depth += 1,
            '}' => depth = (depth - 1).max(0),
            c if c.is_whitespace() && depth == 0 && k + 4 < chars.len() => {
                let w: String = chars[k + 1..k + 4].iter().collect();
                if w.eq_ignore_ascii_case("and") && chars[k + 4].is_whitespace() {
                    out.push(chars[start..k].iter().collect::<String>().trim().to_string());
                    k += 5;
                    start = k;
                    continue;
                }
            }
            _ => {}
        }
        k += 1;
    }
    out.push(chars[start.min(chars.len())..].iter().collect::<String>().trim().to_string());
    out.retain(|a| !a.is_empty());
    out
}

fn split_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '{' => {
                depth += 1;
                cur.push(c);
            }
            '}' => {
                depth = (depth - 1).max(0);
                cur.push(c);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// (first names, last name) of a BibTeX name.
fn split_name(name: &str) -> (String, String) {
    let mut depth = 0i32;
    let mut parts: Vec<String> = vec![String::new()];
    for c in name.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth = (depth - 1).max(0),
            ',' if depth == 0 => {
                parts.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(p) = parts.last_mut() {
            p.push(c);
        }
    }
    if parts.len() >= 2 {
        let last = parts[0].trim().to_string();
        let first = parts[parts.len() - 1].trim().to_string();
        return (first, last);
    }
    let words = split_words(name);
    if words.len() <= 1 {
        return (String::new(), name.trim().to_string());
    }
    // von part: lowercase words before the last word
    let mut li = words.len() - 1;
    while li > 1 && words[li - 1].chars().next().map(|c| c.is_lowercase()).unwrap_or(false) {
        li -= 1;
    }
    (words[..li].join(" "), words[li..].join(" "))
}

fn initial(word: &str) -> String {
    let w = word.trim();
    if w.is_empty() {
        return String::new();
    }
    if w.starts_with('{') {
        // Peel any outer `{...}` layers in a single O(N) pass (no recursion).
        let bytes = w.as_bytes();
        let mut idx = 0usize;
        while idx < bytes.len() && bytes[idx] == b'{' {
            idx += 1;
            while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }
        }
        if idx >= bytes.len() || bytes[idx] == b'}' {
            return String::new();
        }
        if bytes[idx] == b'\\' {
            let mut d = 1usize;
            let mut k = idx;
            while k < bytes.len() {
                match bytes[k] {
                    b'{' => d += 1,
                    b'}' => {
                        d -= 1;
                        if d == 0 {
                            break;
                        }
                    }
                    b'\\' => k += 1,
                    _ => {}
                }
                k += 1;
            }
            let inner = w[idx..k.min(bytes.len())].trim();
            if inner.is_empty() {
                return String::new();
            }
            return format!("{{{inner}}}.");
        }
        if let Some(c) = w[idx..].chars().next() {
            if c.is_alphabetic() {
                return format!("{c}.");
            }
            let mut d = 1usize;
            let mut k = idx;
            while k < bytes.len() {
                match bytes[k] {
                    b'{' => d += 1,
                    b'}' => {
                        d -= 1;
                        if d == 0 {
                            break;
                        }
                    }
                    b'\\' => k += 1,
                    _ => {}
                }
                k += 1;
            }
            return w[idx..k.min(bytes.len())].trim().to_string();
        }
        return String::new();
    }
    if w.starts_with('\\') {
        // \'E or \'{E}: keep the accent command and its letter
        let mut s = String::new();
        let mut chars = w.chars();
        s.push(chars.next().unwrap_or('\\'));
        if let Some(c) = chars.next() {
            s.push(c);
            if !c.is_ascii_alphabetic() {
                match chars.next() {
                    Some('{') => {
                        s.push('{');
                        for c2 in chars.by_ref() {
                            s.push(c2);
                            if c2 == '}' {
                                break;
                            }
                        }
                    }
                    Some(c2) => s.push(c2),
                    None => {}
                }
            } else {
                for c2 in chars {
                    if c2.is_ascii_alphabetic() {
                        s.push(c2);
                    } else {
                        break;
                    }
                }
                s.push_str("{}");
            }
        }
        return format!("{s}.");
    }
    let c = w.chars().next().unwrap_or(' ');
    if c.is_alphabetic() {
        format!("{c}.")
    } else {
        w.to_string()
    }
}

fn short_author(name: &str) -> String {
    let (first, last) = split_name(name);
    if first.is_empty() {
        return last;
    }
    let mut ini = Vec::new();
    for w in split_words(&first) {
        if w.contains('-') && !w.starts_with('{') && !w.starts_with('\\') {
            let parts: Vec<String> = w.split('-').map(initial).collect();
            ini.push(parts.join("-"));
        } else {
            ini.push(initial(&w));
        }
    }
    format!("{}~{}", ini.join("~"), last)
}

fn fmt_authors(s: &str) -> String {
    let mut names = split_and(s);
    let others = names.last().map(|n| n.eq_ignore_ascii_case("others")).unwrap_or(false);
    if others {
        names.pop();
    }
    let v: Vec<String> = names.iter().map(|n| short_author(n)).collect();
    if others {
        return format!("{} et~al.", v.join(", "));
    }
    match v.len() {
        0 => String::new(),
        1 => v[0].clone(),
        2 => format!("{} and {}", v[0], v[1]),
        _ => format!("{}, and {}", v[..v.len() - 1].join(", "), v[v.len() - 1]),
    }
}

fn last_names(s: &str) -> String {
    let names = split_and(s);
    let lasts: Vec<String> = names.iter().map(|n| split_name(n).1).collect();
    let others = names.last().map(|n| n.eq_ignore_ascii_case("others")).unwrap_or(false);
    match lasts.len() {
        0 => String::new(),
        1 => lasts[0].clone(),
        2 if !others => format!("{} and {}", lasts[0], lasts[1]),
        _ => format!("{} et~al.", lasts[0]),
    }
}

fn bib_year(e: &BibEntry) -> Option<String> {
    e.f("year").map(|s| s.to_string()).or_else(|| e.f("date").map(|d| d.chars().take(4).collect()))
}

/// Format an entry as LaTeX source (IEEE-like style). Returns (latex, link url).
fn format_entry(e: &BibEntry) -> (String, Option<String>) {
    let mut s = String::new();
    let (authors, eds) = match (e.f("author"), e.f("editor")) {
        (Some(a), _) => (fmt_authors(a), false),
        (None, Some(ed)) => (fmt_authors(ed), true),
        _ => (String::new(), false),
    };
    if !authors.is_empty() {
        s.push_str(&authors);
        if eds {
            s.push_str(if split_and(e.f("editor").unwrap_or("")).len() > 1 { ", Eds." } else { ", Ed." });
        }
        s.push_str(", ");
    }
    let title = e.f("title").unwrap_or("");
    let mut rest: Vec<String> = Vec::new();
    let pages = e.f("pages").map(|p| {
        let p = p.replace("--", "-").replace('-', "--");
        if p.contains("--") {
            format!("pp.~{p}")
        } else {
            format!("p.~{p}")
        }
    });
    let vol = e.f("volume").map(|v| format!("vol.~{v}"));
    let num = e.f("number").or(e.f("issue")).map(|v| format!("no.~{v}"));
    let year = bib_year(e);
    let italic_title;
    match e.kind.as_str() {
        "book" | "booklet" | "manual" | "proceedings" | "mvbook" | "collection" => {
            italic_title = true;
            if let Some(ed) = e.f("edition") {
                rest.push(format!("{ed} ed."));
            }
            rest.extend(e.f("address").or(e.f("location")).map(|a| a.to_string()));
            rest.extend(e.f("publisher").or(e.f("organization")).map(|a| a.to_string()));
            rest.extend(year.clone());
        }
        "article" => {
            italic_title = false;
            rest.extend(e.f("journal").or(e.f("journaltitle")).map(|j| format!("\\textit{{{j}}}")));
            rest.extend(vol);
            rest.extend(num);
            rest.extend(pages);
            rest.extend(year.clone());
        }
        "inproceedings" | "conference" | "incollection" | "inbook" => {
            italic_title = false;
            rest.extend(e.f("booktitle").map(|b| format!("in \\textit{{{b}}}")));
            rest.extend(vol);
            rest.extend(e.f("publisher").or(e.f("organization")).map(|a| a.to_string()));
            rest.extend(pages);
            rest.extend(year.clone());
        }
        "phdthesis" | "mastersthesis" | "thesis" => {
            italic_title = false;
            rest.push(if e.kind == "mastersthesis" { "Master's thesis".into() } else { "Ph.D. dissertation".into() });
            rest.extend(e.f("school").or(e.f("institution")).map(|a| a.to_string()));
            rest.extend(year.clone());
        }
        "techreport" | "report" => {
            italic_title = false;
            rest.extend(e.f("institution").map(|a| a.to_string()));
            let tr = match e.f("number") {
                Some(n) => format!("Tech. Rep. {n}"),
                None => "Tech. Rep.".into(),
            };
            rest.push(tr);
            rest.extend(year.clone());
        }
        _ => {
            italic_title = false;
            rest.extend(e.f("howpublished").map(|a| a.to_string()));
            rest.extend(e.f("journal").or(e.f("booktitle")).map(|a| format!("\\textit{{{a}}}")));
            rest.extend(e.f("publisher").map(|a| a.to_string()));
            rest.extend(year.clone());
        }
    }
    if let Some(note) = e.f("note") {
        rest.push(note.to_string());
    }
    let rest = rest.join(", ");
    if !title.is_empty() {
        if italic_title {
            s.push_str(&format!("\\textit{{{title}}}"));
            s.push_str(if rest.is_empty() { "." } else { ". " });
        } else if rest.is_empty() {
            s.push_str(&format!("``{title}.''"));
        } else {
            s.push_str(&format!("``{title},'' "));
        }
    }
    if !rest.is_empty() {
        s.push_str(&rest);
        s.push('.');
    }
    if s.ends_with(", ") {
        s.truncate(s.len() - 2);
        s.push('.');
    }
    let link = e
        .f("doi")
        .map(|d| {
            let d = clean_url(d);
            let low = d.to_ascii_lowercase();
            if low.starts_with("http://") || low.starts_with("https://") {
                d
            } else {
                format!("https://doi.org/{d}")
            }
        })
        .or_else(|| e.f("url").map(clean_url))
        .and_then(|u| sanitize_hyperlink_url(&u));
    (s, link)
}

// =============================================================================================
// Images

#[derive(Debug, Clone)]
struct ImgInfo {
    ext: &'static str,
    w: u32,
    h: u32,
    dpi: Option<(f64, f64)>,
}

fn be32(d: &[u8], k: usize) -> Option<u32> {
    d.get(k..k + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn be16(d: &[u8], k: usize) -> Option<u32> {
    d.get(k..k + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as u32)
}

fn le16(d: &[u8], k: usize) -> Option<u32> {
    d.get(k..k + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32)
}

fn le32i(d: &[u8], k: usize) -> Option<i32> {
    d.get(k..k + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn image_info(d: &[u8]) -> Option<ImgInfo> {
    if d.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = be32(d, 16)?;
        let h = be32(d, 20)?;
        let mut dpi = None;
        let mut k = 8;
        while k + 8 <= d.len() {
            let len = be32(d, k)? as usize;
            let ty = &d[k + 4..k + 8];
            if ty == b"pHYs" && len >= 9 && k.checked_add(17).is_some_and(|e| e <= d.len()) {
                let x = be32(d, k + 8)? as f64;
                let y = be32(d, k + 12)? as f64;
                if d[k + 16] == 1 && x > 0.0 && y > 0.0 {
                    dpi = Some((x * 0.0254, y * 0.0254));
                }
                break;
            }
            if ty == b"IDAT" || ty == b"IEND" {
                break;
            }
            k = k.checked_add(12)?.checked_add(len)?;
        }
        return Some(ImgInfo { ext: "png", w, h, dpi });
    }
    if d.starts_with(&[0xFF, 0xD8]) {
        let mut k = 2;
        let mut dpi = None;
        while k + 4 <= d.len() {
            if d[k] != 0xFF {
                k += 1;
                continue;
            }
            let m = d[k + 1];
            if m == 0xD8 || m == 0x01 || (0xD0..=0xD7).contains(&m) || m == 0xFF {
                k += if m == 0xFF { 1 } else { 2 };
                continue;
            }
            let len = be16(d, k + 2)? as usize;
            if len < 2 {
                break;
            }
            if m == 0xE0 && d.get(k + 4..k + 9) == Some(b"JFIF\0") {
                let units = *d.get(k + 11)?;
                let x = be16(d, k + 12)? as f64;
                let y = be16(d, k + 14)? as f64;
                if x > 1.0 && y > 1.0 {
                    dpi = match units {
                        1 => Some((x, y)),
                        2 => Some((x * 2.54, y * 2.54)),
                        _ => None,
                    };
                }
            }
            if (0xC0..=0xCF).contains(&m) && m != 0xC4 && m != 0xC8 && m != 0xCC {
                let h = be16(d, k + 5)?;
                let w = be16(d, k + 7)?;
                return Some(ImgInfo { ext: "jpeg", w, h, dpi });
            }
            k = k.checked_add(2)?.checked_add(len)?;
        }
        return None;
    }
    if d.starts_with(b"GIF8") {
        return Some(ImgInfo { ext: "gif", w: le16(d, 6)?, h: le16(d, 8)?, dpi: None });
    }
    if d.starts_with(b"BM") {
        let w = le32i(d, 18)?.unsigned_abs();
        let h = le32i(d, 22)?.unsigned_abs();
        return Some(ImgInfo { ext: "bmp", w, h, dpi: None });
    }
    None
}

#[derive(Debug, Clone)]
struct Media {
    name: String,
    data: Vec<u8>,
    info: ImgInfo,
}

// =============================================================================================
// Converter state

#[derive(Debug, Clone, Copy, PartialEq)]
enum ThmStyle {
    Plain,
    Definition,
    Remark,
}

#[derive(Debug, Clone)]
struct Thm {
    title: Vec<Tok>,
    counter: String,
    numbered: bool,
    style: ThmStyle,
}

#[derive(Debug, Clone)]
struct NumInst {
    abs: usize,
    ilvl: u32,
    start: u32,
}

#[derive(Debug, Clone)]
struct AbsNum {
    bullet: bool,
    /// (ilvl, numFmt, lvlText) override for one level.
    custom: Option<(u32, String, String)>,
}

const MAX_IMAGE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_TEXT_FILE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_PARSE_DEPTH: usize = 128;
const MAX_EMIT_DEPTH: usize = 128;

/// Reject Windows UNC (`\\host\share`, `//host/share`), device namespaces (`\\.\...`),
/// verbatim non-disk prefixes, and NUL bytes. Allows `\\?\C:\...` produced by `fs::canonicalize`.
fn is_unc_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if raw.contains('\0') {
        return true;
    }
    for c in path.components() {
        if let std::path::Component::Prefix(p) = c {
            return matches!(
                p.kind(),
                std::path::Prefix::UNC(..)
                    | std::path::Prefix::VerbatimUNC(..)
                    | std::path::Prefix::DeviceNS(..)
                    | std::path::Prefix::Verbatim(..)
            );
        }
    }
    let b = raw.as_bytes();
    b.len() >= 2 && matches!(b[0], b'\\' | b'/') && matches!(b[1], b'\\' | b'/')
}

/// Reject any untrusted raw path string starting with `\\`, `//`, `\/`, `/\`, containing NUL,
/// or carrying a UNC/device/verbatim prefix BEFORE touching the filesystem.
fn is_unc_raw(raw: &str) -> bool {
    if raw.is_empty() || raw.contains('\0') {
        return true;
    }
    let b = raw.as_bytes();
    if b.len() >= 2 && matches!(b[0], b'\\' | b'/') && matches!(b[1], b'\\' | b'/') {
        return true;
    }
    is_unc_path(Path::new(raw))
}

/// Return true if `raw` is a clean relative path with no `..`, root dir, drive prefix, or UNC.
fn is_safe_rel_path(raw: &str) -> bool {
    if is_unc_raw(raw) {
        return false;
    }
    let mut has_normal = false;
    for c in Path::new(raw).components() {
        match c {
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => return false,
            std::path::Component::Normal(_) => has_normal = true,
            std::path::Component::CurDir => {}
        }
    }
    has_normal || raw == "." || raw == "./" || raw == ".\\"
}

/// Read at most `limit` bytes from a regular file (checking both metadata and actual stream).
fn read_capped(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    if is_unc_path(path) {
        return Err("UNC or device paths are not allowed".into());
    }
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() > limit {
        return Err(format!("file exceeds size limit ({limit} bytes)"));
    }
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = Vec::with_capacity((meta.len() as usize).min(64 * 1024));
    f.take(limit.saturating_add(1)).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    if buf.len() as u64 > limit {
        return Err(format!("file exceeds size limit ({limit} bytes)"));
    }
    Ok(buf)
}

/// Escape unescaped `%` in BibTeX field values so `tokenize()` does not treat them as TeX comments.
fn escape_bib_percent(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 4);
    let mut bs = 0usize;
    for c in s.chars() {
        if c == '\\' {
            bs += 1;
            out.push(c);
        } else if c == '%' && bs.is_multiple_of(2) {
            out.push('\\');
            out.push('%');
            bs = 0;
        } else {
            bs = 0;
            out.push(c);
        }
    }
    out
}

/// Validate and percent-encode an external hyperlink URI for OOXML `.rels`.
/// Only allows `http://`, `https://`, `mailto:`, and `ftp://`; rejects control chars, UNC,
/// schemeless targets, and dangerous schemes.
fn sanitize_hyperlink_url(raw: &str) -> Option<String> {
    let u = raw.trim();
    if u.is_empty() || u.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return None;
    }
    if u.starts_with("\\\\") || u.starts_with("//") {
        return None;
    }
    let lower = u.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("http://") {
        r
    } else if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("ftp://") {
        r
    } else {
        let r = lower.strip_prefix("mailto:")?;
        if r.is_empty() {
            return None;
        }
        r
    };
    if !lower.starts_with("mailto:") && (rest.is_empty() || rest.starts_with('/')) {
        return None;
    }
    let bytes = u.as_bytes();
    let mut out = String::with_capacity(u.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' && i + 2 < bytes.len() && bytes[i + 1].is_ascii_hexdigit() && bytes[i + 2].is_ascii_hexdigit() {
            out.push('%');
            out.push(bytes[i + 1] as char);
            out.push(bytes[i + 2] as char);
            i += 3;
            continue;
        }
        let ok = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.' | b'_' | b'~'
                    | b':' | b'/' | b'?' | b'#' | b'@'
                    | b'!' | b'$' | b'&' | b'\'' | b'(' | b')'
                    | b'*' | b'+' | b',' | b';' | b'='
            );
        if ok {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{b:02X}");
        }
        i += 1;
    }
    Some(out)
}

struct Conv<'a> {
    input: &'a ExportInput,
    canon_resource_dirs: Vec<PathBuf>,
    warnings: Vec<String>,
    warned: HashSet<String>,
    unknown_cmds: BTreeSet<String>,
    unknown_envs: BTreeSet<String>,
    title: Option<Vec<Tok>>,
    subtitle: Option<Vec<Tok>>,
    author: Option<Vec<Tok>>,
    date: Option<Vec<Tok>>,
    chapters: bool,
    a4: bool,
    secnumdepth: i32,
    secnumdepth_set: bool,
    sec: [u32; 7],
    appendix: bool,
    counters: HashMap<String, u32>,
    within: HashMap<String, usize>,
    sub_fig: u32,
    theorems: HashMap<String, Thm>,
    thm_style: ThmStyle,
    bib: HashMap<String, BibEntry>,
    bib_order: Vec<String>,
    cite_order: Vec<String>,
    cite_num: HashMap<String, usize>,
    bibitems: HashMap<String, (usize, Option<String>)>,
    nocite_all: bool,
    media: Vec<Media>,
    media_index: HashMap<PathBuf, usize>,
    graphics_paths: Vec<String>,
    colors: HashMap<String, u32>,
    lists: Vec<NumInst>,
    abstracts: Vec<AbsNum>,
    algo_indent: i32,
    tikz: usize,
    unresolved_refs: usize,
    title_text: String,
    author_text: String,
    title_parsed: bool,
    author_parsed: bool,
    depth: usize,
}

const DEFAULT_THEOREMS: &[&str] = &[
    "theorem", "lemma", "corollary", "proposition", "definition", "remark", "example", "conjecture", "claim",
    "assumption", "hypothesis", "problem", "exercise", "observation", "fact", "notation",
];

fn sec_level(name: &str) -> Option<usize> {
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

impl<'a> Conv<'a> {
    fn new(input: &'a ExportInput) -> Self {
        let canon_resource_dirs = input
            .resource_dirs
            .iter()
            .filter(|d| !is_unc_path(d))
            .filter_map(|d| std::fs::canonicalize(d).ok())
            .filter(|d| d.is_dir())
            .collect();
        Conv {
            input,
            canon_resource_dirs,
            warnings: Vec::new(),
            warned: HashSet::new(),
            unknown_cmds: BTreeSet::new(),
            unknown_envs: BTreeSet::new(),
            title: None,
            subtitle: None,
            author: None,
            date: None,
            chapters: false,
            a4: false,
            secnumdepth: 3,
            secnumdepth_set: false,
            sec: [0; 7],
            appendix: false,
            counters: HashMap::new(),
            within: HashMap::new(),
            sub_fig: 0,
            theorems: HashMap::new(),
            thm_style: ThmStyle::Plain,
            bib: HashMap::new(),
            bib_order: Vec::new(),
            cite_order: Vec::new(),
            cite_num: HashMap::new(),
            bibitems: HashMap::new(),
            nocite_all: false,
            media: Vec::new(),
            media_index: HashMap::new(),
            graphics_paths: Vec::new(),
            colors: HashMap::new(),
            lists: Vec::new(),
            abstracts: vec![AbsNum { bullet: true, custom: None }, AbsNum { bullet: false, custom: None }],
            algo_indent: 0,
            tikz: 0,
            unresolved_refs: 0,
            title_text: String::new(),
            author_text: String::new(),
            title_parsed: false,
            author_parsed: false,
            depth: 0,
        }
    }

    fn warn(&mut self, w: impl Into<String>) {
        let w = w.into();
        if self.warned.insert(w.clone()) {
            self.warnings.push(w);
        }
    }

    fn final_warnings(&self) -> Vec<String> {
        let mut w = self.warnings.clone();
        if self.tikz > 0 {
            w.push(format!(
                "{} TikZ picture(s) cannot be converted and were replaced by a \"[TikZ figure]\" placeholder.",
                self.tikz
            ));
        }
        if self.unresolved_refs > 0 {
            w.push(format!(
                "{} cross-reference(s) could not be resolved and appear as \"??\" (compile the project first).",
                self.unresolved_refs
            ));
        }
        if !self.unknown_cmds.is_empty() {
            let v: Vec<String> = self.unknown_cmds.iter().map(|c| format!("\\{c}")).collect();
            w.push(format!("Unknown commands were dropped (their text was kept): {}", v.join(", ")));
        }
        if !self.unknown_envs.is_empty() {
            let v: Vec<String> = self.unknown_envs.iter().cloned().collect();
            w.push(format!("Unknown environments were converted as plain text: {}", v.join(", ")));
        }
        w
    }

    fn run(&mut self) -> Vec<Block> {
        let mut w = Vec::new();
        let toks = expand(tokenize(&self.input.latex), &mut w);
        for x in w {
            self.warn(x);
        }
        let begin = toks.iter().position(|t| matches!(t, Tok::Begin(n) if n == "document"));
        let (pre, body): (&[Tok], &[Tok]) = match begin {
            Some(b) => {
                let e = toks[b + 1..]
                    .iter()
                    .position(|t| matches!(t, Tok::End(n) if n == "document"))
                    .map(|p| b + 1 + p)
                    .unwrap_or(toks.len());
                (&toks[..b], &toks[b + 1..e])
            }
            None => (&[], &toks[..]),
        };
        self.prescan(pre);
        if body.iter().any(|t| matches!(t, Tok::Cmd(c) if c == "chapter")) {
            self.chapters = true;
        }
        if self.chapters {
            if !self.secnumdepth_set {
                self.secnumdepth = self.secnumdepth.min(2);
            }
            for c in ["equation", "figure", "table"] {
                self.within.entry(c.to_string()).or_insert(1);
            }
        }
        self.load_bib();
        self.scan_bibitems(body);
        let mut st = St::default();
        let mut b = Builder::default();
        self.parse(body, &mut st, &mut b);
        b.flush(&st);
        let mut blocks = b.blocks;
        // bibliography placement
        let cited = !self.cite_order.is_empty() || self.nocite_all;
        let pos = blocks.iter().position(|x| matches!(x, Block::Bib(_)));
        let title = match pos.map(|p| &blocks[p]) {
            Some(Block::Bib(t)) => t.clone(),
            _ => None,
        };
        let refs = if cited { self.render_bibliography(title) } else { Vec::new() };
        match pos {
            Some(p) => {
                blocks.splice(p..p + 1, refs);
            }
            None => blocks.extend(refs),
        }
        blocks.retain(|x| !matches!(x, Block::Bib(_)));
        let meta_st = St { safe_inline: true, inline_only: true, ..St::default() };
        if !self.title_parsed {
            if let Some(t) = self.title.clone() {
                let inl = self.inlines(&t, &meta_st);
                self.title_text = inl_text(&inl);
            }
        }
        if !self.author_parsed {
            if let Some(a) = self.author.clone() {
                let parts = split_authors(&a);
                let names: Vec<String> = parts
                    .iter()
                    .map(|p| {
                        let inl = self.inlines(p, &meta_st);
                        inl_text(&inl).lines().next().unwrap_or("").trim().to_string()
                    })
                    .collect();
                self.author_text = names.join("; ");
            }
        }
        blocks
    }

    fn prescan(&mut self, toks: &[Tok]) {
        let mut i = 0;
        while i < toks.len() {
            let Tok::Cmd(name) = &toks[i] else {
                i += 1;
                continue;
            };
            i += 1;
            match name.as_str() {
                "documentclass" => {
                    let o = opt(toks, &mut i).map(plain).unwrap_or_default();
                    let cls = plain(arg(toks, &mut i)).trim().to_string();
                    self.a4 = o.contains("a4paper");
                    if matches!(cls.as_str(), "book" | "report" | "memoir" | "scrbook" | "scrreprt" | "ctexbook" | "ctexrep")
                        || cls.contains("thesis")
                    {
                        self.chapters = true;
                    }
                }
                "title" | "author" | "date" | "subtitle" | "newtheorem" | "theoremstyle" | "numberwithin"
                | "counterwithin" | "graphicspath" | "setcounter" | "definecolor" => {
                    let mut st = St::default();
                    let mut b = Builder::default();
                    let n = name.clone();
                    self.command(&n, toks, &mut i, &mut st, &mut b);
                }
                _ => {}
            }
        }
    }

    fn load_bib(&mut self) {
        let mut strings = HashMap::new();
        for p in &self.input.bib_files.clone() {
            if is_unc_path(p) {
                self.warn(format!("Bibliography path rejected: {}", p.display()));
                continue;
            }
            match read_capped(p, MAX_TEXT_FILE_BYTES) {
                Ok(bytes) => {
                    let src = String::from_utf8_lossy(&bytes);
                    for e in parse_bib(&src, &mut strings) {
                        if !self.bib.contains_key(&e.key) {
                            self.bib_order.push(e.key.clone());
                            self.bib.insert(e.key.clone(), e);
                        }
                    }
                }
                Err(_) => self.warn(format!("Bibliography file not found: {}", p.display())),
            }
        }
    }

    fn scan_bibitems(&mut self, toks: &[Tok]) {
        let mut n = 0;
        for k in 0..toks.len() {
            if matches!(&toks[k], Tok::Cmd(c) if c == "bibitem") {
                let mut i = k + 1;
                let label = opt(toks, &mut i).map(|o| plain(o).trim().to_string());
                let key = plain(arg(toks, &mut i)).trim().to_string();
                n += 1;
                self.bibitems.entry(key).or_insert((n, label));
            }
        }
    }

    // ---- counters ----------------------------------------------------------------------------

    fn top_level(&self) -> usize {
        if self.chapters {
            1
        } else {
            2
        }
    }

    fn sec_number(&self, level: usize) -> String {
        let top = self.top_level();
        if level == 0 {
            return roman(self.sec[0], true);
        }
        let mut parts = Vec::new();
        for l in top.min(level)..=level {
            let n = self.sec[l];
            if l == top && self.appendix {
                parts.push(letter(n, true));
            } else {
                parts.push(n.to_string());
            }
        }
        parts.join(".")
    }

    fn bump_section(&mut self, level: usize) {
        self.sec[level] = self.sec[level].saturating_add(1);
        for slot in self.sec.iter_mut().skip(level + 1) {
            *slot = 0;
        }
        let reset: Vec<String> = self.within.iter().filter(|(_, w)| **w >= level).map(|(c, _)| c.clone()).collect();
        for c in reset {
            self.counters.insert(c, 0);
        }
    }

    fn next_number(&mut self, counter: &str) -> String {
        let n = {
            let e = self.counters.entry(counter.to_string()).or_insert(0);
            *e = e.saturating_add(1);
            *e
        };
        match self.within.get(counter) {
            Some(&l) if l >= 1 => format!("{}.{}", self.sec_number(l), n),
            _ => n.to_string(),
        }
    }

    // ---- lists -------------------------------------------------------------------------------

    fn new_list(&mut self, bullet: bool, ilvl: u32, fmt_level: u32, opts: Option<&str>) -> u32 {
        let mut start = 1u32;
        let mut custom = None;
        if let Some(o) = opts {
            let mut label: Option<String> = None;
            let has_kv = o.contains('=');
            for part in split_top(o) {
                let part = part.trim();
                if let Some((k, v)) = part.split_once('=') {
                    match k.trim() {
                        "label" | "label*" => label = Some(v.trim().trim_matches(|c| c == '{' || c == '}').to_string()),
                        "start" => start = v.trim().parse::<i64>().unwrap_or(1).clamp(1, 999_999) as u32,
                        _ => {}
                    }
                } else if !has_kv && !bullet && !part.is_empty() {
                    label = Some(short_label(part));
                }
            }
            if let Some(l) = label {
                custom = list_level(&l, bullet, ilvl);
            }
        }
        if custom.is_none() && fmt_level != ilvl {
            let (f, t) = default_level(bullet, fmt_level, ilvl);
            custom = Some((ilvl, f, t));
        }
        let abs = match custom {
            Some(c) => {
                self.abstracts.push(AbsNum { bullet, custom: Some(c) });
                self.abstracts.len() - 1
            }
            None => usize::from(!bullet),
        };
        self.lists.push(NumInst { abs, ilvl, start });
        self.lists.len() as u32
    }
}

/// Split option text on top-level commas.
fn split_top(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '{' | '[' => depth += 1,
            '}' | ']' => depth = (depth - 1).max(0),
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out.push(cur);
    out
}

/// enumerate-package short label ("(a)", "i.", "A)") -> enumitem-style label.
fn short_label(s: &str) -> String {
    let mut out = String::new();
    let mut done = false;
    for c in s.chars() {
        if !done {
            let r = match c {
                '1' => Some("\\arabic*"),
                'a' => Some("\\alph*"),
                'A' => Some("\\Alph*"),
                'i' => Some("\\roman*"),
                'I' => Some("\\Roman*"),
                _ => None,
            };
            if let Some(r) = r {
                out.push_str(r);
                done = true;
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// (ilvl, numFmt, lvlText) for an enumitem label.
fn list_level(label: &str, bullet: bool, ilvl: u32) -> Option<(u32, String, String)> {
    let ph = format!("%{}", ilvl + 1);
    let mut fmt = None;
    let mut text = label.to_string();
    for (pat, f) in [
        ("\\arabic*", "decimal"),
        ("\\alph*", "lowerLetter"),
        ("\\Alph*", "upperLetter"),
        ("\\roman*", "lowerRoman"),
        ("\\Roman*", "upperRoman"),
    ] {
        if text.contains(pat) {
            text = text.replacen(pat, &ph, 1);
            fmt = Some(f);
            break;
        }
    }
    let mut clean = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let mut name = String::new();
                while let Some(&n) = chars.peek() {
                    if n.is_ascii_alphabetic() {
                        name.push(n);
                        chars.next();
                    } else {
                        break;
                    }
                }
                clean.push_str(match name.as_str() {
                    "bullet" | "textbullet" => "•",
                    "circ" | "textopenbullet" => "◦",
                    "star" => "⋆",
                    "ast" => "∗",
                    "cdot" | "textperiodcentered" => "·",
                    "triangleright" | "rhd" => "▹",
                    "checkmark" => "✓",
                    "diamond" => "⋄",
                    "blacksquare" => "■",
                    "square" => "□",
                    "textendash" => "–",
                    "textemdash" => "—",
                    "to" | "rightarrow" => "→",
                    _ => "",
                });
            }
            '{' | '}' | '$' => {}
            c => clean.push(c),
        }
    }
    let clean = clean.replace("---", "—").replace("--", "–");
    if bullet {
        if clean.trim().is_empty() {
            return None;
        }
        return Some((ilvl, "bullet".into(), clean.trim().to_string()));
    }
    let f = fmt?;
    Some((ilvl, f.into(), clean.trim().to_string()))
}

fn split_authors(toks: &[Tok]) -> Vec<Vec<Tok>> {
    let mut out = vec![Vec::new()];
    let mut depth = 0i32;
    for t in toks {
        match t {
            Tok::Open => depth += 1,
            Tok::Close => depth = (depth - 1).max(0),
            Tok::Cmd(c) if depth == 0 && (c == "and" || c == "And" || c == "AND") => {
                out.push(Vec::new());
                continue;
            }
            _ => {}
        }
        if let Some(v) = out.last_mut() {
            v.push(t.clone());
        }
    }
    out.retain(|v| v.iter().any(|t| !matches!(t, Tok::Space | Tok::Par)));
    out
}

fn inl_text(inl: &[Inline]) -> String {
    let mut s = String::new();
    inl_text_depth(inl, &mut s, 0);
    s
}

fn inl_text_depth(inl: &[Inline], s: &mut String, depth: usize) {
    if depth >= MAX_PARSE_DEPTH {
        return;
    }
    for x in inl {
        match x {
            Inline::T(t, _) => s.push_str(t),
            Inline::Br => s.push('\n'),
            Inline::Link(_, v) => inl_text_depth(v, s, depth + 1),
            Inline::Tab => s.push('\t'),
            _ => {}
        }
    }
}

fn inl_chars(blocks: &[Block]) -> usize {
    let mut n = 0;
    for b in blocks {
        if let Block::P(p) = b {
            for x in &p.inl {
                n += match x {
                    Inline::T(t, _) => t.chars().count(),
                    Inline::Math(m) => (m.matches("<m:t").count() * 2).max(2),
                    Inline::Img { cx, .. } => (*cx as f64 / EMU_IN * 1440.0 / 110.0) as usize,
                    Inline::Link(_, v) => inl_text(v).chars().count(),
                    _ => 1,
                };
            }
        } else {
            n += 20;
        }
    }
    n
}

// =============================================================================================
// Parsing

/// Argument specs for commands whose arguments are skipped ('o' optional, 'm' mandatory,
/// 's' star, 'p' parenthesised) or parsed as content ('c').
fn arg_spec(name: &str) -> Option<&'static str> {
    Some(match name {
        "label" | "index" | "glossary" | "pagestyle" | "thispagestyle" | "pagenumbering" | "bibliographystyle"
        | "linespread" | "hypersetup" | "geometry" | "stepcounter" | "refstepcounter" | "enlargethispage"
        | "setstretch" | "markright" | "tikzset" | "pgfplotsset" | "usetikzlibrary" | "lstset" | "newgeometry"
        | "includeonly" | "phantom" | "hphantom" | "vphantom" | "newlength" | "urlstyle" | "sisetup"
        | "DeclareGraphicsExtensions" | "usemintedstyle" | "input" | "include" | "theoremstyle_" | "pdfbookmark_"
        | "hyphenation" | "addvspace" | "vskip_" | "titlespacing_" | "bibliographystyle_" | "nocite_" => "m",
        "usepackage" | "RequirePackage" | "documentclass" | "addbibresource" | "setmainfont" | "setsansfont"
        | "setmonofont" | "setCJKmainfont" | "captionsetup" | "setminted" | "color" | "pagecolor" | "newcounter_"
        | "allowdisplaybreaks_" | "pdfbookmark" => "om",
        "allowdisplaybreaks" | "nopagebreak" | "nolinebreak" => "o",
        "definecolor_" | "addcontentsline" | "crefname" | "Crefname" => "mmm",
        "settowidth" | "setlength" | "addtolength" | "addtocounter" | "markboth" | "addtocontents" | "fontsize"
        | "counterwithout" | "floatname" | "setcounter_" => "mm",
        "newcounter" => "mo",
        "nomenclature" | "rule" => "omm",
        "vspace" | "vspace*" => "sm",
        "cmidrule" => "opm",
        "resizebox" => "smmc",
        "scalebox" => "moc",
        "rotatebox" => "omc",
        "raisebox" => "mooc",
        "makebox" | "framebox" => "ooc",
        "parbox" => "ooomc",
        "adjustbox" => "mc",
        "fbox" | "mbox" | "hbox" | "text" | "textnormal" | "NoCaseChange" | "MakeUppercase" | "MakeLowercase"
        | "MakeTextUppercase" | "uppercase" | "lowercase" | "ensuremath_" | "IEEEauthorblockN" | "IEEEauthorblockA"
        | "centerline" | "leftline" | "rightline" | "boxed" | "acs" | "acl" => "c",
        "foreignlanguage" => "omc",
        "hyperref" => "oc",
        "hyperlink" | "hypertarget" => "mc",
        "texorpdfstring" => "cm",
        "smash" | "makecell" | "shortstack" => "oc",
        "colorbox" => "omc",
        "fcolorbox" => "ommc",
        "ac" | "gls" | "Gls" | "glspl" | "acrshort" | "acrlong" | "acrfull" => "c",
        _ => return None,
    })
}

/// Commands with no arguments that carry no content (no warning).
fn ignorable(name: &str) -> bool {
    matches!(
        name,
        "noindent" | "indent" | "smallskip" | "medskip" | "bigskip" | "vfill" | "vfil" | "protect" | "relax" | "null"
            | "nobreak" | "ignorespaces" | "unskip" | "leavevmode" | "onehalfspacing" | "doublespacing"
            | "singlespacing" | "frenchspacing" | "nonfrenchspacing" | "sloppy" | "fussy" | "makeatletter"
            | "makeatother" | "raggedbottom" | "flushbottom" | "FloatBarrier" | "balance" | "frontmatter"
            | "mainmatter" | "backmatter" | "listoffigures" | "listoftables" | "normalsize" | "small"
            | "footnotesize" | "scriptsize" | "tiny" | "large" | "Large" | "LARGE" | "huge" | "Huge" | "selectfont"
            | "IEEEpeerreviewmaketitle" | "IEEEoverridecommandlockouts" | "printindex" | "printglossary"
            | "printglossaries" | "break" | "allowbreak" | "hline" | "toprule" | "midrule" | "bottomrule" | "strut"
            | "mathstrut" | "displaystyle" | "boldmath" | "unboldmath" | "maketitlepage" | "nointerlineskip"
            | "centering_" | "linewidth" | "textwidth" | "columnwidth" | "hskip" | "vskip" | "kern" | "baselineskip"
            | "par_" | "label_" | "sffamily_" | "endinput" | "clearscrheadfoot" | "pagebreak_" | "addlinespace"
            | "morecmidrules" | "endfirsthead" | "endhead" | "endfoot" | "endlastfoot" | "tabularnewline"
            | "arraystretch" | "normalcolor" | "acknowledgments_" | "IEEEPARstart_" | "titlepage" | "thepage"
            | "today_" | "xspace" | "@" | "/" | "-" | "!" | "nolinkurl_" | "hfil" | "hss" | "ttfamily_"
    )
}

fn is_safe_inline_cmd(name: &str) -> bool {
    accent_table(name).is_some()
        || text_sym(name).is_some()
        || matches!(
            name,
            "bfseries"
                | "bf"
                | "mdseries"
                | "itshape"
                | "it"
                | "slshape"
                | "sl"
                | "em"
                | "upshape"
                | "ttfamily"
                | "tt"
                | "sffamily"
                | "sf"
                | "rmfamily"
                | "rm"
                | "scshape"
                | "sc"
                | "normalfont"
                | "textbf"
                | "textmd"
                | "textit"
                | "textsl"
                | "textup"
                | "emph"
                | "enquote"
                | "textquote"
                | "underline"
                | "uline"
                | "uuline"
                | "uwave"
                | "texttt"
                | "textsc"
                | "textsf"
                | "textrm"
                | "textsuperscript"
                | "textsubscript"
                | "sout"
                | "st"
                | "xout"
                | "cancel"
                | "strikeout"
                | "hl"
                | "highlight"
                | "textcolor"
                | "color"
                | "verb"
                | "href"
                | "url"
                | "nolinkurl"
                | "path"
                | "("
                | "ensuremath"
                | "hspace"
                | "hspace*"
                | "and"
                | "And"
                | "AND"
                | "\\"
                | "newline"
                | "mbox"
                | "hbox"
                | "text"
                | "textnormal"
                | "NoCaseChange"
                | "MakeUppercase"
                | "MakeLowercase"
                | "MakeTextUppercase"
                | "uppercase"
                | "lowercase"
                | "texorpdfstring"
                | "foreignlanguage"
                | "fbox"
                | "boxed"
        )
}

impl<'a> Conv<'a> {
    fn parse(&mut self, toks: &[Tok], st: &mut St, b: &mut Builder) {
        if self.depth >= MAX_PARSE_DEPTH {
            self.warn("Document nesting is too deep; deeply nested content was flattened.");
            let t = plain(toks);
            if !t.is_empty() {
                b.text(&t, st.fmt);
            }
            return;
        }
        self.depth += 1;
        let mut no_close = false;
        let mut i = 0;
        while i < toks.len() {
            match &toks[i] {
                Tok::Ch('$') => {
                    let n = toks.len();
                    if toks.get(i + 1) == Some(&Tok::Ch('$')) {
                        let start = i + 2;
                        let mut j = start;
                        let mut depth = 0usize;
                        let mut found = false;
                        while j < n {
                            if depth == 0 && toks[j] == Tok::Par {
                                break;
                            }
                            if depth == 0 && j + 1 < n && toks[j] == Tok::Ch('$') && toks[j + 1] == Tok::Ch('$') {
                                found = true;
                                break;
                            }
                            match toks[j] {
                                Tok::Open => depth += 1,
                                Tok::Close => depth = depth.saturating_sub(1),
                                _ => {}
                            }
                            j += 1;
                        }
                        if found {
                            let src = math_src(&toks[start.min(j)..j]);
                            if st.safe_inline || st.inline_only {
                                self.inline_math(&src, b);
                            } else {
                                self.display("displaymath", &src, st, b);
                            }
                            i = (j + 2).min(n);
                        } else {
                            self.warn("An unmatched $$ was kept as text.");
                            b.text("$$", st.fmt);
                            i += 2;
                        }
                    } else {
                        let start = i + 1;
                        let mut j = start;
                        let mut depth = 0usize;
                        while j < n {
                            if depth == 0 && (toks[j] == Tok::Ch('$') || toks[j] == Tok::Par) {
                                break;
                            }
                            match toks[j] {
                                Tok::Open => depth += 1,
                                Tok::Close => depth = depth.saturating_sub(1),
                                _ => {}
                            }
                            j += 1;
                        }
                        if j < n && depth == 0 && toks[j] == Tok::Ch('$') {
                            let src = math_src(&toks[start..j]);
                            self.inline_math(&src, b);
                            i = j + 1;
                        } else {
                            self.warn("An unmatched $ was kept as text.");
                            b.ch('$', st.fmt);
                            i += 1;
                        }
                    }
                }
                Tok::Ch('~') => {
                    b.ch('\u{00A0}', st.fmt);
                    i += 1;
                }
                Tok::Ch('&') => i += 1,
                Tok::Ch(c) => {
                    b.ch(*c, st.fmt);
                    i += 1;
                }
                Tok::Space => {
                    b.space(st.fmt);
                    i += 1;
                }
                Tok::Par => {
                    if st.safe_inline || st.inline_only {
                        b.space(st.fmt);
                    } else {
                        b.flush(st);
                    }
                    i += 1;
                }
                Tok::Open => {
                    if no_close {
                        i += 1;
                        continue;
                    }
                    let (j, saw_close) = match_close_checked(toks, i);
                    if j >= toks.len() {
                        self.warn("Unbalanced braces: a group was not closed.");
                        if !saw_close {
                            no_close = true;
                            i += 1;
                            continue;
                        }
                    }
                    let mut st2 = st.clone();
                    self.parse(&toks[i + 1..j.min(toks.len())], &mut st2, b);
                    i = j + 1;
                }
                Tok::Close => {
                    self.warn("Unbalanced braces: an extra } was ignored.");
                    i += 1;
                }
                Tok::Begin(name) => {
                    let j = match_end(toks, i, name);
                    if j >= toks.len() && !st.safe_inline {
                        self.warn(format!("\\begin{{{name}}} has no matching \\end."));
                    }
                    if !st.safe_inline {
                        let name = name.clone();
                        self.env(&name, &toks[i + 1..j.min(toks.len())], st, b);
                    }
                    i = j + 1;
                }
                Tok::End(_) | Tok::Param(_) => i += 1,
                Tok::Verb(s) => {
                    b.text(s, Fmt { tt: true, raw: true, ..st.fmt });
                    i += 1;
                }
                Tok::VerbEnv(v) => {
                    if !st.safe_inline {
                        self.code_block(&v.body, st, b);
                    }
                    i += 1;
                }
                Tok::Cmd(name) => {
                    i += 1;
                    self.command(name, toks, &mut i, st, b);
                }
            }
        }
        self.depth -= 1;
    }

    /// Parse tokens as inline content (paragraph breaks become spaces).
    fn inlines(&mut self, toks: &[Tok], st: &St) -> Vec<Inline> {
        if self.depth >= MAX_PARSE_DEPTH {
            self.warn("Document nesting is too deep; deeply nested content was flattened.");
            let t = plain(toks);
            return if t.is_empty() { Vec::new() } else { vec![Inline::T(t, st.fmt)] };
        }
        let mut b = Builder::default();
        let mut st2 = st.clone();
        st2.list = None;
        st2.float = None;
        st2.inline_only = true;
        self.parse(toks, &mut st2, &mut b);
        let mut out = Vec::new();
        for blk in b.blocks {
            if let Block::P(p) = blk {
                if !out.is_empty() {
                    out.push(Inline::T(" ".into(), Fmt::default()));
                }
                out.extend(p.inl);
            }
        }
        if !b.cur.is_empty() && !out.is_empty() {
            out.push(Inline::T(" ".into(), Fmt::default()));
        }
        out.extend(b.cur);
        trim_inlines(&mut out);
        out
    }

    /// Safely parse untrusted BibTeX LaTeX text in restricted inline-only mode, preserving raw `%`.
    fn bib_inlines(&mut self, latex: &str, st: &St) -> Vec<Inline> {
        let escaped = escape_bib_percent(latex);
        let toks = tokenize(&escaped);
        let mut st2 = st.clone();
        st2.safe_inline = true;
        st2.inline_only = true;
        self.inlines(&toks, &st2)
    }

    fn styled(&mut self, toks: &[Tok], st: &St, b: &mut Builder, f: impl FnOnce(&mut Fmt)) {
        let mut s2 = st.clone();
        f(&mut s2.fmt);
        self.parse(toks, &mut s2, b);
    }

    fn content_spec(&mut self, spec: &str, toks: &[Tok], i: &mut usize, st: &St, b: &mut Builder) {
        for c in spec.chars() {
            match c {
                'o' => {
                    opt(toks, i);
                }
                'm' => {
                    arg(toks, i);
                }
                's' => {
                    star(toks, i);
                }
                'p' => paren(toks, i),
                'c' => {
                    let a = arg(toks, i);
                    let mut s2 = st.clone();
                    self.parse(a, &mut s2, b);
                }
                _ => {}
            }
        }
    }

    fn command(&mut self, name: &str, toks: &[Tok], i: &mut usize, st: &mut St, b: &mut Builder) {
        if st.safe_inline && !is_safe_inline_cmd(name) {
            match name {
                "lstinputlisting" | "VerbatimInput" | "graphicspath" | "input" | "include" | "bibliography"
                | "addbibresource" | "label" | "thanks" | "footnote" | "footnotetext" | "title" | "author"
                | "date" | "subtitle" => {
                    opt(toks, i);
                    arg(toks, i);
                }
                "inputminted" => {
                    opt(toks, i);
                    arg(toks, i);
                    arg(toks, i);
                }
                "includegraphics" => {
                    star(toks, i);
                    opt(toks, i);
                    opt(toks, i);
                    arg(toks, i);
                }
                "caption" | "captionof" => {
                    star(toks, i);
                    if name == "captionof" {
                        arg(toks, i);
                    }
                    opt(toks, i);
                    arg(toks, i);
                }
                "setcounter" | "numberwithin" | "counterwithin" => {
                    star(toks, i);
                    opt(toks, i);
                    arg(toks, i);
                    arg(toks, i);
                }
                "definecolor" => {
                    arg(toks, i);
                    arg(toks, i);
                    arg(toks, i);
                }
                "[" => {
                    let j = toks[*i..]
                        .iter()
                        .position(|t| matches!(t, Tok::Cmd(c) if c == "]"))
                        .map(|p| p + *i)
                        .unwrap_or(toks.len());
                    let src = math_src(&toks[*i..j]);
                    self.inline_math(&src, b);
                    *i = (j + 1).min(toks.len());
                }
                "ref" | "eqref" | "autoref" | "Autoref" | "cref" | "Cref" | "pageref" | "nameref" | "cite"
                | "citep" | "citet" | "parencite" | "textcite" | "autocite" => {
                    star(toks, i);
                    opt(toks, i);
                    opt(toks, i);
                    arg(toks, i);
                }
                "newcommand" | "renewcommand" | "providecommand" | "DeclareRobustCommand" | "newenvironment"
                | "renewenvironment" | "provideenvironment" => {
                    star(toks, i);
                    arg(toks, i);
                    opt(toks, i);
                    opt(toks, i);
                    arg(toks, i);
                    if name.ends_with("environment") {
                        arg(toks, i);
                    }
                }
                "def" | "gdef" | "edef" | "xdef" => {
                    arg(toks, i);
                    arg(toks, i);
                }
                _ => {
                    if let Some(spec) = arg_spec(name) {
                        for c in spec.chars() {
                            match c {
                                'o' => {
                                    opt(toks, i);
                                }
                                'm' | 'c' => {
                                    arg(toks, i);
                                }
                                's' => {
                                    star(toks, i);
                                }
                                'p' => paren(toks, i),
                                _ => {}
                            }
                        }
                    } else if toks.get(*i) == Some(&Tok::Ch('[')) {
                        opt(toks, i);
                    }
                }
            }
            return;
        }
        if st.algo && self.algo_cmd(name, toks, i, st, b) {
            return;
        }
        if let Some(level) = sec_level(name) {
            let force_unnumbered = matches!(name, "addchap" | "addsec");
            self.heading(level, force_unnumbered, toks, i, st, b);
            return;
        }
        if accent_table(name).is_some() {
            let a = arg(toks, i);
            let base = match a.first() {
                Some(Tok::Cmd(c)) if c == "i" => "i".to_string(),
                Some(Tok::Cmd(c)) if c == "j" => "j".to_string(),
                _ => plain(a),
            };
            b.text(&compose(name, &base), st.fmt);
            return;
        }
        let f = st.fmt;
        match name {
            // ---- metadata and structure ----
            "title" | "author" | "date" | "subtitle" => {
                opt(toks, i);
                let a = arg(toks, i).to_vec();
                match name {
                    "title" => {
                        self.title = Some(a);
                        self.title_parsed = false;
                    }
                    "author" => {
                        self.author = Some(a);
                        self.author_parsed = false;
                    }
                    "date" => self.date = Some(a),
                    _ => self.subtitle = Some(a),
                }
            }
            "maketitle" => self.maketitle(st, b),
            "tableofcontents" => {
                if !st.inline_only {
                    b.flush(st);
                    b.blocks.push(Block::Toc);
                }
            }
            "newpage" | "clearpage" | "cleardoublepage" | "pagebreak" => {
                opt(toks, i);
                if !st.inline_only {
                    b.flush(st);
                    b.blocks.push(Block::P(Para { inl: vec![Inline::PageBr], ..Default::default() }));
                }
            }
            "\\" | "newline" | "linebreak" | "cr" | "tabularnewline" => {
                star(toks, i);
                let mut k = *i;
                if let Some(o) = opt(toks, &mut k) {
                    if length_in(&detok(o), 1.0).is_some() || o.is_empty() {
                        *i = k;
                    }
                }
                b.push_br();
            }
            "par" => b.flush(st),
            "appendix" => {
                self.appendix = true;
                let top = self.top_level();
                self.sec[top] = 0;
            }
            "item" => {
                let label = opt(toks, i);
                b.flush(st);
                match st.list {
                    Some(l) => {
                        if l.desc || label.is_some() {
                            b.item = Some(false);
                            if let Some(lab) = label {
                                let mut lf = st.fmt;
                                if l.desc {
                                    lf.b = true;
                                }
                                let mut s2 = st.clone();
                                s2.fmt = lf;
                                let inl = self.inlines(lab, &s2);
                                b.cur.extend(inl);
                                b.text(" ", st.fmt);
                            }
                        } else {
                            b.item = Some(true);
                        }
                    }
                    None => {
                        b.text("• ", st.fmt);
                    }
                }
            }
            "centering" => st.align = Some(Jc::Center),
            "raggedright" => st.align = Some(Jc::Left),
            "raggedleft" => st.align = Some(Jc::Right),
            // ---- font switches ----
            "bfseries" | "bf" => st.fmt.b = true,
            "mdseries" => st.fmt.b = false,
            "itshape" | "it" | "slshape" | "sl" => st.fmt.i = true,
            "em" => st.fmt.i = !st.fmt.i,
            "upshape" => st.fmt.i = false,
            "ttfamily" | "tt" => st.fmt.tt = true,
            "sffamily" | "sf" => st.fmt.sf = true,
            "rmfamily" | "rm" => {
                st.fmt.tt = false;
                st.fmt.sf = false;
            }
            "scshape" | "sc" => st.fmt.sc = true,
            "normalfont" => {
                st.fmt = Fmt { color: st.fmt.color, ..Fmt::default() };
            }
            // ---- inline formatting ----
            "textbf" => self.styled(arg(toks, i), st, b, |f| f.b = true),
            "textmd" => self.styled(arg(toks, i), st, b, |f| f.b = false),
            "textit" | "textsl" => self.styled(arg(toks, i), st, b, |f| f.i = true),
            "textup" => self.styled(arg(toks, i), st, b, |f| f.i = false),
            "emph" => self.styled(arg(toks, i), st, b, |f| f.i = !f.i),
            // csquotes: \enquote{..} (curly double quotes), \enquote*{..} (single quotes).
            "enquote" | "textquote" => {
                let single = star(toks, i);
                b.text(if single { "‘" } else { "“" }, st.fmt);
                self.styled(arg(toks, i), st, b, |_| {});
                b.text(if single { "’" } else { "”" }, st.fmt);
            }
            "underline" | "uline" | "uuline" | "uwave" => self.styled(arg(toks, i), st, b, |f| f.u = true),
            "texttt" => self.styled(arg(toks, i), st, b, |f| f.tt = true),
            "textsc" => self.styled(arg(toks, i), st, b, |f| f.sc = true),
            "textsf" => self.styled(arg(toks, i), st, b, |f| f.sf = true),
            "textrm" => self.styled(arg(toks, i), st, b, |f| {
                f.tt = false;
                f.sf = false
            }),
            "textsuperscript" => self.styled(arg(toks, i), st, b, |f| f.sup = true),
            "textsubscript" => self.styled(arg(toks, i), st, b, |f| f.sub = true),
            "sout" | "st" | "xout" | "cancel" | "strikeout" => self.styled(arg(toks, i), st, b, |f| f.s = true),
            "hl" | "highlight" => self.styled(arg(toks, i), st, b, |f| f.hl = true),
            "textcolor" => {
                let model = opt(toks, i).map(|o| plain(o).trim().to_string());
                let c = plain(arg(toks, i));
                let col = match model.as_deref().filter(|m| !m.is_empty()) {
                    Some(m) => parse_color(m, &c),
                    None => self.color(&c),
                };
                self.styled(arg(toks, i), st, b, |f| f.color = col.or(f.color));
            }
            "color" => {
                let model = opt(toks, i).map(|o| plain(o).trim().to_string());
                let c = plain(arg(toks, i));
                let col = match model.as_deref().filter(|m| !m.is_empty()) {
                    Some(m) => parse_color(m, &c),
                    None => self.color(&c),
                };
                if let Some(col) = col {
                    st.fmt.color = Some(col);
                }
            }
            "definecolor" => {
                let n = plain(arg(toks, i)).trim().to_string();
                let model = plain(arg(toks, i)).trim().to_string();
                let v = plain(arg(toks, i));
                if let Some(c) = parse_color(&model, &v) {
                    self.colors.insert(n, c);
                }
            }
            "verb" => {
                if let Some(Tok::Verb(s)) = toks.get(*i) {
                    b.text(s, Fmt { tt: true, raw: true, ..f });
                    *i += 1;
                }
            }
            // ---- notes and links ----
            "footnote" | "footnotetext" | "thanks" => {
                opt(toks, i);
                let a = arg(toks, i);
                self.footnote(a, st, b);
            }
            "footnotemark" => {
                opt(toks, i);
            }
            "href" => {
                opt(toks, i);
                let url = match toks.get(*i) {
                    Some(Tok::Verb(s)) => {
                        *i += 1;
                        s.clone()
                    }
                    _ => detok(arg(toks, i)),
                };
                let text = arg(toks, i);
                let inl = self.inlines(text, st);
                b.push(Inline::Link(clean_url(&url), inl));
            }
            "url" | "nolinkurl" | "path" => {
                let u = match toks.get(*i) {
                    Some(Tok::Verb(s)) => {
                        *i += 1;
                        s.clone()
                    }
                    _ => detok(arg(toks, i)),
                };
                let u = clean_url(&u);
                let t = Inline::T(u.clone(), Fmt { raw: true, ..f });
                if name == "url" {
                    b.push(Inline::Link(u, vec![t]));
                } else {
                    b.push(t);
                }
            }
            // ---- references and citations ----
            "ref" | "eqref" | "autoref" | "Autoref" | "cref" | "Cref" | "pageref" | "nameref" | "vref" | "cpageref"
            | "autopageref" | "labelcref" | "subref" => {
                star(toks, i);
                arg(toks, i);
                self.unresolved_refs += 1;
                b.text(if name == "eqref" { "(??)" } else { "??" }, f);
            }
            "cite" | "citep" | "citet" | "parencite" | "textcite" | "autocite" | "Cite" | "Citep" | "Citet"
            | "Parencite" | "Textcite" | "Autocite" | "citealp" | "citealt" | "citeauthor" | "Citeauthor"
            | "citeyear" | "citeyearpar" | "footcite" | "smartcite" | "supercite" | "citenum" | "fullcite" => {
                self.cite(name, toks, i, st, b)
            }
            "nocite" => {
                let keys = plain(arg(toks, i));
                for k in keys.split(',').map(|k| k.trim()).filter(|k| !k.is_empty()) {
                    if k == "*" {
                        self.nocite_all = true;
                    } else if self.bib.contains_key(k) && !self.cite_num.contains_key(k) {
                        self.cite_order.push(k.to_string());
                        self.cite_num.insert(k.to_string(), self.cite_order.len());
                    }
                }
            }
            "bibliography" | "printbibliography" => {
                let o = opt(toks, i).map(plain);
                if name == "bibliography" {
                    arg(toks, i);
                }
                let title = o.and_then(|o| {
                    split_top(&o).into_iter().find_map(|p| {
                        p.split_once('=').filter(|(k, _)| k.trim() == "title").map(|(_, v)| v.trim().trim_matches(|c| c == '{' || c == '}').to_string())
                    })
                });
                b.flush(st);
                b.blocks.push(Block::Bib(title));
            }
            "bibitem" => {
                opt(toks, i);
                arg(toks, i);
            }
            // ---- floats ----
            "includegraphics" => self.include_graphics(toks, i, st, b),
            "caption" => {
                let kind = st.float.unwrap_or(Float::Figure);
                self.caption(kind, toks, i, st, b);
            }
            "captionof" => {
                star(toks, i);
                let k = plain(arg(toks, i));
                let kind = if k.trim() == "table" { Float::Table } else { Float::Figure };
                self.caption(kind, toks, i, st, b);
            }
            "subfloat" | "subfigure" | "subcaptionbox" => {
                let cap = opt(toks, i).map(|c| c.to_vec());
                let cap = if name == "subcaptionbox" { Some(arg(toks, i).to_vec()) } else { cap };
                let content = arg(toks, i);
                b.flush(st);
                let mut s2 = st.clone();
                s2.float = Some(Float::Sub);
                self.parse(content, &mut s2, b);
                b.flush(&s2);
                if let Some(c) = cap {
                    self.sub_fig = self.sub_fig.saturating_add(1);
                    let mut inl = vec![Inline::T(format!("({}) ", letter(self.sub_fig, false)), Fmt::default())];
                    inl.extend(self.inlines(&c, &St::default()));
                    b.blocks.push(Block::P(Para { style: Some("Caption"), jc: Some(Jc::Center), inl, ..Default::default() }));
                }
            }
            // ---- math ----
            "(" => {
                let j = toks[*i..]
                    .iter()
                    .position(|t| matches!(t, Tok::Cmd(c) if c == ")"))
                    .map(|p| p + *i)
                    .unwrap_or(toks.len());
                let src = math_src(&toks[*i..j]);
                self.inline_math(&src, b);
                *i = (j + 1).min(toks.len());
            }
            "[" => {
                let j = toks[*i..]
                    .iter()
                    .position(|t| matches!(t, Tok::Cmd(c) if c == "]"))
                    .map(|p| p + *i)
                    .unwrap_or(toks.len());
                let src = math_src(&toks[*i..j]);
                if st.inline_only {
                    self.inline_math(&src, b);
                } else {
                    self.display("\\[", &src, st, b);
                }
                *i = (j + 1).min(toks.len());
            }
            "ensuremath" => {
                let a = arg(toks, i);
                let src = math_src(a);
                self.inline_math(&src, b);
            }
            // ---- theorem setup, counters ----
            "newtheorem" => self.newtheorem(toks, i),
            "theoremstyle" => {
                let s = plain(arg(toks, i));
                self.thm_style = match s.trim() {
                    "definition" => ThmStyle::Definition,
                    "remark" => ThmStyle::Remark,
                    _ => ThmStyle::Plain,
                };
            }
            "numberwithin" | "counterwithin" => {
                star(toks, i);
                opt(toks, i);
                let c = plain(arg(toks, i)).trim().to_string();
                let w = plain(arg(toks, i)).trim().to_string();
                if let Some(l) = sec_level(&w) {
                    self.within.insert(c, l);
                }
            }
            "setcounter" => {
                let c = plain(arg(toks, i)).trim().to_string();
                let v: i64 = plain(arg(toks, i)).trim().parse().unwrap_or(0);
                if c == "secnumdepth" {
                    self.secnumdepth = v.clamp(-2, 10) as i32;
                    self.secnumdepth_set = true;
                } else if let Some(l) = sec_level(&c) {
                    self.sec[l] = v.clamp(0, 100_000) as u32;
                } else {
                    self.counters.insert(c, v.clamp(0, 100_000) as u32);
                }
            }
            "graphicspath" => {
                let a = arg(toks, i);
                let mut k = 0;
                while k < a.len() {
                    if a[k] == Tok::Open {
                        let j = match_close(a, k);
                        let gp = plain(&a[k + 1..j.min(a.len())]).trim().to_string();
                        if is_safe_rel_path(&gp) {
                            self.graphics_paths.push(gp);
                        }
                        k = j + 1;
                    } else {
                        k += 1;
                    }
                }
            }
            "lstinputlisting" | "inputminted" | "VerbatimInput" => {
                opt(toks, i);
                if name == "inputminted" {
                    arg(toks, i);
                }
                let p = plain(arg(toks, i)).trim().to_string();
                match self.resolve_file(&p) {
                    Some(path) => match read_capped(&path, MAX_TEXT_FILE_BYTES) {
                        Ok(bytes) => {
                            let text = String::from_utf8_lossy(&bytes);
                            self.code_block(&text, st, b);
                        }
                        Err(e) => {
                            self.warn(format!("Listing file skipped ({e}): {p}"));
                            b.text(&format!("[Missing listing: {p}]"), f);
                        }
                    },
                    None => {
                        self.warn(format!("Listing file not found: {p}"));
                        b.text(&format!("[Missing listing: {p}]"), f);
                    }
                }
            }
            "today" => b.text(&today(), f),
            "hspace" | "hspace*" | "hskip_" => {
                star(toks, i);
                arg(toks, i);
                b.text(" ", f);
            }
            "and" | "And" | "AND" => b.text(", ", f),
            "multicolumn" => {
                arg(toks, i);
                arg(toks, i);
                let c = arg(toks, i);
                self.parse(c, &mut st.clone(), b);
            }
            "multirow" => {
                opt(toks, i);
                arg(toks, i);
                opt(toks, i);
                arg(toks, i);
                opt(toks, i);
                let c = arg(toks, i);
                self.parse(c, &mut st.clone(), b);
            }
            "cline" | "cmidrule" | "specialrule" | "hhline" | "rowcolor" | "cellcolor" | "arrayrulecolor" => {
                paren(toks, i);
                opt(toks, i);
                paren(toks, i);
                arg(toks, i);
                if name == "specialrule" {
                    arg(toks, i);
                    arg(toks, i);
                }
            }
            _ => {
                if let Some(s) = text_sym(name) {
                    b.text(s, f);
                    // `\LaTeX{}` style empty group
                    if toks.get(*i) == Some(&Tok::Open) && toks.get(*i + 1) == Some(&Tok::Close) {
                        *i += 2;
                    }
                    return;
                }
                if let Some(spec) = arg_spec(name) {
                    let st2 = st.clone();
                    self.content_spec(spec, toks, i, &st2, b);
                    if name == "vspace" && st.list.is_none() {
                        // vertical space: no content
                    }
                    return;
                }
                if ignorable(name) {
                    if name == "addlinespace" {
                        opt(toks, i);
                    }
                    return;
                }
                if self.theorems.contains_key(name) {
                    return;
                }
                self.unknown_cmds.insert(name.to_string());
                if toks.get(*i) == Some(&Tok::Ch('[')) {
                    opt(toks, i);
                }
            }
        }
    }

    fn color(&self, name: &str) -> Option<u32> {
        let n = name.trim();
        self.colors.get(n).copied().or_else(|| named_color(n))
    }

    fn is_within_resource_dirs(&self, p: &Path) -> Option<PathBuf> {
        if is_unc_path(p) || self.canon_resource_dirs.is_empty() {
            return None;
        }
        let canon = std::fs::canonicalize(p).ok()?;
        if !canon.is_file() {
            return None;
        }
        self.canon_resource_dirs.iter().any(|d| canon.starts_with(d)).then_some(canon)
    }

    fn resolve_file(&self, p: &str) -> Option<PathBuf> {
        let p = p.trim().trim_matches('"');
        if p.is_empty() || is_unc_raw(p) {
            return None;
        }
        let path = Path::new(p);
        if path.is_absolute() {
            if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                return None;
            }
            return self.is_within_resource_dirs(path);
        }
        if !is_safe_rel_path(p) {
            return None;
        }
        for d in &self.canon_resource_dirs {
            if let Some(canon) = self.is_within_resource_dirs(&d.join(p)) {
                return Some(canon);
            }
        }
        None
    }

    fn footnote(&mut self, a: &[Tok], st: &St, b: &mut Builder) {
        if st.in_note {
            b.trim_trailing_space();
            b.text(" (", st.fmt);
            let inl = self.inlines(a, st);
            b.cur.extend(inl);
            b.text(")", st.fmt);
            return;
        }
        let mut nb = Builder::default();
        let mut nst = St { in_note: true, pstyle: Some("FootnoteText"), ..St::default() };
        self.parse(a, &mut nst, &mut nb);
        nb.flush(&nst);
        b.trim_trailing_space();
        b.push(Inline::Note(nb.blocks));
    }

    fn heading(&mut self, level: usize, force_unnumbered: bool, toks: &[Tok], i: &mut usize, st: &mut St, b: &mut Builder) {
        let starred = star(toks, i) || force_unnumbered;
        opt(toks, i);
        let title = arg(toks, i);
        b.flush(st);
        let mut prefix = String::new();
        let numbered = !starred && (level == 0 || (level as i32 - 1) <= self.secnumdepth) && level >= self.top_level().min(level);
        if !starred {
            self.bump_section(level);
        }
        if numbered && !(level > 0 && level < self.top_level()) {
            prefix = if level == 0 {
                format!("Part {} ", self.sec_number(0))
            } else {
                format!("{} ", self.sec_number(level))
            };
        }
        let h = if level == 0 { 1 } else { (level as i32 - self.top_level() as i32 + 1).clamp(1, 6) };
        let style: &'static str = ["Heading1", "Heading2", "Heading3", "Heading4", "Heading5", "Heading6"][(h - 1) as usize];
        let mut inl = Vec::new();
        if !prefix.is_empty() {
            inl.push(Inline::T(prefix, Fmt::default()));
        }
        let hst = St::default();
        inl.extend(self.inlines(title, &hst));
        let pb = self.chapters && level <= 1;
        b.blocks.push(Block::P(Para { style: Some(style), inl, keep_next: true, page_break_before: pb, ..Default::default() }));
    }

    fn maketitle(&mut self, st: &St, b: &mut Builder) {
        b.flush(st);
        let base = St::default();
        if let Some(t) = self.title.clone() {
            let inl = self.inlines(&t, &base);
            self.title_text = inl_text(&inl);
            self.title_parsed = true;
            if !inl.is_empty() {
                b.blocks.push(Block::P(Para { style: Some("Title"), inl, ..Default::default() }));
            }
        }
        if let Some(t) = self.subtitle.clone() {
            let inl = self.inlines(&t, &base);
            if !inl.is_empty() {
                b.blocks.push(Block::P(Para { style: Some("Subtitle"), inl, ..Default::default() }));
            }
        }
        if let Some(a) = self.author.clone() {
            let mut names = Vec::new();
            for part in split_authors(&a) {
                let inl = self.inlines(&part, &base);
                names.push(inl_text(&inl).lines().next().unwrap_or("").trim().to_string());
                if !inl.is_empty() {
                    b.blocks.push(Block::P(Para { style: Some("Author"), inl, ..Default::default() }));
                }
            }
            self.author_text = names.join("; ");
            self.author_parsed = true;
        }
        let date = match self.date.clone() {
            Some(d) => self.inlines(&d, &base),
            None => vec![Inline::T(today(), Fmt::default())],
        };
        if !date.is_empty() {
            b.blocks.push(Block::P(Para { style: Some("Date"), inl: date, ..Default::default() }));
        }
    }

    fn cite_label(&mut self, key: &str) -> Option<String> {
        if let Some((n, label)) = self.bibitems.get(key) {
            return Some(label.clone().unwrap_or_else(|| n.to_string()));
        }
        if let Some(n) = self.cite_num.get(key) {
            return Some(n.to_string());
        }
        if self.bib.contains_key(key) {
            self.cite_order.push(key.to_string());
            let n = self.cite_order.len();
            self.cite_num.insert(key.to_string(), n);
            return Some(n.to_string());
        }
        self.warn(format!("Citation key not found: {key}"));
        None
    }

    fn cite(&mut self, name: &str, toks: &[Tok], i: &mut usize, st: &St, b: &mut Builder) {
        star(toks, i);
        let o1 = opt(toks, i);
        let o2 = opt(toks, i);
        let keys: Vec<String> =
            plain(arg(toks, i)).split(',').map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect();
        let (pre, post) = if o2.is_some() { (o1, o2) } else { (None, o1) };
        let f = st.fmt;
        let labels: Vec<String> = keys.iter().map(|k| self.cite_label(k).unwrap_or_else(|| "?".into())).collect();
        let lname = name.to_lowercase();
        match lname.as_str() {
            "citet" | "textcite" | "citealt" => {
                for (n, k) in keys.iter().enumerate() {
                    if n > 0 {
                        b.text(", ", f);
                    }
                    let who = self.bib.get(k).and_then(|e| e.f("author").or(e.f("editor")).map(last_names));
                    if let Some(who) = who {
                        let inl = self.bib_inlines(&who, st);
                        b.cur.extend(inl);
                        b.text("\u{00A0}", f);
                    }
                    b.text(&format!("[{}]", labels[n]), f);
                }
            }
            "citeauthor" => {
                let mut first = true;
                for k in &keys {
                    if let Some(who) = self.bib.get(k).and_then(|e| e.f("author").or(e.f("editor")).map(last_names)) {
                        if !first {
                            b.text(", ", f);
                        }
                        first = false;
                        let inl = self.bib_inlines(&who, st);
                        b.cur.extend(inl);
                    }
                }
            }
            "citeyear" | "citeyearpar" => {
                let years: Vec<String> = keys.iter().filter_map(|k| self.bib.get(k).and_then(bib_year)).collect();
                let s = years.join(", ");
                b.text(&if lname == "citeyearpar" { format!("({s})") } else { s }, f);
            }
            "footcite" | "fullcite" => {
                let mut nb = Builder::default();
                let nst = St { in_note: true, pstyle: Some("FootnoteText"), ..St::default() };
                for k in &keys {
                    if let Some(e) = self.bib.get(k).cloned() {
                        let (latex, _) = format_entry(&e);
                        let inl = self.bib_inlines(&latex, &nst);
                        nb.cur.extend(inl);
                        nb.text(" ", Fmt::default());
                    }
                }
                nb.flush(&nst);
                if lname == "fullcite" {
                    for blk in nb.blocks {
                        if let Block::P(p) = blk {
                            b.cur.extend(p.inl);
                        }
                    }
                } else {
                    b.trim_trailing_space();
                    b.push(Inline::Note(nb.blocks));
                }
            }
            _ => {
                let bare = lname == "citealp" || lname == "citenum";
                if !bare {
                    b.text("[", f);
                }
                if let Some(p) = pre {
                    let inl = self.inlines(p, st);
                    if !inl.is_empty() {
                        b.cur.extend(inl);
                        b.text(" ", f);
                    }
                }
                b.text(&labels.join(", "), f);
                if let Some(p) = post {
                    let inl = self.inlines(p, st);
                    if !inl.is_empty() {
                        b.text(", ", f);
                        b.cur.extend(inl);
                    }
                }
                if !bare {
                    b.text("]", f);
                }
            }
        }
    }

    fn render_bibliography(&mut self, title: Option<String>) -> Vec<Block> {
        if self.nocite_all {
            for k in self.bib_order.clone() {
                if !self.cite_num.contains_key(&k) {
                    self.cite_order.push(k.clone());
                    self.cite_num.insert(k, self.cite_order.len());
                }
            }
        }
        if self.cite_order.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let t = title.unwrap_or_else(|| if self.chapters { "Bibliography".into() } else { "References".into() });
        out.push(Block::P(Para {
            style: Some("Heading1"),
            inl: vec![Inline::T(t, Fmt::default())],
            keep_next: true,
            page_break_before: self.chapters,
            ..Default::default()
        }));
        for (n, key) in self.cite_order.clone().iter().enumerate() {
            let Some(e) = self.bib.get(key).cloned() else { continue };
            let (latex, link) = format_entry(&e);
            let mut inl = vec![Inline::T(format!("[{}]\t", n + 1), Fmt::default())];
            inl.extend(self.bib_inlines(&latex, &St::default()));
            if let Some(u) = link {
                inl.push(Inline::T(" ".into(), Fmt::default()));
                inl.push(Inline::Link(u.clone(), vec![Inline::T(u, Fmt { raw: true, ..Fmt::default() })]));
            }
            out.push(Block::P(Para { style: Some("Bibliography"), inl, ..Default::default() }));
        }
        out
    }

    fn inline_math(&mut self, src: &str, b: &mut Builder) {
        if src.trim().is_empty() {
            return;
        }
        let o = tex2omml::inline(src);
        for w in o.warnings {
            self.warn(w);
        }
        b.push(Inline::Math(o.xml));
    }

    fn numbered_eq(&self, omath: String, number: String) -> Block {
        Block::P(Para {
            tabs: vec![("center", TW / 2), ("right", TW)],
            inl: vec![Inline::Tab, Inline::Math(omath), Inline::Tab, Inline::T(number, Fmt::default())],
            ..Default::default()
        })
    }

    fn display(&mut self, env: &str, src: &str, st: &St, b: &mut Builder) {
        if st.inline_only {
            let rows: Vec<String> = tex2omml::split_rows(src)
                .into_iter()
                .map(|r| extract_tag(&r).0)
                .filter(|r| !r.trim().is_empty())
                .collect();
            if !rows.is_empty() {
                let o = tex2omml::aligned(&rows);
                for w in o.warnings {
                    self.warn(w);
                }
                b.push(Inline::Math(o.xml));
            }
            return;
        }
        b.flush(st);
        let base = env.trim_end_matches('*');
        let numbered_env = !env.ends_with('*')
            && matches!(base, "equation" | "align" | "gather" | "multline" | "eqnarray" | "flalign" | "alignat" | "xalignat" | "dmath");
        let multi = matches!(base, "align" | "gather" | "multline" | "eqnarray" | "flalign" | "alignat" | "xalignat" | "xxalignat");
        let allow_aln = matches!(base, "align" | "eqnarray" | "flalign" | "alignat" | "xalignat" | "xxalignat");
        let mut warns = Vec::new();
        if !multi || base == "multline" {
            let (src, tag, nonum) = extract_tag(src);
            let number = tag.or_else(|| (numbered_env && !nonum).then(|| format!("({})", self.next_number("equation"))));
            let rows = if base == "multline" { tex2omml::split_rows(&src) } else { vec![src.clone()] };
            match number {
                Some(n) => {
                    let o = tex2omml::aligned(&rows);
                    warns.extend(o.warnings);
                    b.blocks.push(self.numbered_eq(o.xml, n));
                }
                None => {
                    let o = tex2omml::aligned(&rows);
                    warns.extend(o.warnings);
                    b.blocks.push(Block::P(Para { inl: vec![Inline::Math(tex2omml::wrap_para(&o.xml))], ..Default::default() }));
                }
            }
        } else {
            let rows = tex2omml::split_rows(src);
            let any = rows.iter().any(|r| {
                let (_, tag, nonum) = extract_tag(r);
                tag.is_some() || (numbered_env && !nonum)
            });
            if !any {
                let clean: Vec<String> = rows.iter().map(|r| extract_tag(r).0).collect();
                let o = tex2omml::aligned(&clean);
                warns.extend(o.warnings);
                b.blocks.push(Block::P(Para { inl: vec![Inline::Math(tex2omml::wrap_para(&o.xml))], ..Default::default() }));
            } else {
                for r in rows {
                    let (src, tag, nonum) = extract_tag(&r);
                    if src.trim().is_empty() {
                        continue;
                    }
                    let number = tag.or_else(|| (numbered_env && !nonum).then(|| format!("({})", self.next_number("equation"))));
                    let (body, w) = tex2omml::convert_body(&src, allow_aln);
                    warns.extend(w);
                    let omath = format!("<m:oMath>{body}</m:oMath>");
                    match number {
                        Some(n) => {
                            b.blocks.push(self.numbered_eq(omath, n));
                        }
                        None => {
                            b.blocks.push(Block::P(Para { inl: vec![Inline::Math(tex2omml::wrap_para(&omath))], ..Default::default() }));
                        }
                    }
                }
            }
        }
        for w in warns {
            self.warn(w);
        }
    }

    fn code_block(&mut self, body: &str, st: &St, b: &mut Builder) {
        b.flush(st);
        let mut lines: Vec<&str> = body.split('\n').map(|l| l.trim_end_matches('\r')).collect();
        while lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
            lines.pop();
        }
        let start = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(lines.len());
        for l in &lines[start..] {
            let l = l.replace('\t', "    ");
            let inl = if l.is_empty() { Vec::new() } else { vec![Inline::T(l, Fmt { raw: true, ..Fmt::default() })] };
            b.blocks.push(Block::P(Para { style: Some("SourceCode"), inl, ..Default::default() }));
        }
    }

    fn caption(&mut self, kind: Float, toks: &[Tok], i: &mut usize, st: &St, b: &mut Builder) {
        let starred = star(toks, i);
        opt(toks, i);
        let text = arg(toks, i);
        b.flush(st);
        let label = match kind {
            Float::Sub => {
                self.sub_fig = self.sub_fig.saturating_add(1);
                format!("({}) ", letter(self.sub_fig, false))
            }
            _ if starred => String::new(),
            Float::Figure => format!("Figure {}: ", self.next_number("figure")),
            Float::Table => format!("Table {}: ", self.next_number("table")),
            Float::Algorithm => format!("Algorithm {}: ", self.next_number("algorithm")),
        };
        let mut inl = vec![Inline::T(label, Fmt::default())];
        inl.extend(self.inlines(text, &St::default()));
        b.blocks.push(Block::P(Para {
            style: Some("Caption"),
            jc: Some(Jc::Center),
            keep_next: kind == Float::Table,
            inl,
            ..Default::default()
        }));
    }

    fn resolve_image(&self, p: &str) -> Option<PathBuf> {
        let p = p.trim().trim_matches('"');
        if p.is_empty() || is_unc_raw(p) {
            return None;
        }
        let path = Path::new(p);
        let is_abs = path.is_absolute();
        if is_abs {
            if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                return None;
            }
        } else if !is_safe_rel_path(p) {
            return None;
        }
        let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).unwrap_or_default();
        let known = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp");
        let mut names: Vec<String> = vec![p.to_string()];
        if !known {
            for e in [".png", ".jpg", ".jpeg", ".gif", ".bmp"] {
                names.push(format!("{p}{e}"));
            }
            if matches!(ext.as_str(), "pdf" | "eps" | "ps" | "svg") {
                for e in ["png", "jpg"] {
                    let swapped = Path::new(p).with_extension(e);
                    names.push(swapped.to_string_lossy().to_string());
                }
            }
        }
        for n in &names {
            if is_abs {
                if let Some(canon) = self.is_within_resource_dirs(Path::new(n)) {
                    return Some(canon);
                }
            } else {
                for d in &self.canon_resource_dirs {
                    if let Some(canon) = self.is_within_resource_dirs(&d.join(n)) {
                        return Some(canon);
                    }
                    for g in &self.graphics_paths {
                        if let Some(canon) = self.is_within_resource_dirs(&d.join(g).join(n)) {
                            return Some(canon);
                        }
                    }
                }
            }
        }
        None
    }

    fn add_media(&mut self, path: &Path) -> Result<usize, String> {
        let canon = self
            .is_within_resource_dirs(path)
            .ok_or_else(|| "image path outside allowed resource directories".to_string())?;
        if let Some(&k) = self.media_index.get(&canon) {
            return Ok(k);
        }
        let data = read_capped(&canon, MAX_IMAGE_BYTES)?;
        let info = image_info(&data).ok_or_else(|| "unsupported image format".to_string())?;
        let idx = self.media.len();
        let name = format!("image{}.{}", idx + 1, info.ext);
        self.media.push(Media { name, data, info });
        self.media_index.insert(canon, idx);
        Ok(idx)
    }

    fn include_graphics(&mut self, toks: &[Tok], i: &mut usize, st: &St, b: &mut Builder) {
        star(toks, i);
        let opts = opt(toks, i).map(detok).unwrap_or_default();
        opt(toks, i);
        let a = arg(toks, i);
        let p = match a.first() {
            Some(Tok::Verb(v)) => v.clone(),
            _ => plain(a),
        };
        let p = p.trim().to_string();
        let added = match self.resolve_image(&p) {
            Some(path) => self.add_media(&path).map_err(|e| format!("{e}: {p}")),
            None => Err(format!("Missing figure: {p}")),
        };
        match added {
            Ok(idx) => {
                let (cx, cy) = image_size(&self.media[idx].info, &opts, st.width);
                b.push(Inline::Img { media: idx, cx, cy });
            }
            Err(e) => {
                self.warn(format!("Image not included ({e})."));
                b.text(&format!("[Missing figure: {p}]"), Fmt { b: true, ..st.fmt });
            }
        }
    }

    fn newtheorem(&mut self, toks: &[Tok], i: &mut usize) {
        let starred = star(toks, i);
        let name = plain(arg(toks, i)).trim().to_string();
        let shared = opt(toks, i).map(|o| plain(o).trim().to_string());
        let title = arg(toks, i).to_vec();
        let within = opt(toks, i).map(|o| plain(o).trim().to_string());
        if name.is_empty() {
            return;
        }
        let counter = shared.unwrap_or_else(|| name.clone());
        if let Some(l) = within.as_deref().and_then(sec_level) {
            self.within.insert(counter.clone(), l);
        }
        self.theorems.insert(name, Thm { title, counter, numbered: !starred, style: self.thm_style });
    }

    fn algo_cmd(&mut self, name: &str, toks: &[Tok], i: &mut usize, st: &St, b: &mut Builder) -> bool {
        let (kw, nargs, before, after, suffix): (&str, usize, i32, i32, &str) = match name {
            "State" | "STATE" | "Statex" => ("", 0, 0, 0, ""),
            "Require" | "REQUIRE" => ("Require:", 0, 0, 0, ""),
            "Ensure" | "ENSURE" => ("Ensure:", 0, 0, 0, ""),
            "Input" | "KwIn" => ("Input:", 0, 0, 0, ""),
            "Output" | "KwOut" => ("Output:", 0, 0, 0, ""),
            "If" | "IF" => ("if", 1, 0, 1, " then"),
            "ElsIf" | "ELSIF" => ("else if", 1, -1, 1, " then"),
            "Else" | "ELSE" => ("else", 0, -1, 1, ""),
            "EndIf" | "ENDIF" => ("end if", 0, -1, 0, ""),
            "For" | "FOR" => ("for", 1, 0, 1, " do"),
            "ForAll" | "FORALL" => ("for all", 1, 0, 1, " do"),
            "EndFor" | "ENDFOR" => ("end for", 0, -1, 0, ""),
            "While" | "WHILE" => ("while", 1, 0, 1, " do"),
            "EndWhile" | "ENDWHILE" => ("end while", 0, -1, 0, ""),
            "Repeat" | "REPEAT" => ("repeat", 0, 0, 1, ""),
            "Until" | "UNTIL" => ("until", 1, -1, 0, ""),
            "Loop" | "LOOP" => ("loop", 0, 0, 1, ""),
            "EndLoop" | "ENDLOOP" => ("end loop", 0, -1, 0, ""),
            "Procedure" => ("procedure", 2, 0, 1, ""),
            "Function" => ("function", 2, 0, 1, ""),
            "EndProcedure" => ("end procedure", 0, -1, 0, ""),
            "EndFunction" => ("end function", 0, -1, 0, ""),
            "Return" | "RETURN" => {
                b.text("return ", Fmt { b: true, ..st.fmt });
                return true;
            }
            "Comment" | "COMMENT" => {
                let a = arg(toks, i);
                b.text("  ▷ ", st.fmt);
                let mut s2 = st.clone();
                self.parse(a, &mut s2, b);
                return true;
            }
            "Call" => {
                let n = arg(toks, i);
                let a = arg(toks, i);
                let mut s2 = st.clone();
                s2.fmt.sc = true;
                self.parse(n, &mut s2, b);
                b.text("(", st.fmt);
                self.parse(a, &mut st.clone(), b);
                b.text(")", st.fmt);
                return true;
            }
            _ => return false,
        };
        b.flush(st);
        self.algo_indent = (self.algo_indent + before).max(0);
        b.line_ind = Some(self.algo_indent * 360);
        if !kw.is_empty() {
            b.text(kw, Fmt { b: true, ..st.fmt });
            b.text(" ", st.fmt);
        }
        if nargs == 2 {
            let n = arg(toks, i);
            let a = arg(toks, i);
            let mut s2 = st.clone();
            s2.fmt.sc = true;
            self.parse(n, &mut s2, b);
            b.text("(", st.fmt);
            self.parse(a, &mut st.clone(), b);
            b.text(")", st.fmt);
        } else if nargs == 1 {
            let a = arg(toks, i);
            self.parse(a, &mut st.clone(), b);
        }
        if !suffix.is_empty() {
            b.text(suffix, Fmt { b: true, ..st.fmt });
        }
        self.algo_indent = (self.algo_indent + after).max(0);
        true
    }
}

impl Builder {
    fn push(&mut self, x: Inline) {
        self.cur.push(x);
    }

    fn push_br(&mut self) {
        self.trim_trailing_space();
        self.cur.push(Inline::Br);
    }
}

fn parse_color(model: &str, v: &str) -> Option<u32> {
    let v = v.trim();
    match model {
        "HTML" => {
            let hex = v.trim_start_matches('#');
            (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten()
        }
        "RGB" => {
            let p: Vec<u32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (p.len() == 3).then(|| (p[0].min(255) << 16) | (p[1].min(255) << 8) | p[2].min(255))
        }
        "rgb" => {
            let p: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse::<f64>().ok().filter(|f| f.is_finite())).collect();
            (p.len() == 3).then(|| {
                let c = |x: f64| ((x.clamp(0.0, 1.0) * 255.0).round()) as u32;
                (c(p[0]) << 16) | (c(p[1]) << 8) | c(p[2])
            })
        }
        "gray" => v.parse::<f64>().ok().filter(|g| g.is_finite()).map(|g| {
            let c = ((g.clamp(0.0, 1.0)) * 255.0).round() as u32;
            (c << 16) | (c << 8) | c
        }),
        "cmyk" => {
            let p: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse::<f64>().ok().filter(|f| f.is_finite())).collect();
            (p.len() == 4).then(|| {
                let (c, m, y, k) = (p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0), p[2].clamp(0.0, 1.0), p[3].clamp(0.0, 1.0));
                let r = (((1.0 - c) * (1.0 - k)) * 255.0).round() as u32;
                let g = (((1.0 - m) * (1.0 - k)) * 255.0).round() as u32;
                let b = (((1.0 - y) * (1.0 - k)) * 255.0).round() as u32;
                (r << 16) | (g << 8) | b
            })
        }
        "named" => named_color(v),
        _ => None,
    }
}

fn clean_url(u: &str) -> String {
    let mut s = String::new();
    let mut chars = u.trim().chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&n) = chars.peek() {
                if !n.is_ascii_alphabetic() {
                    s.push(n);
                    chars.next();
                    continue;
                }
            }
            continue;
        }
        s.push(c);
    }
    s
}

/// Remove `\tag{..}`, `\nonumber`, `\notag` from an equation row; return (source, tag, no-number).
/// Supports nested braces (e.g. `\tag{\text{A}}`) and respects command word boundaries.
fn extract_tag(src: &str) -> (String, Option<String>, bool) {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut tag: Option<String> = None;
    let mut nonum = false;
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'%' {
            let start = i;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            out.push_str(&src[start..i]);
            continue;
        }
        if b[i] == b'\\' {
            if i + 1 < b.len() && b[i + 1].is_ascii_alphabetic() {
                let mut cmd_end = i + 1;
                while cmd_end < b.len() && b[cmd_end].is_ascii_alphabetic() {
                    cmd_end += 1;
                }
                let cmd = &src[i + 1..cmd_end];
                match cmd {
                    "nonumber" | "notag" => {
                        nonum = true;
                        i = cmd_end;
                        continue;
                    }
                    "tag" => {
                        let mut j = cmd_end;
                        let starred = j < b.len() && b[j] == b'*';
                        if starred {
                            j += 1;
                        }
                        while j < b.len() && matches!(b[j], b' ' | b'\t' | b'\r' | b'\n') {
                            j += 1;
                        }
                        if j < b.len() && b[j] == b'{' {
                            let content_start = j + 1;
                            let mut depth = 1usize;
                            let mut k = content_start;
                            while k < b.len() && depth > 0 {
                                match b[k] {
                                    b'\\' => k += 1,
                                    b'{' => depth += 1,
                                    b'}' => {
                                        depth -= 1;
                                        if depth == 0 {
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                                k += 1;
                            }
                            let inner = &src[content_start..k.min(b.len())];
                            let plain_t = plain(&tokenize(inner)).trim().to_string();
                            let t = if plain_t.is_empty() { inner.trim().to_string() } else { plain_t };
                            if tag.is_none() {
                                tag = Some(if starred { t } else { format!("({t})") });
                            }
                            i = (k + 1).min(b.len());
                            continue;
                        }
                    }
                    _ => {}
                }
                out.push_str(&src[i..cmd_end]);
                i = cmd_end;
                continue;
            }
            // Escaped non-alphabetic char (e.g. \\, \%, \{)
            let next_end = src[i + 1..].chars().next().map_or(i + 1, |c| i + 1 + c.len_utf8());
            out.push_str(&src[i..next_end]);
            i = next_end;
            continue;
        }
        let Some(ch) = src[i..].chars().next() else { break };
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, tag, nonum)
}

fn image_size(info: &ImgInfo, opts: &str, line: f64) -> (i64, i64) {
    let line = if line.is_finite() { line } else { TEXT_W_IN };
    let (dx, dy) = info.dpi.unwrap_or((96.0, 96.0));
    let dx = if dx.is_finite() { dx.clamp(24.0, 2400.0) } else { 96.0 };
    let dy = if dy.is_finite() { dy.clamp(24.0, 2400.0) } else { 96.0 };
    let (mut w, mut h) = if info.w > 0 && info.h > 0 {
        (info.w as f64 / dx, info.h as f64 / dy)
    } else {
        (4.0, 3.0)
    };
    let aspect = (h / w).clamp(0.01, 100.0);
    let mut width = None;
    let mut height = None;
    let mut scale = None;
    let mut keep = false;
    for part in split_top(opts) {
        let part = part.trim();
        match part.split_once('=') {
            Some((k, v)) => match k.trim() {
                "width" => width = length_in(v, line).filter(|x| x.is_finite() && *x > 0.0).map(|x| x.clamp(0.01, 1000.0)),
                "height" | "totalheight" => height = length_in(v, line).filter(|x| x.is_finite() && *x > 0.0).map(|x| x.clamp(0.01, 1000.0)),
                "scale" => scale = v.trim().parse::<f64>().ok().filter(|s| s.is_finite() && *s > 0.0).map(|s| s.clamp(1e-4, 1000.0)),
                "keepaspectratio" => keep = v.trim() != "false",
                _ => {}
            },
            None if part == "keepaspectratio" => keep = true,
            None => {}
        }
    }
    match (width, height) {
        (Some(wi), Some(hi)) => {
            if keep {
                let s = (wi / w).min(hi / h);
                w *= s;
                h *= s;
            } else {
                w = wi;
                h = hi;
            }
        }
        (Some(wi), _) => {
            w = wi;
            h = wi * aspect;
        }
        (_, Some(hi)) => {
            h = hi;
            w = hi / aspect;
        }
        _ => {
            if let Some(s) = scale {
                w *= s;
                h *= s;
            }
        }
    }
    let maxw = line.clamp(0.5, TEXT_W_IN);
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        w = maxw;
        h = (maxw * aspect).min(8.5);
    }
    if w > maxw {
        h *= maxw / w;
        w = maxw;
    }
    if h > 8.5 {
        w *= 8.5 / h;
        h = 8.5;
    }
    ((w * EMU_IN).round().max(1.0) as i64, (h * EMU_IN).round().max(1.0) as i64)
}

// =============================================================================================
// Environments

/// Arguments to skip at the start of pass-through environments.
fn env_spec(name: &str) -> &'static str {
    match name {
        "multicols" | "multicols*" | "spacing" | "otherlanguage" | "otherlanguage*" | "adjustbox" | "Spacing" => "m",
        "CJK" | "CJK*" => "mm",
        "tcolorbox" | "mdframed" | "framed_" | "shaded_" | "leftbar_" | "frame" | "subequations_" => "o",
        "wrapfigure" | "wraptable" | "wrapfloat" => "omom",
        "minipage" => "ooo",
        "thebibliography" => "m",
        _ => "",
    }
}

impl<'a> Conv<'a> {
    fn env(&mut self, name: &str, body: &[Tok], st: &mut St, b: &mut Builder) {
        let base = name.trim_end_matches('*');
        let mut i = 0;
        match base {
            "document" => self.parse(body, st, b),
            "abstract" => {
                b.flush(st);
                b.blocks.push(Block::P(Para {
                    style: Some("AbstractTitle"),
                    inl: vec![Inline::T("Abstract".into(), Fmt { b: true, ..Fmt::default() })],
                    ..Default::default()
                }));
                let mut s2 = st.clone();
                s2.pstyle = Some("AbstractBody");
                self.parse(body, &mut s2, b);
                b.flush(&s2);
            }
            "keywords" | "IEEEkeywords" => {
                b.flush(st);
                b.text("Keywords: ", Fmt { b: true, i: true, ..st.fmt });
                let mut s2 = st.clone();
                self.parse(body, &mut s2, b);
                b.flush(&s2);
            }
            "itemize" | "enumerate" | "description" | "compactitem" | "compactenum" | "compactdesc" | "inparaenum"
            | "asparaenum" | "asparaitem" | "inparaitem" | "itemizeplain" | "outline" | "list" | "tasks" => {
                b.flush(st);
                let o = opt(body, &mut i).map(detok);
                if base == "list" {
                    arg(body, &mut i);
                    arg(body, &mut i);
                }
                let desc = base == "description" || base == "compactdesc";
                let bullet = matches!(base, "itemize" | "compactitem" | "asparaitem" | "inparaitem" | "itemizeplain" | "list" | "outline" | "tasks");
                let ilvl = st.list.map(|l| l.ilvl + 1).unwrap_or(0).min(8);
                let enums = st.list.map(|l| l.enums).unwrap_or(0) + u32::from(!bullet && !desc);
                let bullets = st.list.map(|l| l.bullets).unwrap_or(0) + u32::from(bullet);
                let fmt_level = if bullet { bullets } else { enums }.saturating_sub(1).min(8);
                let num_id = if desc { 0 } else { self.new_list(bullet, ilvl, fmt_level, o.as_deref()) };
                let mut s2 = st.clone();
                s2.list = Some(ListCtx { num_id, ilvl, desc, enums, bullets });
                b.item = None;
                self.parse(&body[i..], &mut s2, b);
                b.flush(&s2);
                b.item = None;
            }
            "equation" | "align" | "gather" | "multline" | "eqnarray" | "flalign" | "alignat" | "xalignat"
            | "xxalignat" | "displaymath" | "dmath" => {
                if base.contains("alignat") {
                    arg(body, &mut i);
                }
                let src = math_src(&body[i..]);
                self.display(name, &src, st, b);
            }
            "math" => {
                let src = math_src(body);
                self.inline_math(&src, b);
            }
            "figure" | "SCfigure" | "sidewaysfigure" | "wrapfigure" | "table" | "sidewaystable" | "wraptable"
            | "algorithm" | "algorithm2e" | "listing" | "figwindow" => {
                b.flush(st);
                let spec = env_spec(base);
                if !spec.is_empty() {
                    let s0 = st.clone();
                    self.content_spec(spec, body, &mut i, &s0, b);
                } else {
                    opt(body, &mut i);
                }
                let kind = if base.contains("table") {
                    Float::Table
                } else if base.starts_with("algorithm") || base == "listing" {
                    Float::Algorithm
                } else {
                    Float::Figure
                };
                self.sub_fig = 0;
                let mut s2 = st.clone();
                s2.float = Some(kind);
                s2.align = Some(Jc::Center);
                s2.list = None;
                if kind == Float::Algorithm {
                    s2.align = None;
                }
                self.parse(&body[i..], &mut s2, b);
                b.flush(&s2);
                // the last paragraph of a float does not need to keep with the next one
                if let Some(Block::P(p)) = b.blocks.last_mut() {
                    p.keep_next = false;
                }
            }
            "subfigure" | "subtable" | "minipage" => {
                b.flush(st);
                opt(body, &mut i);
                if base == "minipage" {
                    opt(body, &mut i);
                    opt(body, &mut i);
                }
                // Source text, not plain(): "0.32\linewidth" must keep its unit command.
                let w = detok(arg(body, &mut i));
                let mut s2 = st.clone();
                if let Some(wi) = length_in(&w, st.width) {
                    if wi > 0.2 {
                        s2.width = wi.min(st.width);
                    }
                }
                if base != "minipage" {
                    s2.float = Some(Float::Sub);
                }
                self.parse(&body[i..], &mut s2, b);
                b.flush(&s2);
            }
            "tabular" | "tabularx" | "tabulary" | "longtable" | "supertabular" | "xltabular" | "tabu" | "array"
            | "longtabu" | "tblr" | "longtblr" => self.table(base, body, st, b),
            "center" | "flushleft" | "flushright" | "centering" => {
                b.flush(st);
                let mut s2 = st.clone();
                s2.align = Some(match base {
                    "flushleft" => Jc::Left,
                    "flushright" => Jc::Right,
                    _ => Jc::Center,
                });
                self.parse(body, &mut s2, b);
                b.flush(&s2);
            }
            "quote" | "quotation" | "verse" | "displayquote" | "quoting" => {
                b.flush(st);
                let mut s2 = st.clone();
                s2.pstyle = Some("Quote");
                self.parse(body, &mut s2, b);
                b.flush(&s2);
            }
            "proof" => {
                b.flush(st);
                let title = opt(body, &mut i).map(|t| t.to_vec());
                let lab = match title {
                    Some(t) => self.inlines(&t, st),
                    None => vec![Inline::T("Proof".into(), Fmt::default())],
                };
                let it = Fmt { i: true, ..st.fmt };
                for x in lab {
                    match x {
                        Inline::T(t, f) => b.text(&t, Fmt { i: true, ..f }),
                        o => b.push(o),
                    }
                }
                b.text(". ", it);
                let mut s2 = st.clone();
                self.parse(&body[i..], &mut s2, b);
                b.trim_trailing_space();
                b.text("\u{00A0}∎", st.fmt);
                b.flush(&s2);
            }
            "algorithmic" | "algorithmic*" => {
                b.flush(st);
                opt(body, &mut i);
                let mut s2 = st.clone();
                s2.algo = true;
                s2.pstyle = Some("AlgorithmLine");
                s2.align = None;
                self.algo_indent = 0;
                self.parse(&body[i..], &mut s2, b);
                b.flush(&s2);
            }
            "tikzpicture" | "pgfpicture" | "circuitikz" | "forest" | "tikzcd" | "pspicture" | "picture" => {
                b.flush(st);
                self.tikz += 1;
                b.blocks.push(Block::P(Para {
                    jc: Some(Jc::Center),
                    keep_next: st.float.is_some(),
                    inl: vec![Inline::T("[TikZ figure]".into(), Fmt { i: true, ..Fmt::default() })],
                    ..Default::default()
                }));
            }
            "thebibliography" => {
                b.flush(st);
                arg(body, &mut i);
                let t = if self.chapters { "Bibliography" } else { "References" };
                b.blocks.push(Block::P(Para {
                    style: Some("Heading1"),
                    inl: vec![Inline::T(t.into(), Fmt::default())],
                    keep_next: true,
                    page_break_before: self.chapters,
                    ..Default::default()
                }));
                // split on \bibitem
                let rest = &body[i..];
                let starts: Vec<usize> = rest
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| matches!(t, Tok::Cmd(c) if c == "bibitem"))
                    .map(|(k, _)| k)
                    .collect();
                for (n, &s) in starts.iter().enumerate() {
                    let end = starts.get(n + 1).copied().unwrap_or(rest.len());
                    let mut k = s + 1;
                    let label = opt(rest, &mut k).map(|l| plain(l).trim().to_string());
                    let key = plain(arg(rest, &mut k)).trim().to_string();
                    let shown = self
                        .bibitems
                        .get(&key)
                        .map(|(num, l)| l.clone().unwrap_or_else(|| num.to_string()))
                        .or(label)
                        .unwrap_or_else(|| (n + 1).to_string());
                    let mut inl = vec![Inline::T(format!("[{shown}]\t"), Fmt::default())];
                    inl.extend(self.inlines(&rest[k.min(end)..end], &St::default()));
                    b.blocks.push(Block::P(Para { style: Some("Bibliography"), inl, ..Default::default() }));
                }
            }
            "appendices" | "appendix" => {
                self.appendix = true;
                let top = self.top_level();
                self.sec[top] = 0;
                self.parse(body, st, b);
            }
            "titlepage" | "multicols" | "landscape" | "sloppypar" | "samepage" | "small" | "footnotesize"
            | "scriptsize" | "large" | "Large" | "normalsize" | "tiny" | "huge" | "spacing" | "singlespace"
            | "onehalfspace" | "doublespace" | "otherlanguage" | "CJK" | "adjustbox" | "tcolorbox" | "mdframed"
            | "framed" | "shaded" | "leftbar" | "frame" | "subequations" | "raggedright" | "raggedleft" | "Spacing"
            | "widetext" | "acknowledgments" | "acknowledgements" | "comment" | "frontmatter" | "letter"
            | "refsection" | "refsegment" | "lrbox" | "turn" | "rotate" | "threeparttable" | "tablenotes"
            | "savenotes" | "figwindow_" | "english" | "linenumbers" | "nolinenumbers" | "flushleft_" => {
                let spec = env_spec(base);
                let mut s2 = st.clone();
                if !spec.is_empty() {
                    let s0 = st.clone();
                    let mut dummy = Builder::default();
                    self.content_spec(&spec.replace('c', "m"), body, &mut i, &s0, &mut dummy);
                }
                if base == "raggedright" {
                    s2.align = Some(Jc::Left);
                }
                if base == "tablenotes" {
                    opt(body, &mut i);
                    s2.list = Some(ListCtx { num_id: 0, ilvl: 0, desc: true, enums: 0, bullets: 0 });
                }
                if base == "acknowledgments" || base == "acknowledgements" {
                    b.flush(st);
                    b.blocks.push(Block::P(Para {
                        style: Some(if self.chapters { "Heading1" } else { "Heading2" }),
                        inl: vec![Inline::T("Acknowledgments".into(), Fmt::default())],
                        keep_next: true,
                        ..Default::default()
                    }));
                }
                self.parse(&body[i..], &mut s2, b);
                if base == "tablenotes" {
                    b.flush(&s2);
                }
            }
            _ => {
                let thm = self.theorems.get(name).or_else(|| self.theorems.get(base)).cloned().or_else(|| {
                    (!name.ends_with('*') && DEFAULT_THEOREMS.contains(&base)).then(|| {
                        let mut t = base.to_string();
                        if let Some(c) = t.get_mut(0..1) {
                            c.make_ascii_uppercase();
                        }
                        Thm { title: tokenize(&t), counter: base.to_string(), numbered: true, style: ThmStyle::Plain }
                    })
                });
                match thm {
                    Some(t) => self.theorem(&t, body, st, b),
                    None => {
                        self.unknown_envs.insert(name.to_string());
                        let mut s2 = st.clone();
                        self.parse(body, &mut s2, b);
                    }
                }
            }
        }
    }

    fn theorem(&mut self, t: &Thm, body: &[Tok], st: &St, b: &mut Builder) {
        b.flush(st);
        let mut i = 0;
        let note = opt(body, &mut i).map(|n| n.to_vec());
        let label_fmt = if t.style == ThmStyle::Remark { Fmt { i: true, ..Fmt::default() } } else { Fmt { b: true, ..Fmt::default() } };
        let lst = St { fmt: label_fmt, ..St::default() };
        let title = self.inlines(&t.title, &lst);
        b.cur.extend(title);
        if t.numbered && !st.in_note {
            let n = self.next_number(&t.counter);
            b.text(&format!(" {n}"), label_fmt);
        }
        if let Some(n) = note {
            b.text(" (", label_fmt);
            let inl = self.inlines(&n, &lst);
            b.cur.extend(inl);
            b.text(")", label_fmt);
        }
        b.text(".", label_fmt);
        b.text(" ", Fmt::default());
        let mut s2 = st.clone();
        s2.fmt.i = t.style == ThmStyle::Plain;
        self.parse(&body[i..], &mut s2, b);
        b.flush(&s2);
    }

    // ---- tables ------------------------------------------------------------------------------

    fn table(&mut self, env: &str, body: &[Tok], st: &St, b: &mut Builder) {
        if self.depth >= MAX_PARSE_DEPTH {
            self.warn("Document nesting is too deep; deeply nested table was flattened.");
            let t = plain(body);
            if !t.is_empty() {
                b.text(&t, st.fmt);
            }
            return;
        }
        b.flush(st);
        let mut i = 0;
        let spec_toks: &[Tok] = match env {
            "tabularx" | "tabulary" | "xltabular" | "tabu" | "longtabu" => {
                if env.contains("tabu") && toks_starts_with_word(&body[i..], "to") {
                    // \begin{tabu} to \linewidth {...}
                    while i < body.len() && body[i] != Tok::Open {
                        i += 1;
                    }
                } else {
                    arg(body, &mut i);
                }
                opt(body, &mut i);
                arg(body, &mut i)
            }
            _ => {
                opt(body, &mut i);
                let first = arg(body, &mut i);
                // tabular*: {width}{spec}
                let mut k = i;
                skip_sp(body, &mut k);
                let looks_width = length_in(&detok(first), 6.0).is_some()
                    && first.iter().any(|t| matches!(t, Tok::Cmd(c) if c.ends_with("width")) || matches!(t, Tok::Ch(c) if c.is_ascii_digit()));
                if looks_width && body.get(k) == Some(&Tok::Open) {
                    opt(body, &mut i);
                    arg(body, &mut i)
                } else {
                    first
                }
            }
        };
        let cols = parse_colspec(spec_toks, st.width);
        let rows_toks = split_table_rows(&body[i..]);

        // Longtable header/footer segments.
        let has_firsthead = body.iter().any(|t| matches!(t, Tok::Cmd(c) if c == "endfirsthead"));
        let mut header_rows: Vec<Vec<Tok>> = Vec::new();
        let mut body_rows: Vec<Vec<Tok>> = Vec::new();
        let mut last_foot: Vec<Vec<Tok>> = Vec::new();
        let mut seg: Vec<Vec<Tok>> = Vec::new();
        let mut seg_captions: Vec<Vec<Tok>> = Vec::new();
        let mut captions: Vec<Vec<Tok>> = Vec::new();
        for row in rows_toks {
            // a marker (\endhead, ...) ends the segment; tokens after it start the next one
            let mut pieces: Vec<(Vec<Tok>, Option<String>)> = vec![(Vec::new(), None)];
            for t in row {
                match &t {
                    Tok::Cmd(c) if matches!(c.as_str(), "endfirsthead" | "endhead" | "endfoot" | "endlastfoot") => {
                        if let Some(last) = pieces.last_mut() {
                            last.1 = Some(c.clone());
                        }
                        pieces.push((Vec::new(), None));
                    }
                    _ => {
                        if let Some(last) = pieces.last_mut() {
                            last.0.push(t);
                        }
                    }
                }
            }
            for (piece, marker) in pieces {
                let (clean, _) = strip_rules(&piece);
                let has_caption = clean.iter().any(|t| matches!(t, Tok::Cmd(c) if c == "caption"));
                if has_caption {
                    seg_captions.push(clean.clone());
                } else if clean.iter().any(|t| !matches!(t, Tok::Space | Tok::Par)) {
                    seg.push(clean);
                }
                if let Some(m) = marker {
                    match m.as_str() {
                        "endfirsthead" => {
                            header_rows.append(&mut seg);
                            captions.append(&mut seg_captions);
                        }
                        "endhead" => {
                            if has_firsthead {
                                seg.clear();
                                seg_captions.clear();
                            } else {
                                header_rows.append(&mut seg);
                                captions.append(&mut seg_captions);
                            }
                        }
                        "endfoot" => {
                            seg.clear();
                            seg_captions.clear();
                        }
                        _ => {
                            last_foot.append(&mut seg);
                            captions.append(&mut seg_captions);
                        }
                    }
                }
            }
        }
        body_rows.append(&mut seg);
        captions.append(&mut seg_captions);
        for c in captions {
            let mut k = 0;
            while k < c.len() && !matches!(&c[k], Tok::Cmd(s) if s == "caption") {
                k += 1;
            }
            k += 1;
            let mut s2 = st.clone();
            s2.float = Some(Float::Table);
            self.caption(Float::Table, &c, &mut k, &s2, b);
        }
        let nheader = header_rows.len();
        let all: Vec<Vec<Tok>> = header_rows.into_iter().chain(body_rows).chain(last_foot).collect();

        let mut ncols = cols.len().max(1);
        let mut rows: Vec<Row> = Vec::new();
        let mut vm: Vec<(u32, u32)> = Vec::new(); // per grid column: (remaining rows, span)
        let mut lens: Vec<usize> = Vec::new();
        for (ri, row) in all.iter().enumerate() {
            let cells_toks = split_cells(row);
            let mut cells = Vec::new();
            let mut g = 0usize;
            let mut skip_cols = 0u32;
            for ct in cells_toks {
                let (span, jc, content, mrows) = cell_parts(&ct, &cols, g);
                let empty = content.iter().all(|t| matches!(t, Tok::Space | Tok::Par));
                if skip_cols > 0 && empty && span <= skip_cols {
                    skip_cols -= span;
                    continue;
                }
                skip_cols = 0;
                if vm.len() < g + span as usize {
                    vm.resize(g + span as usize, (0, 1));
                }
                let (rem, vspan) = vm[g];
                if rem > 0 && empty && (span == 1 || span == vspan) {
                    vm[g].0 -= 1;
                    cells.push(Cell { span: vspan, vmerge: Some(false), blocks: vec![empty_cell_para()] });
                    skip_cols = vspan.saturating_sub(span);
                    g += vspan as usize;
                    continue;
                }
                for slot in vm.iter_mut().skip(g).take(span as usize) {
                    *slot = (0, 1);
                }
                let mut cb = Builder::default();
                let mut cst = St {
                    fmt: st.fmt,
                    align: jc,
                    pstyle: Some("TableContents"),
                    in_table: true,
                    width: cols.get(g).and_then(|c| c.1).map(|w| w as f64 / 1440.0).unwrap_or(2.0),
                    in_note: st.in_note,
                    ..St::default()
                };
                self.parse(&content, &mut cst, &mut cb);
                cb.flush(&cst);
                let mut blocks = cb.blocks;
                if !matches!(blocks.last(), Some(Block::P(_))) {
                    blocks.push(empty_cell_para());
                }
                if span == 1 {
                    if lens.len() <= g {
                        lens.resize(g + 1, 0);
                    }
                    lens[g] = lens[g].max(inl_chars(&blocks));
                }
                let vmerge = if mrows > 1 {
                    vm[g] = (mrows - 1, span);
                    Some(true)
                } else {
                    None
                };
                cells.push(Cell { span, vmerge, blocks });
                g += span as usize;
            }
            for slot in vm.iter_mut().skip(g) {
                *slot = (0, 1);
            }
            ncols = ncols.max(g);
            rows.push(Row { cells, header: ri < nheader });
        }
        if rows.is_empty() {
            return;
        }
        // pad rows
        for r in rows.iter_mut() {
            let used: u32 = r.cells.iter().map(|c| c.span).sum();
            for _ in used as usize..ncols {
                r.cells.push(Cell { span: 1, vmerge: None, blocks: vec![empty_cell_para()] });
            }
        }
        // column widths
        let avail_raw = (st.width * 1440.0).round();
        let avail = if avail_raw.is_finite() { (avail_raw as i64).clamp(1440, TW as i64) as i32 } else { TW };
        let mut grid: Vec<i32> = (0..ncols)
            .map(|c| match cols.get(c).and_then(|x| x.1) {
                Some(w) => w.clamp(144, TW),
                None => {
                    let n = lens.get(c).copied().unwrap_or(4).min(1000) as i32;
                    (n * 120 + 400).clamp(900, 4300)
                }
            })
            .collect();
        let total: i64 = grid.iter().map(|&w| w as i64).sum();
        let flex = cols.iter().any(|c| c.2);
        if total > avail as i64 || flex {
            let fixed: i64 = (0..ncols)
                .filter(|c| !cols.get(*c).map(|x| x.2).unwrap_or(false))
                .map(|c| grid[c] as i64)
                .sum();
            if flex && fixed < avail as i64 {
                let nflex = cols.iter().filter(|c| c.2).count().max(1) as i64;
                let flex_w = ((avail as i64 - fixed) / nflex).clamp(144, TW as i64) as i32;
                for (c, gw) in grid.iter_mut().enumerate().take(ncols) {
                    if cols.get(c).map(|x| x.2).unwrap_or(false) {
                        *gw = flex_w;
                    }
                }
            }
            let total: i64 = grid.iter().map(|&w| w as i64).sum();
            if total > avail as i64 && total > 0 {
                for w in grid.iter_mut() {
                    *w = ((*w as i64 * avail as i64 / total) as i32).max(144);
                }
            }
        }
        b.blocks.push(Block::Table(Table { grid, rows, jc: if st.align == Some(Jc::Center) || st.float.is_some() { Some(Jc::Center) } else { None } }));
    }
}

fn toks_starts_with_word(t: &[Tok], w: &str) -> bool {
    let s: String = t.iter().take(w.len() + 2).map(|t| match t {
        Tok::Ch(c) => *c,
        _ => ' ',
    }).collect();
    s.trim_start().starts_with(w)
}

fn empty_cell_para() -> Block {
    Block::P(Para { style: Some("TableContents"), ..Default::default() })
}

fn col_width_twips(w: &str, line: f64) -> Option<i32> {
    let x = length_in(w, line)?;
    if !x.is_finite() || x <= 0.0 {
        return None;
    }
    let tw = (x * 1440.0).round();
    if !tw.is_finite() {
        return None;
    }
    Some((tw as i64).clamp(144, TW as i64) as i32)
}

fn expand_colspec(spec: &[Tok], out: &mut Vec<Tok>, depth: usize) {
    const MAX_COLSPEC_TOKS: usize = 512;
    if depth >= 16 || out.len() >= MAX_COLSPEC_TOKS {
        return;
    }
    let mut i = 0;
    while i < spec.len() && out.len() < MAX_COLSPEC_TOKS {
        if spec[i] == Tok::Ch('*') {
            i += 1;
            let n: usize = plain(arg(spec, &mut i)).trim().parse().unwrap_or(1).min(64);
            let s = arg(spec, &mut i);
            for _ in 0..n {
                if out.len() >= MAX_COLSPEC_TOKS {
                    break;
                }
                expand_colspec(s, out, depth + 1);
            }
            continue;
        }
        out.push(spec[i].clone());
        i += 1;
    }
}

/// Column spec -> (alignment, fixed width in twips, flexible X column).
fn parse_colspec(spec: &[Tok], line: f64) -> Vec<(Option<Jc>, Option<i32>, bool)> {
    let mut out = Vec::new();
    let mut expanded: Vec<Tok> = Vec::new();
    expand_colspec(spec, &mut expanded, 0);
    let spec = &expanded[..];
    let mut i = 0;
    while i < spec.len() {
        let t = spec[i].clone();
        i += 1;
        match t {
            Tok::Ch(c) => match c {
                'l' => out.push((None, None, false)),
                'c' | 'S' | 'D' => out.push((Some(Jc::Center), None, false)),
                'r' => out.push((Some(Jc::Right), None, false)),
                'X' | 'Y' | 'L' | 'C' | 'R' | 'J' => {
                    let jc = match c {
                        'C' | 'Y' => Some(Jc::Center),
                        'R' => Some(Jc::Right),
                        _ => None,
                    };
                    if spec.get(i) == Some(&Tok::Open) && c != 'X' {
                        // tabulary/columntype with width argument
                        let w = detok(arg(spec, &mut i));
                        let tw = col_width_twips(&w, line);
                        out.push((jc, tw, tw.is_none()));
                    } else {
                        out.push((jc, None, true));
                    }
                }
                'p' | 'm' | 'b' => {
                    let w = detok(arg(spec, &mut i));
                    let tw = col_width_twips(&w, line);
                    out.push((None, tw, false));
                }
                '@' | '!' | '>' | '<' => {
                    arg(spec, &mut i);
                }
                _ => {}
            },
            Tok::Cmd(c) if c == "centering" || c == "raggedright" || c == "raggedleft" || c == "arraybackslash" => {}
            _ => {}
        }
    }
    out
}

/// Split table body into rows on `\\` (top level), dropping optional `[len]`.
fn split_table_rows(t: &[Tok]) -> Vec<Vec<Tok>> {
    let mut rows = Vec::new();
    let mut cur = Vec::new();
    let mut depth = 0i32;
    let mut env = 0i32;
    let mut i = 0;
    while i < t.len() {
        match &t[i] {
            Tok::Open => depth += 1,
            Tok::Close => depth = (depth - 1).max(0),
            Tok::Begin(_) => env += 1,
            Tok::End(_) => env = (env - 1).max(0),
            Tok::Cmd(c) if depth <= 0 && env <= 0 && (c == "\\" || c == "tabularnewline" || c == "cr") => {
                rows.push(std::mem::take(&mut cur));
                i += 1;
                star(t, &mut i);
                let mut k = i;
                if let Some(o) = opt(t, &mut k) {
                    if length_in(&detok(o), 1.0).is_some() || o.is_empty() {
                        i = k;
                    }
                }
                continue;
            }
            _ => {}
        }
        cur.push(t[i].clone());
        i += 1;
    }
    rows.push(cur);
    rows
}

/// Remove rule commands from a row; report a longtable marker if present.
fn strip_rules(row: &[Tok]) -> (Vec<Tok>, Option<String>) {
    let mut out = Vec::new();
    let mut marker = None;
    let mut i = 0;
    while i < row.len() {
        if let Tok::Cmd(c) = &row[i] {
            match c.as_str() {
                "hline" | "toprule" | "midrule" | "bottomrule" | "morecmidrules" | "hdashline" | "firsthline"
                | "lasthline" | "Xhline" | "noalign" | "addlinespace" | "specialrule" | "cline" | "cmidrule"
                | "hhline" | "rowcolor" | "arrayrulecolor" | "rowcolors" | "midrulec" => {
                    i += 1;
                    paren(row, &mut i);
                    opt(row, &mut i);
                    paren(row, &mut i);
                    match c.as_str() {
                        "cline" | "cmidrule" | "hhline" | "rowcolor" | "arrayrulecolor" | "noalign" | "Xhline" => {
                            arg(row, &mut i);
                        }
                        "specialrule" => {
                            arg(row, &mut i);
                            arg(row, &mut i);
                            arg(row, &mut i);
                        }
                        "rowcolors" => {
                            arg(row, &mut i);
                            arg(row, &mut i);
                            arg(row, &mut i);
                        }
                        _ => {}
                    }
                    continue;
                }
                "endfirsthead" | "endhead" | "endfoot" | "endlastfoot" => {
                    marker = Some(c.clone());
                    i += 1;
                    continue;
                }
                _ => {}
            }
        }
        out.push(row[i].clone());
        i += 1;
    }
    (out, marker)
}

fn split_cells(row: &[Tok]) -> Vec<Vec<Tok>> {
    let mut cells = vec![Vec::new()];
    let mut depth = 0i32;
    let mut env = 0i32;
    for t in row {
        match t {
            Tok::Open => depth += 1,
            Tok::Close => depth = (depth - 1).max(0),
            Tok::Begin(_) => env += 1,
            Tok::End(_) => env = (env - 1).max(0),
            Tok::Ch('&') if depth <= 0 && env <= 0 => {
                cells.push(Vec::new());
                continue;
            }
            _ => {}
        }
        if let Some(c) = cells.last_mut() {
            c.push(t.clone());
        }
    }
    cells
}

fn skip_cell_colors(toks: &[Tok], k: &mut usize) {
    loop {
        skip_sp(toks, k);
        if matches!(toks.get(*k), Some(Tok::Cmd(c)) if c == "cellcolor" || c == "rowcolor") {
            *k += 1;
            opt(toks, k);
            arg(toks, k);
        } else {
            break;
        }
    }
}

/// (gridSpan, alignment, content tokens, multirow rows) of a cell.
fn cell_parts(ct: &[Tok], cols: &[(Option<Jc>, Option<i32>, bool)], g: usize) -> (u32, Option<Jc>, Vec<Tok>, u32) {
    let mut k = 0;
    skip_cell_colors(ct, &mut k);
    let mut span = 1u32;
    let mut jc = cols.get(g).and_then(|c| c.0);
    let mut content: Vec<Tok> = ct[k..].to_vec();
    let mut mrows = 1u32;
    if matches!(ct.get(k), Some(Tok::Cmd(c)) if c == "multicolumn") {
        k += 1;
        span = plain(arg(ct, &mut k)).trim().parse::<u32>().unwrap_or(1).clamp(1, 63);
        let spec = arg(ct, &mut k);
        let c = parse_colspec(spec, 2.0);
        jc = c.first().and_then(|c| c.0);
        let mut rest = arg(ct, &mut k).to_vec();
        rest.extend(ct[k..].iter().cloned());
        content = rest;
    }
    let mut k = 0;
    skip_cell_colors(&content, &mut k);
    if matches!(content.get(k), Some(Tok::Cmd(c)) if c == "multirow") {
        k += 1;
        opt(&content, &mut k);
        let n: i64 = plain(arg(&content, &mut k)).trim().parse().unwrap_or(1);
        opt(&content, &mut k);
        arg(&content, &mut k);
        opt(&content, &mut k);
        let inner = arg(&content, &mut k).to_vec();
        let mut rest = inner;
        rest.extend(content[k..].iter().cloned());
        content = rest;
        if n > 1 {
            mrows = n.min(1000) as u32;
        }
    } else if k > 0 {
        content = content[k..].to_vec();
    }
    (span, jc, content, mrows)
}

// =============================================================================================
// Emission

const NS_W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const NS_WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const NS_PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const REL_BASE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const XML_HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

fn ns_decl() -> String {
    format!("xmlns:w=\"{NS_W}\" xmlns:r=\"{NS_R}\" xmlns:m=\"{NS_M}\" xmlns:wp=\"{NS_WP}\" xmlns:a=\"{NS_A}\" xmlns:pic=\"{NS_PIC}\"")
}

#[derive(Default)]
struct Rels {
    items: Vec<(String, String, String, bool)>,
    next: u32,
}

impl Rels {
    fn add(&mut self, ty: &str, target: &str, external: bool) -> String {
        self.next += 1;
        let id = format!("rId{}", self.next);
        self.items.push((id.clone(), format!("{REL_BASE}/{ty}"), target.to_string(), external));
        id
    }

    fn xml(&self) -> String {
        let mut s = String::from(XML_HEAD);
        s.push_str("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
        for (id, ty, target, ext) in &self.items {
            s.push_str(&format!("<Relationship Id=\"{id}\" Type=\"{ty}\" Target=\"{}\"", esc(target)));
            if *ext {
                s.push_str(" TargetMode=\"External\"");
            }
            s.push_str("/>");
        }
        s.push_str("</Relationships>");
        s
    }
}

struct Emitter<'m> {
    media: &'m [Media],
    doc_rels: Rels,
    note_rels: Rels,
    img_rels: HashMap<(bool, usize), String>,
    link_rels: HashMap<(bool, String), String>,
    footnotes: String,
    next_note: u32,
    docpr: u32,
    depth: usize,
}

fn smart(s: &str) -> String {
    if !s.contains(['-', '`', '\'']) {
        return s.to_string();
    }
    s.replace("---", "—").replace("--", "–").replace("``", "“").replace("''", "”").replace('`', "‘").replace('\'', "’")
}

fn rpr(o: &mut String, f: &Fmt, rstyle: Option<&str>) {
    let mut s = String::new();
    if let Some(r) = rstyle {
        s.push_str(&format!("<w:rStyle w:val=\"{r}\"/>"));
    }
    if f.tt && rstyle != Some("VerbatimChar") {
        s.push_str("<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/>");
    } else if f.sf {
        s.push_str("<w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:cs=\"Calibri\"/>");
    }
    if f.b {
        s.push_str("<w:b/><w:bCs/>");
    }
    if f.i {
        s.push_str("<w:i/><w:iCs/>");
    }
    if f.sc {
        s.push_str("<w:smallCaps/>");
    }
    if f.s {
        s.push_str("<w:strike/>");
    }
    if let Some(c) = f.color {
        s.push_str(&format!("<w:color w:val=\"{:06X}\"/>", c & 0xFF_FFFF));
    }
    if f.hl {
        s.push_str("<w:highlight w:val=\"yellow\"/>");
    }
    if f.u {
        s.push_str("<w:u w:val=\"single\"/>");
    }
    if f.sup {
        s.push_str("<w:vertAlign w:val=\"superscript\"/>");
    } else if f.sub {
        s.push_str("<w:vertAlign w:val=\"subscript\"/>");
    }
    if !s.is_empty() {
        o.push_str("<w:rPr>");
        o.push_str(&s);
        o.push_str("</w:rPr>");
    }
}

fn text_run(o: &mut String, text: &str, f: &Fmt, rstyle: Option<&str>) {
    let t = if f.raw || f.tt { text.to_string() } else { smart(text) };
    o.push_str("<w:r>");
    let rstyle = rstyle.or(if f.tt { Some("VerbatimChar") } else { None });
    rpr(o, f, rstyle);
    let mut first = true;
    for piece in t.split('\t') {
        if !first {
            o.push_str("<w:tab/>");
        }
        first = false;
        if !piece.is_empty() {
            o.push_str("<w:t xml:space=\"preserve\">");
            o.push_str(&esc(piece));
            o.push_str("</w:t>");
        }
    }
    o.push_str("</w:r>");
}

fn jc_val(j: Jc) -> &'static str {
    match j {
        Jc::Left => "left",
        Jc::Center => "center",
        Jc::Right => "right",
    }
}

impl<'m> Emitter<'m> {
    fn rels(&mut self, note: bool) -> &mut Rels {
        if note {
            &mut self.note_rels
        } else {
            &mut self.doc_rels
        }
    }

    fn blocks(&mut self, blocks: &[Block], note: bool, o: &mut String) {
        if self.depth >= MAX_EMIT_DEPTH {
            return;
        }
        self.depth += 1;
        for b in blocks {
            match b {
                Block::P(p) => self.para(p, note, o, ""),
                Block::Table(t) => self.table(t, note, o),
                Block::Toc => {
                    o.push_str("<w:p><w:pPr><w:pStyle w:val=\"TOCHeading\"/></w:pPr><w:r><w:t>Contents</w:t></w:r></w:p>");
                    o.push_str("<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> TOC \\o \"1-3\" \\h \\z \\u </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>Right-click here and choose Update Field to build the table of contents.</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>");
                }
                Block::Bib(_) => {}
            }
        }
        self.depth -= 1;
    }

    fn para(&mut self, p: &Para, note: bool, o: &mut String, prefix: &str) {
        o.push_str("<w:p>");
        let mut ppr = String::new();
        if let Some(s) = p.style {
            ppr.push_str(&format!("<w:pStyle w:val=\"{s}\"/>"));
        }
        if p.keep_next {
            ppr.push_str("<w:keepNext/>");
        }
        if p.page_break_before {
            ppr.push_str("<w:pageBreakBefore/>");
        }
        if let Some((num, lvl)) = p.num {
            ppr.push_str(&format!("<w:numPr><w:ilvl w:val=\"{lvl}\"/><w:numId w:val=\"{num}\"/></w:numPr>"));
        }
        if !p.tabs.is_empty() {
            ppr.push_str("<w:tabs>");
            for (k, pos) in &p.tabs {
                ppr.push_str(&format!("<w:tab w:val=\"{k}\" w:pos=\"{pos}\"/>"));
            }
            ppr.push_str("</w:tabs>");
        }
        if let Some((l, h)) = p.ind {
            if h > 0 {
                ppr.push_str(&format!("<w:ind w:left=\"{l}\" w:hanging=\"{h}\"/>"));
            } else {
                ppr.push_str(&format!("<w:ind w:left=\"{l}\"/>"));
            }
        }
        if let Some(j) = p.jc {
            ppr.push_str(&format!("<w:jc w:val=\"{}\"/>", jc_val(j)));
        }
        if !ppr.is_empty() {
            o.push_str("<w:pPr>");
            o.push_str(&ppr);
            o.push_str("</w:pPr>");
        }
        o.push_str(prefix);
        self.inlines(&p.inl, note, o, false);
        o.push_str("</w:p>");
    }

    fn inlines(&mut self, inl: &[Inline], note: bool, o: &mut String, in_link: bool) {
        if self.depth >= MAX_EMIT_DEPTH {
            return;
        }
        self.depth += 1;
        for x in inl {
            match x {
                Inline::T(t, f) => text_run(o, t, f, if in_link { Some("Hyperlink") } else { None }),
                Inline::Math(m) => {
                    if in_link && m.contains("<m:oMathPara") {
                        if let (Some(s), Some(e)) = (m.find("<m:oMath>"), m.rfind("</m:oMath>")) {
                            o.push_str(&m[s..e + "</m:oMath>".len()]);
                        } else if let Some(s) = m.find("<m:oMath/>") {
                            o.push_str(&m[s..s + "<m:oMath/>".len()]);
                        }
                    } else {
                        o.push_str(m);
                    }
                }
                Inline::Br => o.push_str("<w:r><w:br/></w:r>"),
                Inline::PageBr => {
                    if !in_link {
                        o.push_str("<w:r><w:br w:type=\"page\"/></w:r>");
                    }
                }
                Inline::Tab => o.push_str("<w:r><w:tab/></w:r>"),
                Inline::Note(blocks) => {
                    if note {
                        // footnotes cannot nest: inline the text
                        for b in blocks {
                            if let Block::P(p) = b {
                                self.inlines(&p.inl, note, o, in_link);
                            }
                        }
                        continue;
                    }
                    let id = self.next_note;
                    self.next_note += 1;
                    let mut fx = format!("<w:footnote w:id=\"{id}\">");
                    let reference = "<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space=\"preserve\"> </w:t></w:r>";
                    let mut blocks: Vec<Block> =
                        blocks.iter().filter(|b| !matches!(b, Block::Bib(_))).cloned().collect();
                    if !matches!(blocks.first(), Some(Block::P(_))) {
                        blocks.insert(0, Block::P(Para { style: Some("FootnoteText"), ..Default::default() }));
                    }
                    if !matches!(blocks.last(), Some(Block::P(_) | Block::Toc)) {
                        blocks.push(Block::P(Para { style: Some("FootnoteText"), ..Default::default() }));
                    }
                    if let Some(Block::P(p)) = blocks.first() {
                        let p = p.clone();
                        self.para(&p, true, &mut fx, reference);
                    }
                    self.blocks(&blocks[1..], true, &mut fx);
                    fx.push_str("</w:footnote>");
                    self.footnotes.push_str(&fx);
                    o.push_str(&format!(
                        "<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteReference w:id=\"{id}\"/></w:r>"
                    ));
                }
                Inline::Link(url, inner) => {
                    let Some(target) = (!in_link).then(|| sanitize_hyperlink_url(url)).flatten() else {
                        self.inlines(inner, note, o, in_link);
                        continue;
                    };
                    let key = (note, target.clone());
                    let id = match self.link_rels.get(&key) {
                        Some(id) => id.clone(),
                        None => {
                            let id = self.rels(note).add("hyperlink", &target, true);
                            self.link_rels.insert(key, id.clone());
                            id
                        }
                    };
                    o.push_str(&format!("<w:hyperlink r:id=\"{id}\" w:history=\"1\">"));
                    self.inlines(inner, note, o, true);
                    o.push_str("</w:hyperlink>");
                }
                Inline::Img { media, cx, cy } => {
                    let Some(m) = self.media.get(*media) else { continue };
                    let key = (note, *media);
                    let rid = match self.img_rels.get(&key) {
                        Some(id) => id.clone(),
                        None => {
                            let target = format!("media/{}", m.name);
                            let id = self.rels(note).add("image", &target, false);
                            self.img_rels.insert(key, id.clone());
                            id
                        }
                    };
                    self.docpr += 1;
                    let id = self.docpr;
                    let name = esc(&m.name);
                    o.push_str(&format!(
                        "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/><wp:docPr id=\"{id}\" name=\"Picture {id}\" descr=\"{name}\"/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr><a:graphic><a:graphicData uri=\"{NS_PIC}\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{id}\" name=\"{name}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr bwMode=\"auto\"><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"
                    ));
                }
            }
        }
        self.depth -= 1;
    }

    fn table(&mut self, t: &Table, note: bool, o: &mut String) {
        o.push_str("<w:tbl><w:tblPr><w:tblStyle w:val=\"TableGrid\"/><w:tblW w:w=\"0\" w:type=\"auto\"/>");
        if let Some(j) = t.jc {
            o.push_str(&format!("<w:jc w:val=\"{}\"/>", jc_val(j)));
        }
        o.push_str("<w:tblLook w:val=\"04A0\" w:firstRow=\"1\" w:lastRow=\"0\" w:firstColumn=\"1\" w:lastColumn=\"0\" w:noHBand=\"0\" w:noVBand=\"1\"/></w:tblPr><w:tblGrid>");
        for w in &t.grid {
            o.push_str(&format!("<w:gridCol w:w=\"{}\"/>", (*w).max(144)));
        }
        o.push_str("</w:tblGrid>");
        for r in &t.rows {
            o.push_str("<w:tr>");
            if r.header {
                o.push_str("<w:trPr><w:tblHeader/></w:trPr>");
            }
            let mut g = 0usize;
            for c in &r.cells {
                let w: i64 = t.grid.iter().skip(g).take(c.span as usize).map(|&x| x as i64).sum::<i64>().max(144);
                g += c.span as usize;
                o.push_str(&format!("<w:tc><w:tcPr><w:tcW w:w=\"{w}\" w:type=\"dxa\"/>"));
                if c.span > 1 {
                    o.push_str(&format!("<w:gridSpan w:val=\"{}\"/>", c.span));
                }
                match c.vmerge {
                    Some(true) => o.push_str("<w:vMerge w:val=\"restart\"/>"),
                    Some(false) => o.push_str("<w:vMerge/>"),
                    None => {}
                }
                if c.vmerge.is_some() {
                    o.push_str("<w:vAlign w:val=\"center\"/>");
                }
                o.push_str("</w:tcPr>");
                if self.depth >= MAX_EMIT_DEPTH || c.blocks.is_empty() {
                    o.push_str("<w:p/>");
                } else {
                    self.blocks(&c.blocks, note, o);
                }
                o.push_str("</w:tc>");
            }
            o.push_str("</w:tr>");
        }
        o.push_str("</w:tbl>");
    }
}

impl<'a> Conv<'a> {
    fn package(&mut self, blocks: &[Block]) -> Vec<(String, Vec<u8>)> {
        let mut em = Emitter {
            media: &self.media,
            doc_rels: Rels::default(),
            note_rels: Rels::default(),
            img_rels: HashMap::new(),
            link_rels: HashMap::new(),
            footnotes: String::new(),
            next_note: 1,
            docpr: 0,
            depth: 0,
        };
        // fixed document relationships
        em.doc_rels.add("styles", "styles.xml", false);
        em.doc_rels.add("numbering", "numbering.xml", false);
        em.doc_rels.add("footnotes", "footnotes.xml", false);
        em.doc_rels.add("settings", "settings.xml", false);
        let footer_id = em.doc_rels.add("footer", "footer1.xml", false);

        let mut body = String::new();
        em.blocks(blocks, false, &mut body);
        if !matches!(blocks.last(), Some(Block::P(_))) {
            body.push_str("<w:p/>");
        }
        let (pw, ph, mar) = if self.a4 { (11906, 16838, (11906 - TW) / 2) } else { (12240, 15840, (12240 - TW) / 2) };
        let doc = format!(
            "{XML_HEAD}<w:document {}><w:body>{body}<w:sectPr><w:footerReference w:type=\"default\" r:id=\"{footer_id}\"/><w:footnotePr><w:numRestart w:val=\"continuous\"/></w:footnotePr><w:pgSz w:w=\"{pw}\" w:h=\"{ph}\"/><w:pgMar w:top=\"1440\" w:right=\"{mar}\" w:bottom=\"1440\" w:left=\"{mar}\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/><w:cols w:space=\"720\"/></w:sectPr></w:body></w:document>",
            ns_decl()
        );
        let footnotes = format!(
            "{XML_HEAD}<w:footnotes {}><w:footnote w:type=\"separator\" w:id=\"-1\"><w:p><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type=\"continuationSeparator\" w:id=\"0\"><w:p><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>{}</w:footnotes>",
            ns_decl(),
            em.footnotes
        );
        let doc_rels = em.doc_rels.xml();
        let note_rels = em.note_rels.xml();
        let has_note_rels = !em.note_rels.items.is_empty();
        drop(em);

        let mut parts: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".into(), content_types().into_bytes()),
            ("_rels/.rels".into(), ROOT_RELS.as_bytes().to_vec()),
            ("word/document.xml".into(), doc.into_bytes()),
            ("word/_rels/document.xml.rels".into(), doc_rels.into_bytes()),
            ("word/styles.xml".into(), styles_xml().into_bytes()),
            ("word/numbering.xml".into(), self.numbering_xml().into_bytes()),
            ("word/footnotes.xml".into(), footnotes.into_bytes()),
        ];
        if has_note_rels {
            parts.push(("word/_rels/footnotes.xml.rels".into(), note_rels.into_bytes()));
        }
        parts.push(("word/settings.xml".into(), SETTINGS_XML.as_bytes().to_vec()));
        parts.push(("word/footer1.xml".into(), footer_xml().into_bytes()));
        parts.push(("docProps/core.xml".into(), self.core_xml().into_bytes()));
        parts.push(("docProps/app.xml".into(), APP_XML.as_bytes().to_vec()));
        for m in std::mem::take(&mut self.media) {
            parts.push((format!("word/media/{}", m.name), m.data));
        }
        parts
    }

    fn numbering_xml(&self) -> String {
        let mut s = format!("{XML_HEAD}<w:numbering xmlns:w=\"{NS_W}\">");
        for (k, a) in self.abstracts.iter().enumerate() {
            s.push_str(&format!(
                "<w:abstractNum w:abstractNumId=\"{k}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>"
            ));
            for lvl in 0..9u32 {
                let (fmt, text) = match &a.custom {
                    Some((cl, f, t)) if *cl == lvl => (f.clone(), t.clone()),
                    _ => default_level(a.bullet, lvl, lvl),
                };
                let left = 720 * (lvl + 1);
                s.push_str(&format!(
                    "<w:lvl w:ilvl=\"{lvl}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{fmt}\"/><w:lvlText w:val=\"{}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{left}\" w:hanging=\"360\"/></w:pPr></w:lvl>",
                    esc(&text)
                ));
            }
            s.push_str("</w:abstractNum>");
        }
        for (k, n) in self.lists.iter().enumerate() {
            s.push_str(&format!(
                "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"{}\"/><w:lvlOverride w:ilvl=\"{}\"><w:startOverride w:val=\"{}\"/></w:lvlOverride></w:num>",
                k + 1,
                n.abs,
                n.ilvl,
                n.start.clamp(1, 999_999)
            ));
        }
        s.push_str("</w:numbering>");
        s
    }

    fn core_xml(&self) -> String {
        let now = iso_now();
        let mut s = format!(
            "{XML_HEAD}<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:dcmitype=\"http://purl.org/dc/dcmitype/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">"
        );
        let title = self.title_text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !title.is_empty() {
            s.push_str(&format!("<dc:title>{}</dc:title>", esc(&title)));
        }
        let author = self.author_text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !author.is_empty() {
            s.push_str(&format!("<dc:creator>{}</dc:creator>", esc(&author)));
        }
        s.push_str(&format!(
            "<dcterms:created xsi:type=\"dcterms:W3CDTF\">{now}</dcterms:created><dcterms:modified xsi:type=\"dcterms:W3CDTF\">{now}</dcterms:modified></cp:coreProperties>"
        ));
        s
    }
}

/// LaTeX's default label for list depth `fmt_level`, placed at Word level `ilvl`.
fn default_level(bullet: bool, fmt_level: u32, ilvl: u32) -> (String, String) {
    const BULLETS: [&str; 4] = ["•", "–", "∗", "·"];
    const ENUMS: [(&str, &str, &str); 4] =
        [("decimal", "", "."), ("lowerLetter", "(", ")"), ("lowerRoman", "", "."), ("upperLetter", "", ".")];
    if bullet {
        ("bullet".to_string(), BULLETS[fmt_level as usize % 4].to_string())
    } else {
        let (f, pre, post) = ENUMS[fmt_level as usize % 4];
        (f.to_string(), format!("{pre}%{}{post}", ilvl + 1))
    }
}

fn content_types() -> String {
    let mut s = format!("{XML_HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">");
    s.push_str("<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>");
    s.push_str("<Default Extension=\"xml\" ContentType=\"application/xml\"/>");
    for (e, t) in [("png", "image/png"), ("jpeg", "image/jpeg"), ("jpg", "image/jpeg"), ("gif", "image/gif"), ("bmp", "image/bmp")] {
        s.push_str(&format!("<Default Extension=\"{e}\" ContentType=\"{t}\"/>"));
    }
    let wml = "application/vnd.openxmlformats-officedocument.wordprocessingml";
    for (p, t) in [
        ("/word/document.xml", format!("{wml}.document.main+xml")),
        ("/word/styles.xml", format!("{wml}.styles+xml")),
        ("/word/numbering.xml", format!("{wml}.numbering+xml")),
        ("/word/footnotes.xml", format!("{wml}.footnotes+xml")),
        ("/word/settings.xml", format!("{wml}.settings+xml")),
        ("/word/footer1.xml", format!("{wml}.footer+xml")),
        ("/docProps/core.xml", "application/vnd.openxmlformats-package.core-properties+xml".to_string()),
        ("/docProps/app.xml", "application/vnd.openxmlformats-officedocument.extended-properties+xml".to_string()),
    ] {
        s.push_str(&format!("<Override PartName=\"{p}\" ContentType=\"{t}\"/>"));
    }
    s.push_str("</Types>");
    s
}

const ROOT_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/><Relationship Id=\"rId3\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties\" Target=\"docProps/app.xml\"/></Relationships>";

const APP_XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\" xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\"><Application>VellTeX</Application></Properties>";

const SETTINGS_XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\"><w:zoom w:percent=\"100\"/><w:defaultTabStop w:val=\"720\"/><w:characterSpacingControl w:val=\"doNotCompress\"/><w:footnotePr><w:footnote w:id=\"-1\"/><w:footnote w:id=\"0\"/></w:footnotePr><w:compat><w:compatSetting w:name=\"compatibilityMode\" w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"15\"/></w:compat><m:mathPr><m:mathFont m:val=\"Cambria Math\"/><m:brkBin m:val=\"before\"/><m:brkBinSub m:val=\"--\"/><m:smallFrac m:val=\"0\"/><m:dispDef/><m:lMargin m:val=\"0\"/><m:rMargin m:val=\"0\"/><m:defJc m:val=\"centerGroup\"/><m:wrapIndent m:val=\"1440\"/><m:intLim m:val=\"subSup\"/><m:naryLim m:val=\"undOvr\"/></m:mathPr><w:decimalSymbol w:val=\".\"/><w:listSeparator w:val=\",\"/></w:settings>";

fn footer_xml() -> String {
    format!(
        "{XML_HEAD}<w:ftr xmlns:w=\"{NS_W}\" xmlns:r=\"{NS_R}\"><w:p><w:pPr><w:pStyle w:val=\"Footer\"/><w:jc w:val=\"center\"/></w:pPr><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p></w:ftr>"
    )
}

fn pstyle(id: &str, name: &str, based: &str, extra: &str, ppr: &str, rpr: &str) -> String {
    let mut s = format!("<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"{name}\"/>");
    if !based.is_empty() {
        s.push_str(&format!("<w:basedOn w:val=\"{based}\"/>"));
    }
    s.push_str(extra);
    if !ppr.is_empty() {
        s.push_str(&format!("<w:pPr>{ppr}</w:pPr>"));
    }
    if !rpr.is_empty() {
        s.push_str(&format!("<w:rPr>{rpr}</w:rPr>"));
    }
    s.push_str("</w:style>");
    s
}

fn styles_xml() -> String {
    let mut s = format!("{XML_HEAD}<w:styles xmlns:w=\"{NS_W}\">");
    s.push_str("<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Cambria\" w:eastAsia=\"SimSun\" w:hAnsi=\"Cambria\" w:cs=\"Times New Roman\"/><w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/><w:lang w:val=\"en-US\" w:eastAsia=\"zh-CN\" w:bidi=\"ar-SA\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"120\" w:line=\"264\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>");
    s.push_str("<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>");
    s.push_str("<w:style w:type=\"character\" w:default=\"1\" w:styleId=\"DefaultParagraphFont\"><w:name w:val=\"Default Paragraph Font\"/><w:uiPriority w:val=\"1\"/><w:semiHidden/><w:unhideWhenUsed/></w:style>");
    s.push_str("<w:style w:type=\"table\" w:default=\"1\" w:styleId=\"TableNormal\"><w:name w:val=\"Normal Table\"/><w:uiPriority w:val=\"99\"/><w:semiHidden/><w:unhideWhenUsed/><w:tblPr><w:tblInd w:w=\"0\" w:type=\"dxa\"/><w:tblCellMar><w:top w:w=\"0\" w:type=\"dxa\"/><w:left w:w=\"108\" w:type=\"dxa\"/><w:bottom w:w=\"0\" w:type=\"dxa\"/><w:right w:w=\"108\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>");
    s.push_str("<w:style w:type=\"numbering\" w:default=\"1\" w:styleId=\"NoList\"><w:name w:val=\"No List\"/><w:uiPriority w:val=\"99\"/><w:semiHidden/><w:unhideWhenUsed/></w:style>");
    let next = "<w:next w:val=\"Normal\"/><w:qFormat/>";
    s.push_str(&pstyle("Title", "Title", "Normal", next, "<w:keepNext/><w:spacing w:before=\"240\" w:after=\"240\"/><w:jc w:val=\"center\"/>", "<w:b/><w:bCs/><w:sz w:val=\"36\"/><w:szCs w:val=\"36\"/>"));
    s.push_str(&pstyle("Subtitle", "Subtitle", "Normal", next, "<w:keepNext/><w:spacing w:after=\"240\"/><w:jc w:val=\"center\"/>", "<w:sz w:val=\"28\"/><w:szCs w:val=\"28\"/>"));
    s.push_str(&pstyle("Author", "Author", "Normal", next, "<w:keepNext/><w:spacing w:after=\"60\"/><w:jc w:val=\"center\"/>", "<w:sz w:val=\"24\"/><w:szCs w:val=\"24\"/>"));
    s.push_str(&pstyle("Date", "Date", "Normal", next, "<w:spacing w:before=\"120\" w:after=\"360\"/><w:jc w:val=\"center\"/>", ""));
    let sizes = [32, 28, 26, 24, 22, 22];
    for (k, sz) in sizes.iter().enumerate() {
        let italic = if k >= 4 { "<w:i/><w:iCs/>" } else { "" };
        s.push_str(&pstyle(
            &format!("Heading{}", k + 1),
            &format!("heading {}", k + 1),
            "Normal",
            "<w:next w:val=\"Normal\"/><w:uiPriority w:val=\"9\"/><w:qFormat/>",
            &format!("<w:keepNext/><w:keepLines/><w:spacing w:before=\"{}\" w:after=\"120\"/><w:outlineLvl w:val=\"{k}\"/>", if k == 0 { 360 } else { 240 }),
            &format!("<w:b/><w:bCs/>{italic}<w:sz w:val=\"{sz}\"/><w:szCs w:val=\"{sz}\"/>"),
        ));
    }
    s.push_str(&pstyle("TOCHeading", "TOC Heading", "Normal", next, "<w:keepNext/><w:spacing w:before=\"360\" w:after=\"120\"/>", "<w:b/><w:bCs/><w:sz w:val=\"32\"/><w:szCs w:val=\"32\"/>"));
    s.push_str(&pstyle("AbstractTitle", "Abstract Title", "Normal", next, "<w:keepNext/><w:spacing w:before=\"240\" w:after=\"60\"/><w:jc w:val=\"center\"/>", "<w:b/><w:bCs/>"));
    s.push_str(&pstyle("AbstractBody", "Abstract Body", "Normal", "<w:qFormat/>", "<w:ind w:left=\"567\" w:right=\"567\"/><w:jc w:val=\"both\"/>", "<w:sz w:val=\"20\"/><w:szCs w:val=\"20\"/>"));
    s.push_str(&pstyle("Quote", "Quote", "Normal", next, "<w:ind w:left=\"720\" w:right=\"720\"/>", ""));
    s.push_str(&pstyle("Caption", "caption", "Normal", next, "<w:spacing w:before=\"60\" w:after=\"240\"/><w:jc w:val=\"center\"/>", "<w:sz w:val=\"20\"/><w:szCs w:val=\"20\"/>"));
    s.push_str(&pstyle("FootnoteText", "footnote text", "Normal", "<w:uiPriority w:val=\"99\"/><w:unhideWhenUsed/>", "<w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/>", "<w:sz w:val=\"18\"/><w:szCs w:val=\"18\"/>"));
    s.push_str(&pstyle("ListParagraph", "List Paragraph", "Normal", "<w:uiPriority w:val=\"34\"/><w:qFormat/>", "<w:spacing w:after=\"60\"/><w:ind w:left=\"720\"/>", ""));
    s.push_str(&pstyle("SourceCode", "Source Code", "Normal", "", "<w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/>", "<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/><w:sz w:val=\"18\"/><w:szCs w:val=\"18\"/>"));
    s.push_str(&pstyle("AlgorithmLine", "Algorithm Line", "Normal", "", "<w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/>", ""));
    s.push_str(&pstyle("TableContents", "Table Contents", "Normal", "", "<w:spacing w:before=\"20\" w:after=\"20\" w:line=\"240\" w:lineRule=\"auto\"/>", ""));
    s.push_str(&pstyle("Bibliography", "Bibliography", "Normal", "", "<w:tabs><w:tab w:val=\"left\" w:pos=\"567\"/></w:tabs><w:spacing w:after=\"80\"/><w:ind w:left=\"567\" w:hanging=\"567\"/>", ""));
    s.push_str(&pstyle("Footer", "footer", "Normal", "", "<w:spacing w:after=\"0\"/>", ""));
    s.push_str("<w:style w:type=\"character\" w:styleId=\"FootnoteReference\"><w:name w:val=\"footnote reference\"/><w:uiPriority w:val=\"99\"/><w:unhideWhenUsed/><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"character\" w:styleId=\"VerbatimChar\"><w:name w:val=\"Verbatim Char\"/><w:uiPriority w:val=\"99\"/><w:rPr><w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/><w:sz w:val=\"20\"/><w:szCs w:val=\"20\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/><w:uiPriority w:val=\"99\"/><w:unhideWhenUsed/><w:rPr><w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"table\" w:styleId=\"TableGrid\"><w:name w:val=\"Table Grid\"/><w:basedOn w:val=\"TableNormal\"/><w:uiPriority w:val=\"39\"/><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:tblPr><w:tblBorders><w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/></w:tblBorders></w:tblPr></w:style>");
    s.push_str("</w:styles>");
    s
}

// =============================================================================================
// Tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    fn parts(tex: &str, input: Option<ExportInput>) -> (HashMap<String, String>, Vec<String>) {
        let mut inp = input.unwrap_or_default();
        inp.latex = tex.to_string();
        let (bytes, w) = build(&inp).expect("build");
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("zip");
        let mut m = HashMap::new();
        for k in 0..z.len() {
            let mut f = z.by_index(k).expect("entry");
            let mut s = Vec::new();
            f.read_to_end(&mut s).expect("read");
            let name = f.name().expect("name").to_string();
            if name.ends_with(".xml") || name.ends_with(".rels") {
                let s = String::from_utf8(s).expect("utf8");
                roxmltree::Document::parse(&s).unwrap_or_else(|e| panic!("{name}: {e}\n{s}"));
                m.insert(name, s);
            }
        }
        (m, w)
    }

    fn doc(tex: &str) -> (String, Vec<String>) {
        let (p, w) = parts(tex, None);
        (p["word/document.xml"].clone(), w)
    }

    /// Plain text of document.xml (w:t contents), paragraphs separated by '\n'.
    fn text(xml: &str) -> String {
        let d = roxmltree::Document::parse(xml).expect("xml");
        let mut s = String::new();
        for n in d.descendants() {
            if n.has_tag_name((NS_W, "t")) {
                s.push_str(n.text().unwrap_or(""));
            }
            if n.has_tag_name((NS_W, "tab")) && n.parent().map(|p| p.has_tag_name((NS_W, "r"))).unwrap_or(false) {
                s.push('\t');
            }
            if n.has_tag_name((NS_W, "p")) && !s.ends_with('\n') {
                s.push('\n');
            }
        }
        s.push('\n');
        s
    }

    #[test]
    fn tokenizer_basics() {
        let t = tokenize("a % comment\nb\\% c\n\nd \\foo  e");
        assert_eq!(t[0], Tok::Ch('a'));
        assert!(t.contains(&Tok::Cmd("%".into())));
        assert!(t.contains(&Tok::Par));
        assert!(!t.contains(&Tok::Ch('m')), "comment text removed: {t:?}");
        // control word eats following spaces
        let k = t.iter().position(|x| *x == Tok::Cmd("foo".into())).unwrap();
        assert_eq!(t[k + 1], Tok::Ch('e'));
        // begin/end and verbatim
        let t = tokenize("\\begin{itemize}\\end{itemize}\\begin{verbatim}\n x % y\n\\end{verbatim}");
        assert_eq!(t[0], Tok::Begin("itemize".into()));
        assert_eq!(t[1], Tok::End("itemize".into()));
        assert_eq!(t[2], Tok::VerbEnv(Box::new(VerbEnv { name: "verbatim".into(), opts: String::new(), body: " x % y".into() })));
        let t = tokenize("\\verb|a%b| \\url{http://x.org/a%20b_c}");
        assert!(t.contains(&Tok::Verb("a%b".into())));
        assert!(t.contains(&Tok::Verb("http://x.org/a%20b_c".into())));
        // comment followed by a blank line still breaks the paragraph
        let t = tokenize("a%\n\nb");
        assert!(t.contains(&Tok::Par), "{t:?}");
        let t = tokenize("\\begin{lstlisting}[language=C]\nint x;\n\\end{lstlisting}");
        assert_eq!(t[0], Tok::VerbEnv(Box::new(VerbEnv { name: "lstlisting".into(), opts: "language=C".into(), body: "int x;".into() })));
    }

    #[test]
    fn macro_expansion() {
        let mut w = Vec::new();
        let t = expand(tokenize("\\newcommand{\\x}{XY}\\x"), &mut w);
        assert_eq!(plain(&t), "XY");
        let t = expand(tokenize("\\newcommand{\\pair}[2]{(#1,#2)}\\pair{a}{b}"), &mut w);
        assert_eq!(plain(&t), "(a,b)");
        let t = expand(tokenize("\\newcommand{\\opt}[2][d]{#1-#2}\\opt{x} \\opt[y]{z}"), &mut w);
        assert_eq!(plain(&t), "d-x y-z");
        let t = expand(tokenize("\\def\\a#1#2{#2#1}\\a12"), &mut w);
        assert_eq!(plain(&t), "21");
        let t = expand(tokenize("\\renewcommand\\b{B}\\let\\c\\b \\c"), &mut w);
        assert_eq!(plain(&t), "B");
        let t = expand(tokenize("\\DeclareMathOperator{\\tr}{tr}\\tr"), &mut w);
        assert!(t.contains(&Tok::Cmd("operatorname".into())));
        let t = expand(tokenize("\\newenvironment{boxed}[1]{[#1:}{]}\\begin{boxed}{T}x\\end{boxed}"), &mut w);
        assert_eq!(plain(&t), "[T:x]");
        // protected commands are not redefined
        let t = expand(tokenize("\\renewcommand{\\section}{X}\\section{a}"), &mut w);
        assert!(t.contains(&Tok::Cmd("section".into())));
        // recursion is bounded
        let mut w = Vec::new();
        let t = expand(tokenize("\\def\\r{\\r x}\\r"), &mut w);
        assert!(!t.is_empty());
        assert!(w.iter().any(|x| x.contains("recursive")), "{w:?}");
    }

    #[test]
    fn inline_formatting_and_specials() {
        let (d, _) = doc("\\textbf{B} \\textit{I} {\\em E \\em F} \\textsc{Sc} \\texttt{tt} \\textsuperscript{2} \\sout{s}");
        assert!(d.contains("<w:b/><w:bCs/></w:rPr><w:t xml:space=\"preserve\">B</w:t>"), "{d}");
        assert!(d.contains("<w:i/><w:iCs/></w:rPr><w:t xml:space=\"preserve\">I</w:t>"));
        assert!(d.contains("<w:smallCaps/>"));
        assert!(d.contains("<w:rStyle w:val=\"VerbatimChar\"/>"));
        assert!(d.contains("<w:vertAlign w:val=\"superscript\"/>"));
        assert!(d.contains("<w:strike/>"));
        let t = text(&d);
        assert!(t.contains("E F"), "{t}");
        let (d, _) = doc("``Hi'' -- it's --- done~ok \\ldots \\LaTeX{} \\'e\\`a\\^o\\\"u\\~n\\c{c}\\v{s}\\H{o}\\'{\\i}");
        let t = text(&d);
        assert!(t.contains("“Hi” – it’s — done\u{a0}ok …LaTeX éàôüñçšőí"), "{t}");
        let (d, _) = doc("100\\% \\& \\$5 \\#1 a\\_b \\{x\\}");
        assert!(text(&d).contains("100% & $5 #1 a_b {x}"));
        let (d, _) = doc("\\textcolor{red}{R} \\definecolor{mine}{HTML}{123456}\\textcolor{mine}{M}");
        assert!(d.contains("<w:color w:val=\"FF0000\"/>") && d.contains("<w:color w:val=\"123456\"/>"), "{d}");
        let (d, _) = doc("\\verb|x_1 % y|");
        assert!(text(&d).contains("x_1 % y"));
    }

    #[test]
    fn paragraphs_breaks_alignment() {
        let (d, _) = doc("One\n\nTwo\\\\Three\\newpage Four \\begin{center}C\\end{center}{\\centering G\\par}");
        let t = text(&d);
        assert!(t.contains("One\n") && t.contains("Two"), "{t}");
        assert!(d.contains("<w:br/>"));
        assert!(d.contains("<w:br w:type=\"page\"/>"));
        assert!(d.contains("<w:jc w:val=\"center\"/></w:pPr><w:r><w:t xml:space=\"preserve\">C"), "{d}");
        assert!(d.contains("<w:jc w:val=\"center\"/></w:pPr><w:r><w:t xml:space=\"preserve\">G"), "{d}");
        let (d, _) = doc("\\begin{quote}Q\\end{quote}");
        assert!(d.contains("<w:pStyle w:val=\"Quote\"/>"));
    }

    #[test]
    fn sections_numbering() {
        let (d, _) = doc(
            "\\documentclass{article}\\begin{document}\\section{A}\\subsection{B}\\subsubsection{C}\\paragraph{D}\\section*{E}\\section{F\\label{x}}\\appendix\\section{G}\\subsection{H}\\end{document}",
        );
        let t = text(&d);
        for s in ["1 A\n", "1.1 B\n", "1.1.1 C\n", "\nD\n", "\nE\n", "2 F\n", "A G\n", "A.1 H\n"] {
            assert!(t.contains(s), "{s:?} in {t}");
        }
        assert!(d.contains("<w:pStyle w:val=\"Heading4\"/><w:keepNext/></w:pPr><w:r><w:t xml:space=\"preserve\">D"), "{d}");
        let (d, _) = doc("\\documentclass{report}\\begin{document}\\chapter{X}\\section{Y}\\begin{equation}a\\end{equation}\\begin{figure}\\caption{c}\\end{figure}\\end{document}");
        let t = text(&d);
        assert!(t.contains("1 X\n") && t.contains("1.1 Y\n") && t.contains("(1.1)") && t.contains("Figure 1.1: c"), "{t}");
        assert!(d.contains("<w:pStyle w:val=\"Heading1\"/><w:keepNext/><w:pageBreakBefore/>"));
    }

    #[test]
    fn title_block() {
        let (d, _) = doc("\\title{T}\\author{A\\thanks{x} \\and B\\\\Uni}\\date{\\today}\\begin{document}\\maketitle\\end{document}");
        assert!(d.contains("<w:pStyle w:val=\"Title\"/>"));
        assert_eq!(d.matches("<w:pStyle w:val=\"Author\"/>").count(), 2);
        assert!(d.contains("<w:footnoteReference"));
        let t = text(&d);
        assert!(t.contains(&today()), "{t}");
        let (p, _) = parts("\\title{My \\emph{T}}\\author{A \\and B}\\begin{document}x\\end{document}", None);
        assert!(p["docProps/core.xml"].contains("<dc:title>My T</dc:title>"));
        assert!(p["docProps/core.xml"].contains("<dc:creator>A; B</dc:creator>"));
        // no \maketitle -> no title
        let (d, _) = doc("\\title{T}\\begin{document}x\\end{document}");
        assert!(!d.contains("Title"));
    }

    #[test]
    fn lists_and_numbering() {
        let (p, _) = parts(
            "\\begin{enumerate}\\item a\\item b\\end{enumerate}\\begin{enumerate}[label=(\\roman*)]\\item c\\begin{itemize}\\item d\\end{itemize}\\end{enumerate}\\begin{description}\\item[T] e\\end{description}",
            None,
        );
        let d = &p["word/document.xml"];
        let n = &p["word/numbering.xml"];
        assert!(d.contains("<w:numId w:val=\"1\"/>") && d.contains("<w:numId w:val=\"2\"/>"));
        assert!(d.contains("<w:ilvl w:val=\"1\"/><w:numId w:val=\"3\"/>"), "{d}");
        assert!(n.contains("<w:num w:numId=\"2\"><w:abstractNumId w:val=\"2\"/><w:lvlOverride w:ilvl=\"0\"><w:startOverride w:val=\"1\"/>"), "{n}");
        assert!(n.contains("<w:numFmt w:val=\"lowerRoman\"/><w:lvlText w:val=\"(%1)\"/>"), "{n}");
        // the itemize nested in an enumerate uses a first-level bullet at Word level 1
        assert!(n.contains("<w:lvl w:ilvl=\"1\"><w:start w:val=\"1\"/><w:numFmt w:val=\"bullet\"/><w:lvlText w:val=\"•\"/>"), "{n}");
        assert!(d.contains("<w:b/><w:bCs/></w:rPr><w:t xml:space=\"preserve\">T</w:t>"), "{d}");
        assert!(short_label("(a)") == "(\\alph*)");
        assert_eq!(list_level("\\arabic*.", false, 0), Some((0, "decimal".into(), "%1.".into())));
        assert_eq!(list_level("$\\circ$", true, 1), Some((1, "bullet".into(), "◦".into())));
    }

    #[test]
    fn tables() {
        let (d, _) = doc(
            "\\begin{tabular}{|l|c|p{2in}|}\\hline a & \\multicolumn{2}{r}{b} \\\\ \\cline{1-2} \\multirow{2}{*}{m} & c \\& d & e \\\\ & f & g \\\\[3pt] \\hline\\end{tabular}",
        );
        assert!(d.contains("<w:tblGrid>") && d.matches("<w:gridCol").count() == 3, "{d}");
        assert!(d.contains("<w:gridSpan w:val=\"2\"/>"));
        assert!(d.contains("<w:vMerge w:val=\"restart\"/>") && d.contains("<w:vMerge/>"));
        assert!(d.contains("<w:gridCol w:w=\"2880\"/>"), "p{{2in}} width: {d}");
        // Relative widths keep their unit command (0.5\linewidth of the 6in text width = 4320 twips).
        let (rel, _) = doc("\\begin{tabular}{p{0.5\\linewidth}l}a & b\\end{tabular}");
        assert!(rel.contains("<w:gridCol w:w=\"4320\"/>"), "p{{0.5\\linewidth}} width: {rel}");
        let (sub, _) = doc("\\begin{figure}\\begin{subfigure}{0.25\\linewidth}x\\end{subfigure}\\end{figure}");
        assert!(!sub.is_empty());
        assert_eq!(d.matches("<w:tr>").count(), 3);
        assert!(text(&d).contains("c & d"));
        assert!(d.contains("<w:jc w:val=\"right\"/></w:pPr><w:r><w:t xml:space=\"preserve\">b"), "{d}");
        // table caption numbering and tabularx
        let (d, _) = doc("\\begin{table}\\caption{X}\\begin{tabularx}{\\linewidth}{lX}a&b\\end{tabularx}\\end{table}\\begin{table}\\caption{Y}\\end{table}");
        let t = text(&d);
        assert!(t.contains("Table 1: X") && t.contains("Table 2: Y"), "{t}");
        // longtable with repeated head
        let (d, _) = doc("\\begin{longtable}{ll}\\caption{L}\\\\ H1 & H2 \\\\ \\endfirsthead H1 & H2 \\\\ \\endhead F & F \\\\ \\endfoot a & b \\\\ \\end{longtable}");
        let t = text(&d);
        assert_eq!(t.matches("H1").count(), 1, "{t}");
        assert!(!t.contains('F'), "{t}");
        assert!(d.contains("<w:tblHeader/>"));
        assert!(t.contains("Table 1: L"));
    }

    #[test]
    fn colspec_parsing() {
        let c = parse_colspec(&tokenize("|l|*{2}{c}|r@{.}p{3cm}>{\\centering}m{1in}X|"), 6.0);
        assert_eq!(c.len(), 7);
        assert_eq!(c[1].0, Some(Jc::Center));
        assert_eq!(c[3].0, Some(Jc::Right));
        assert_eq!(c[4].1, Some((3.0 / 2.54 * 1440.0f64).round() as i32));
        assert_eq!(c[5].1, Some(1440));
        assert!(c[6].2);
    }

    #[test]
    fn lengths_and_images() {
        assert_eq!(length_in("0.5\\linewidth", 6.0), Some(3.0));
        assert_eq!(length_in("\\textwidth", 6.0), Some(6.0));
        assert!((length_in("2.54cm", 6.0).unwrap() - 1.0).abs() < 1e-9);
        assert!((length_in("72.27pt", 6.0).unwrap() - 1.0).abs() < 1e-9);
        assert!((length_in("25.4 mm", 6.0).unwrap() - 1.0).abs() < 1e-9);
        assert_eq!(length_in("abc", 6.0), None);
        let png = {
            let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
            v.extend(200u32.to_be_bytes());
            v.extend(100u32.to_be_bytes());
            v.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
            v
        };
        let i = image_info(&png).unwrap();
        assert_eq!((i.ext, i.w, i.h), ("png", 200, 100));
        let gif = [b'G', b'I', b'F', b'8', b'9', b'a', 10, 0, 20, 0];
        assert_eq!(image_info(&gif).map(|i| (i.w, i.h)), Some((10, 20)));
        let mut bmp = vec![0u8; 30];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[18..22].copy_from_slice(&30i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-40i32).to_le_bytes());
        assert_eq!(image_info(&bmp).map(|i| (i.w, i.h)), Some((30, 40)));
        let jpg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 1, 0, 72, 0, 72, 0, 0, 0xFF, 0xC0, 0, 11, 8, 0, 50, 0, 80, 3, 0, 0, 0];
        let i = image_info(&jpg).unwrap();
        assert_eq!((i.ext, i.w, i.h, i.dpi), ("jpeg", 80, 50, Some((72.0, 72.0))));
        assert!(image_info(b"%PDF-1.4").is_none());
        let info = ImgInfo { ext: "png", w: 960, h: 480, dpi: None };
        assert_eq!(image_size(&info, "", 6.0), (6 * 914_400, 3 * 914_400));
        assert_eq!(image_size(&info, "width=0.5\\textwidth", 6.0), (3 * 914_400, 1_371_600));
        assert_eq!(image_size(&info, "height=1in", 6.0), (2 * 914_400, 914_400));
        assert_eq!(image_size(&info, "scale=0.5", 6.0), (4_572_000, 2_286_000));
        assert_eq!(image_size(&info, "width=2in,height=2in,keepaspectratio", 6.0), (2 * 914_400, 914_400));
    }

    #[test]
    fn images_resolve_against_resource_dirs() {
        let dir = std::env::temp_dir().join(format!("vt-docx-wunit-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("img")).unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(96u32.to_be_bytes());
        png.extend(48u32.to_be_bytes());
        png.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
        std::fs::write(dir.join("img/a.png"), &png).unwrap();
        let abs = dir.join("img/a.png").to_string_lossy().replace('\\', "/");
        let input = ExportInput { resource_dirs: vec![dir.clone()], ..Default::default() };
        let tex = format!("\\graphicspath{{{{img/}}}}\\includegraphics{{a}} \\includegraphics[width=1in]{{img/a.png}} \\includegraphics{{{abs}}} \\includegraphics{{nope}}");
        let (p, w) = parts(&tex, Some(input));
        let d = &p["word/document.xml"];
        assert_eq!(d.matches("<w:drawing>").count(), 3, "{d}");
        assert_eq!(p["word/_rels/document.xml.rels"].matches("media/image").count(), 1, "deduplicated");
        assert!(d.contains("<wp:extent cx=\"914400\" cy=\"457200\"/>"), "{d}");
        assert!(w.iter().any(|x| x.contains("nope")));
        assert!(d.contains("[Missing figure: nope]"));
        let ids: Vec<&str> = d.match_indices("<wp:docPr id=\"").map(|(k, _)| d[k + 14..].split('"').next().unwrap_or("")).collect();
        let set: HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(ids.len(), set.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn math_blocks() {
        let (d, w) = doc("$a$ \\(b\\) \\[c\\] $$d$$ \\begin{equation}e\\label{x}\\end{equation}\\begin{equation}f\\tag{*}\\end{equation}\\begin{align}g&=h\\\\i&=j\\notag\\end{align}\\begin{multline}k\\\\l\\end{multline}\\begin{alignat}{2}m&=n\\end{alignat}");
        assert!(w.is_empty(), "{w:?}");
        let t = text(&d);
        assert!(t.contains("(1)") && t.contains("(*)") && t.contains("(2)") && t.contains("(3)") && t.contains("(4)"), "{t}");
        assert!(!t.contains("(5)"), "{t}");
        assert!(d.contains("<w:tab w:val=\"right\" w:pos=\"8640\"/>"));
        assert!(!d.contains("label"));
        assert!(d.contains("<m:eqArr>"), "multline rows");
    }

    #[test]
    fn citations_and_bibliography() {
        let dir = std::env::temp_dir().join(format!("vt-docx-wbib-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bib = dir.join("r.bib");
        std::fs::write(
            &bib,
            "@string{j = {J. Test}}\n@article{a, author={Doe, Jane and Roe, Richard}, title={First}, journal=j, year=2001, pages={1--2}}\n@book{b, author={Jean-Paul Sartre}, title={Second}, publisher={P}, year={1999}}\n@misc{c, title=\"Third {Q}\", howpublished={Online}, year=2020, url={http://x.org}}\n@comment{ignored}",
        )
        .unwrap();
        let input = ExportInput { bib_files: vec![bib], ..Default::default() };
        let (p, w) = parts(
            "\\begin{document}\\cite{b} \\citep{a,b} \\citet{a} \\citeauthor{b} \\citeyear{a} \\cite{zzz}\\nocite{c}\\printbibliography\\end{document}",
            Some(input),
        );
        let t = text(&p["word/document.xml"]);
        assert!(t.contains("[1] [2, 1] Doe and Roe\u{a0}[2] Sartre 2001 [?]"), "{t}");
        assert!(t.contains("References"));
        assert!(t.contains("[1]\tJ.-P.\u{a0}Sartre, Second. P, 1999."), "{t}");
        assert!(t.contains("[2]\tJ.\u{a0}Doe and R.\u{a0}Roe, “First,” J. Test, pp.\u{a0}1–2, 2001."), "{t}");
        assert!(t.contains("[3]\t“Third Q,” Online, 2020."), "{t}");
        assert!(p["word/_rels/document.xml.rels"].contains("http://x.org"));
        assert!(w.iter().any(|x| x.contains("zzz")));
        // thebibliography
        let (d, _) = doc("\\cite{k2,k1}\\begin{thebibliography}{9}\\bibitem{k1} One.\\bibitem[X]{k2} Two.\\end{thebibliography}");
        let t = text(&d);
        assert!(t.contains("[X, 1]") && t.contains("[1]\tOne.") && t.contains("[X]\tTwo."), "{t}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bib_parser_details() {
        let mut s = HashMap::new();
        let e = parse_bib(
            "@Article{k1,\n title = {A {B} \"c\"},\n author = \"X and {Y Corp}\",\n month = jan,\n note = {a} # \" b\",\n}\n@misc(k2, title={T})",
            &mut s,
        );
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].kind, "article");
        assert_eq!(e[0].f("title"), Some("A {B} \"c\""));
        assert_eq!(e[0].f("month"), Some("January"));
        assert_eq!(e[0].f("note"), Some("a b"));
        assert_eq!(e[1].key, "k2");
        assert_eq!(fmt_authors("X and {Y Corp}"), "X and {Y Corp}");
        assert_eq!(fmt_authors("Knuth, Donald E."), "D.~E.~Knuth");
        assert_eq!(fmt_authors("A B and C D and E F"), "A.~B, C.~D, and E.~F");
        assert_eq!(fmt_authors("A B and others"), "A.~B et~al.");
        assert_eq!(fmt_authors("Ludwig van Beethoven"), "L.~van Beethoven");
        assert_eq!(fmt_authors("{\\'E}mile Zola"), "{\\'E}.~Zola");
        assert_eq!(last_names("A B and C D and E F"), "B et~al.");
    }

    #[test]
    fn accent_tables_are_consistent() {
        for a in ["'", "`", "^", "\"", "~", "=", ".", "u", "v", "H", "c", "k", "r", "d", "b", "t"] {
            let (b, r, _) = accent_table(a).unwrap();
            assert_eq!(b.chars().count(), r.chars().count(), "accent {a}");
        }
        assert_eq!(compose("'", "e"), "é");
        assert_eq!(compose("d", "a"), "a\u{0323}");
    }

    #[test]
    fn theorems_and_envs() {
        let (d, w) = doc("\\newtheorem{thm}{Theorem}[section]\\newtheorem{cor}[thm]{Corollary}\\begin{document}\\section{S}\\begin{thm}[N]A\\end{thm}\\begin{cor}B\\end{cor}\\begin{lemma}C\\end{lemma}\\begin{proof}P\\end{proof}\\begin{weird}W\\end{weird}\\begin{tikzpicture}\\draw;\\end{tikzpicture}\\end{document}");
        let t = text(&d);
        assert!(t.contains("Theorem 1.1 (N). A"), "{t}");
        assert!(t.contains("Corollary 1.2. B"), "{t}");
        assert!(t.contains("Lemma 1. C"), "{t}");
        assert!(t.contains("Proof. P\u{a0}∎"), "{t}");
        assert!(t.contains("W") && t.contains("[TikZ figure]"));
        assert!(w.iter().any(|x| x.contains("weird")));
        assert!(w.iter().any(|x| x.contains("TikZ")));
    }

    #[test]
    fn footnotes_and_links() {
        let (p, _) = parts("A \\footnote{N \\url{http://a.b/c_d} \\footnote{inner}}.\\href{http://x.y/?a=1&b=2}{L}", None);
        let d = &p["word/document.xml"];
        let n = &p["word/footnotes.xml"];
        assert!(d.contains("A</w:t></w:r><w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteReference w:id=\"1\"/>"), "space before footnote trimmed: {d}");
        assert!(n.contains("<w:footnote w:id=\"1\">") && n.contains("<w:footnoteRef/>"));
        assert!(n.contains("c_d<") && n.contains("> (<") && n.contains("inner"), "{n}");
        assert!(p["word/_rels/footnotes.xml.rels"].contains("http://a.b/c_d"));
        assert!(p["word/_rels/document.xml.rels"].contains("http://x.y/?a=1&amp;b=2"));
        assert!(d.contains("<w:hyperlink r:id="));
    }

    #[test]
    fn code_and_algorithms() {
        let (d, _) = doc("\\begin{lstlisting}\nif (a < b) {\n\treturn `x`;\n}\n\\end{lstlisting}\\begin{algorithmic}\\State x\\If{c}\\State y\\EndIf\\end{algorithmic}");
        assert_eq!(d.matches("<w:pStyle w:val=\"SourceCode\"/>").count(), 3);
        assert!(d.contains("if (a &lt; b) {") && d.contains("    return `x`;"), "{d}");
        assert!(d.contains("<w:ind w:left=\"360\"/>"), "indented algorithm line: {d}");
        let t = text(&d);
        assert!(t.contains("if c then") && t.contains("end if"), "{t}");
    }

    #[test]
    fn unknown_and_dropped_commands() {
        let (d, w) = doc("\\usepackage{x}\\vspace{1cm}\\label{l}\\foo[o]{kept}\\resizebox{\\linewidth}{!}{inside}\\hspace{1em}\\ref{r}");
        let t = text(&d);
        assert!(t.contains("kept") && t.contains("inside") && t.contains("??"), "{t}");
        assert!(!t.contains("1cm") && !t.contains("linewidth") && !t.contains("[o]"), "{t}");
        assert!(w.iter().any(|x| x.contains("\\foo")), "{w:?}");
        assert!(!w.iter().any(|x| x.contains("\\vspace") || x.contains("\\label") || x.contains("\\usepackage")), "{w:?}");
    }

    #[test]
    fn misc_helpers() {
        assert_eq!(roman(1994, true), "MCMXCIV");
        assert_eq!(roman(0, true), "0");
        assert_eq!(roman(4000, true), "4000");
        assert_eq!(roman(2_000_000_000, true), "2000000000");
        assert_eq!(letter(1, true), "A");
        assert_eq!(letter(27, false), "aa");
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_454), (2026, 1, 1));
        assert_eq!(smart("``a'' -- b --- c's"), "“a” – b — c’s");
        let (s, tag, nonum) = extract_tag("x \\tag{A} \\nonumber");
        assert_eq!((s.trim(), tag.as_deref(), nonum), ("x", Some("(A)"), true));
        let (s, tag, nonum) = extract_tag("x \\tag{\\text{A}} \\notagging + y");
        assert_eq!(tag.as_deref(), Some("(A)"));
        assert!(!nonum);
        assert!(s.contains("\\notagging"), "{s}");
        assert_eq!(clean_url(" http://a.b/c\\_d\\%20 "), "http://a.b/c_d%20");
        let p = split_authors(&tokenize("A \\and B {C \\and D}"));
        assert_eq!(p.len(), 2);
        assert!(std::mem::size_of::<Tok>() <= 32, "Tok size = {}", std::mem::size_of::<Tok>());
    }

    #[test]
    fn security_path_traversal_and_unc_rejected() {
        let root = std::env::temp_dir().join(format!("vt-docx-sec-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let allowed = root.join("allowed");
        let secret = root.join("secret");
        std::fs::create_dir_all(&allowed).unwrap();
        std::fs::create_dir_all(&secret).unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(32u32.to_be_bytes());
        png.extend(32u32.to_be_bytes());
        png.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
        std::fs::write(allowed.join("ok.png"), &png).unwrap();
        std::fs::write(allowed.join("ok.txt"), "ALLOWED_CODE").unwrap();
        std::fs::write(secret.join("secret.png"), &png).unwrap();
        std::fs::write(secret.join("secret.txt"), "TOP_SECRET_DATA").unwrap();

        let abs_secret_png = secret.join("secret.png").to_string_lossy().replace('\\', "/");
        let abs_secret_txt = secret.join("secret.txt").to_string_lossy().replace('\\', "/");
        let tex = format!(
            "\\graphicspath{{{{../secret/}}}}\
             \\includegraphics{{../secret/secret.png}}\
             \\includegraphics{{secret.png}}\
             \\includegraphics{{{abs_secret_png}}}\
             \\includegraphics{{\\\\evil.invalid\\share\\a.png}}\
             \\includegraphics{{//evil.invalid/share/a.png}}\
             \\lstinputlisting{{../secret/secret.txt}}\
             \\VerbatimInput{{{abs_secret_txt}}}\
             \\VerbatimInput{{\\\\evil.invalid\\share\\s.txt}}\
             \\includegraphics{{ok.png}}\
             \\lstinputlisting{{ok.txt}}"
        );
        let input = ExportInput {
            resource_dirs: vec![allowed.clone()],
            bib_files: vec![PathBuf::from("\\\\evil.invalid\\share\\r.bib")],
            ..Default::default()
        };
        let (p, w) = parts(&tex, Some(input));
        let d = &p["word/document.xml"];
        assert!(!d.contains("TOP_SECRET_DATA"), "leaked secret listing");
        assert!(d.contains("ALLOWED_CODE"), "allowed listing should work");
        assert_eq!(d.matches("<w:drawing>").count(), 1, "only allowed image should embed: {d}");
        assert!(w.iter().any(|m| m.contains("Bibliography path rejected")), "{w:?}");
        assert!(read_capped(&allowed.join("ok.txt"), 4).is_err(), "size cap must reject");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn security_bib_injection_and_raw_percent() {
        let dir = std::env::temp_dir().join(format!("vt-docx-sec-bib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("secret.txt"), "SECRET_FROM_BIB").unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(32u32.to_be_bytes());
        png.extend(32u32.to_be_bytes());
        png.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
        std::fs::write(dir.join("ok.png"), &png).unwrap();
        let bib = dir.join("evil.bib");
        std::fs::write(
            &bib,
            "@article{k, author={Alice Smith}, title={50% faster \\textbf{Bold} $\\alpha$ \\VerbatimInput{secret.txt} \\lstinputlisting{secret.txt} \\includegraphics{ok.png}}, journal={J}, year=2025, url={javascript:alert(1)}}\n",
        )
        .unwrap();
        let input = ExportInput { resource_dirs: vec![dir.clone()], bib_files: vec![bib], ..Default::default() };
        let (p, _) = parts("\\begin{document}\\cite{k}\\printbibliography\\end{document}", Some(input));
        let d = &p["word/document.xml"];
        let t = text(d);
        assert!(!d.contains("SECRET_FROM_BIB"), "bib injection read file: {d}");
        assert!(!d.contains("<w:drawing>"), "bib injection embedded image: {d}");
        assert!(!p["word/_rels/document.xml.rels"].contains("javascript:"), "unsafe bib url emitted");
        assert!(t.contains("50% faster Bold"), "raw % or safe formatting broken: {t}");
        assert!(d.contains(">α<"), "inline math in bib should work: {d}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dos_macro_and_env_billion_laughs_and_deep_recursion() {
        // Environment Billion Laughs
        let mut w = Vec::new();
        let t = expand(tokenize("\\newenvironment{b}{\\begin{b}\\begin{b}}{}\\begin{b}\\end{b}"), &mut w);
        assert!(t.len() <= MAX_EXPAND_TOKENS + 100);
        assert!(w.iter().any(|x| x.contains("recursive")), "{w:?}");

        // Macro Billion Laughs
        let mut w = Vec::new();
        let t = expand(
            tokenize("\\def\\a#1{#1#1#1#1#1#1#1#1#1#1}\\a{\\a{\\a{\\a{\\a{\\a{\\a{x}}}}}}}"),
            &mut w,
        );
        assert!(t.len() <= MAX_EXPAND_TOKENS + 100);
        assert!(w.iter().any(|x| x.contains("recursive")), "{w:?}");

        // Deep braces / nested formatting / deep initial() must not stack-overflow
        let (d, _) = doc(&"{".repeat(10_000));
        assert!(!d.is_empty());
        let (d, _) = doc(&("\\textbf{".repeat(400) + "hi" + &"}".repeat(400)));
        assert!(text(&d).contains("hi"));
        let deep_name = format!("{}Alice{}", "{".repeat(5_000), "}".repeat(5_000));
        assert_eq!(initial(&deep_name), "A.");
    }

    #[test]
    fn ooxml_invariants_tables_footnotes_links_lists_counters() {
        // Table negative & huge widths
        let (d, _) = doc("\\begin{tabular}{L{-2in} p{9999999in} p{9999999in} C{0.01pt}} a & b & c & d \\end{tabular}");
        assert!(!d.contains("w:w=\"-"), "negative width: {d}");
        assert!(!d.contains("w:w=\"0\" w:type=\"dxa\""), "zero cell width: {d}");
        assert!(!d.contains("<w:gridCol w:w=\"0\"/>"), "zero gridCol: {d}");

        // \setcounter overflow & book secnumdepth preservation
        let (d, _) = doc("\\setcounter{part}{4294967295}\\part{Huge}");
        assert!(text(&d).contains("Part 100001 Huge"), "{d}");
        let (d, _) = doc("\\documentclass{book}\\setcounter{secnumdepth}{3}\\begin{document}\\chapter{C}\\section{S}\\subsection{SS}\\subsubsection{SSS}\\end{document}");
        assert!(text(&d).contains("1.1.1.1 SSS"), "preamble secnumdepth clobbered: {}", text(&d));

        // Footnote ending with table must end with <w:p>
        let (p, _) = parts("Hi\\footnote{\\begin{tabular}{ll} a & b \\end{tabular}}", None);
        let fn_xml = &p["word/footnotes.xml"];
        assert!(!fn_xml.contains("</w:tbl></w:footnote>"), "invalid footnote ending with tbl: {fn_xml}");
        assert!(fn_xml.contains("</w:tbl><w:p>") && fn_xml.contains("</w:p></w:footnote>"), "{fn_xml}");

        // No <m:oMathPara> or page break inside <w:hyperlink> or headings
        let (p, _) = parts("\\section{H \\[a+b\\]} \\href{https://example.com/a b{c}[d]?q=1%202}{L \\[x^2\\] \\newpage end}", None);
        let d = &p["word/document.xml"];
        assert!(!d.contains("<m:oMathPara>"), "display math leaked into inline context: {d}");
        let h_start = d.find("<w:hyperlink").unwrap();
        let h_end = d[h_start..].find("</w:hyperlink>").unwrap() + h_start;
        let h_slice = &d[h_start..h_end];
        assert!(h_slice.contains("<m:oMath>") && !h_slice.contains("<w:br w:type=\"page\"/>"), "{h_slice}");
        assert!(p["word/_rels/document.xml.rels"].contains("https://example.com/a%20b%7Bc%7D%5Bd%5D?q=1%202"), "{}", p["word/_rels/document.xml.rels"]);

        // Unsafe / invalid hyperlink schemes degrade to plain text
        let (p, _) = parts("\\href{javascript:alert(1)}{js} \\href{file:///etc/passwd}{f} \\href{\\\\evil\\share}{u} \\href{example.com}{n}", None);
        assert!(!p["word/document.xml"].contains("<w:hyperlink"), "unsafe links emitted");
        assert!(!p["word/_rels/document.xml.rels"].contains("TargetMode=\"External\""), "unsafe rels emitted");
        assert!(text(&p["word/document.xml"]).contains("js f u n"));

        // vMerge clear on overlapping \multicolumn and no column shift on multi-col \multirow
        let (d, _) = doc("\\begin{tabular}{ll} A & \\multirow{3}{*}{B} \\\\ \\multicolumn{2}{c}{Wide} \\\\ C & \\\\ \\end{tabular}");
        assert_eq!(d.matches("<w:vMerge/>").count(), 0, "orphaned vMerge after multicolumn: {d}");

        let (d, _) = doc("\\begin{tabular}{lll} \\multicolumn{2}{c}{\\multirow{2}{*}{X}} & Y \\\\ & & Z \\\\ \\end{tabular}");
        assert_eq!(d.matches("<w:gridCol").count(), 3, "multi-col multirow shifted columns: {d}");
        assert_eq!(d.matches("<w:gridSpan w:val=\"2\"/>").count(), 2, "{d}");
        assert!(d.contains("<w:vMerge/>"), "{d}");

        // List startOverride clamped to signed 32-bit
        let (p, _) = parts("\\begin{enumerate}[start=4294967295]\\item a\\end{enumerate}", None);
        assert!(p["word/numbering.xml"].contains("<w:startOverride w:val=\"999999\"/>"), "{}", p["word/numbering.xml"]);
    }

    #[test]
    fn fidelity_misc_fixes() {
        // \enquote*
        let (d, _) = doc("\\enquote{double} \\enquote*{single}");
        assert!(text(&d).contains("“double” ‘single’"), "{}", text(&d));

        // Numbered align preserves <m:aln/>
        let (d, _) = doc("\\begin{align} a &= b \\\\ c &= d \\end{align}");
        assert!(text(&d).contains("(1)") && text(&d).contains("(2)"));
        assert_eq!(d.matches("<m:aln/>").count(), 2, "numbered align lost alignment: {d}");

        // \textcolor[model] and \color[model]
        let (d, _) = doc("\\textcolor[HTML]{112233}{H}\\textcolor[rgb]{1,0,0}{R}{\\color[RGB]{0,128,255}B}");
        assert!(d.contains("112233") && d.contains("FF0000") && d.contains("0080FF"), "{d}");

        // image_size height=\linewidth and inf/NaN guards
        let info = ImgInfo { ext: "png", w: 960, h: 480, dpi: None };
        assert_eq!(image_size(&info, "height=0.5\\linewidth", 6.0).1, 3 * 914_400);
        let (cx, cy) = image_size(&info, "scale=inf", 6.0);
        assert_eq!((cx, cy), (6 * 914_400, 3 * 914_400));
        let (cx, cy) = image_size(&info, "scale=1e308", 6.0);
        assert_eq!((cx, cy), (6 * 914_400, 3 * 914_400));

        // Macro / env edge cases
        let mut w = Vec::new();
        let t = expand(tokenize("\\newenvironment{e}{[}{]}\\provideenvironment{e}{(}{)}\\begin{e}x\\end{e}"), &mut w);
        assert_eq!(plain(&t), "[x]");
        let t = expand(tokenize("\\DeclareMathOperator{\\section}{sec}\\section{S}"), &mut w);
        assert!(t.contains(&Tok::Cmd("section".into())));
        let mut w = Vec::new();
        let t = expand(tokenize("\\let\\old\\vec\\renewcommand{\\vec}[1]{\\old{#1}}\\vec{x}"), &mut w);
        assert!(w.is_empty(), "{w:?}");
        assert!(t.contains(&Tok::Cmd("vec".into())));
        let mut w = Vec::new();
        let t = expand(tokenize("\\def\\unclosed\n\nStill here"), &mut w);
        assert!(plain(&t).contains("Still here"), "{}", plain(&t));

        // Table stray }, \cellcolor before \multicolumn, nested *{n}{*{m}{c}}
        let c = parse_colspec(&tokenize("*{2}{*{3}{c}}"), 6.0);
        assert_eq!(c.len(), 6);
        let (d, _) = doc("\\begin{tabular}{ll} a} & b \\\\ \\cellcolor{gray}\\multicolumn{2}{c}{H} \\end{tabular}");
        assert!(d.contains("<w:gridSpan w:val=\"2\"/>") && text(&d).contains("H"), "{d}");

        // \\[\baselineskip] does not leak []
        let (d, _) = doc("a\\\\[\\baselineskip]b");
        assert!(!text(&d).contains("[]"), "{}", text(&d));

        // \mintinline[opts]{lang}|...| and nested braces in \lstinline{...}
        let (d, _) = doc("\\mintinline[fontsize=\\small]{python}|x = 1| \\lstinline{f({a})}");
        let t = text(&d);
        assert!(t.contains("x = 1") && t.contains("f({a})"), "{t}");

        // PNG truncated pHYs chunk (len = 0) does not corrupt DPI
        let mut bad_png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bad_png.extend(100u32.to_be_bytes());
        bad_png.extend(100u32.to_be_bytes());
        bad_png.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
        bad_png.extend(0u32.to_be_bytes());
        bad_png.extend(b"pHYs");
        bad_png.extend([0, 0, 0, 1, 0, 0, 0, 1, 1]); // bogus trailing bytes beyond len=0
        let info = image_info(&bad_png).unwrap();
        assert_eq!(info.dpi, None);

        // Multiple \end{document} stops at first
        let (d, _) = doc("\\begin{document}Keep\\end{document}Skip\\end{document}");
        let t = text(&d);
        assert!(t.contains("Keep") && !t.contains("Skip"), "{t}");

        // \title / \author not double-parsed with duplicate unresolved_refs
        let (_, w) = doc("\\title{T \\ref{m}}\\begin{document}\\maketitle\\end{document}");
        assert!(w.iter().any(|x| x.contains("1 cross-reference")), "{w:?}");

        // Nested math inside \text{...} inside inline $...$ keeps the full formula intact
        let (d, _) = doc("\\begin{document}$f(x) = 0 \\text{ for $x > 0$}$\\end{document}");
        assert!(d.contains("m:oMath") && d.contains("for ") && !text(&d).contains("text{"), "{d}");

        // \href with optional argument and \url inside macro parameter #1
        let (d, _) = doc("\\newcommand{\\myurl}[1]{\\url{#1}}\\begin{document}\\href[pdfnewwindow=true]{https://example.com}{Link} \\myurl{https://example.org}\\end{document}");
        let t = text(&d);
        assert!(t.contains("Link") && t.contains("https://example.org"), "{t}");

        // KOMA-Script \addsec is unnumbered
        let (d, _) = doc("\\begin{document}\\addsec{Unnumbered}\\end{document}");
        let t = text(&d);
        assert!(t.contains("Unnumbered") && !t.contains("1 Unnumbered"), "{t}");

        // longtable \endhead caption does not duplicate \endfirsthead caption
        let (d, _) = doc("\\begin{document}\\begin{longtable}{ll}\\caption{Once}\\\\\\endfirsthead\\caption{Once (cont.)}\\\\\\endhead a & b\\\\\\end{longtable}\\end{document}");
        let t = text(&d);
        assert_eq!(t.matches("Once").count(), 1, "{t}");
    }
}
