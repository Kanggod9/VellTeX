//! Whole-file balance checks: braces and `\begin`/`\end` environments.
//!
//! These run over the entire file (preamble included) up to an uncommented `\end{document}`.
//! Comments, `\verb`, and verbatim-like environments are skipped. `\begin`/`\end` inside the
//! bodies of definitions (`\newcommand`, `\newenvironment`, `\def`, ...) are ignored because
//! they are legitimately unbalanced there.

use crate::latex::{self, EnvKind};
use crate::prose::{find_group_end, find_uncommented, line_of};
use crate::rules;
use crate::{RawDiag, Severity};

/// Maximum number of brace diagnostics reported per file (one real error usually cascades).
const MAX_BRACE_DIAGS: usize = 10;

struct Env<'a> {
    name: &'a str,
    /// Byte range of the whole `\begin{name}`.
    begin: (usize, usize),
}

/// Runs the balance checks and appends diagnostics.
pub(crate) fn check(src: &str, out: &mut Vec<RawDiag>) {
    let b = src.as_bytes();
    let end = find_uncommented(src, "\\end{document}", 0)
        .map(|i| i + "\\end{document}".len())
        .unwrap_or(src.len());

    let mut braces: Vec<usize> = Vec::new();
    let mut envs: Vec<Env<'_>> = Vec::new();
    let mut brace_diags = 0usize;
    // `\begin`/`\end` before this position are inside a definition body.
    let mut defs_until = 0usize;

    let mut i = 0usize;
    while i < end {
        match b[i] {
            b'%' => {
                while i < end && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'{' => {
                braces.push(i);
                i += 1;
            }
            b'}' => {
                if braces.pop().is_none() && brace_diags < MAX_BRACE_DIAGS {
                    brace_diags += 1;
                    out.push(
                        RawDiag::new(
                            i,
                            i + 1,
                            Severity::Error,
                            "syntax",
                            rules::UNBALANCED_BRACE,
                            "Unmatched closing brace `}` (no `{` opens it)",
                        )
                        .with_suggestions(["", "\\}"]),
                    );
                }
                i += 1;
            }
            b'\\' => {
                let start = i;
                let p = i + 1;
                if p >= end {
                    break;
                }
                if !b[p].is_ascii_alphabetic() {
                    // Control symbol: `\{`, `\}`, `\%`, `\\`, ...
                    i = p + src[p..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                let mut q = p;
                while q < end && (b[q].is_ascii_alphabetic() || b[q] == b'@') {
                    q += 1;
                }
                let name = &src[p..q];
                i = q;
                match name {
                    "verb" => {
                        i = skip_verb(src, i, end);
                    }
                    "Verb" | "lstinline" => {
                        i = skip_inline_verbatim(src, i, end, false);
                    }
                    "mintinline" => {
                        i = skip_inline_verbatim(src, i, end, true);
                    }
                    "begin" | "end" => {
                        let Some((env, name_end)) = read_env_name(src, i, end) else {
                            continue;
                        };
                        let in_def = start < defs_until;
                        // The `{name}` group is balanced by construction; skip it.
                        i = name_end;
                        if in_def {
                            continue;
                        }
                        if name == "begin" {
                            if latex::env_kind(env) == EnvKind::Verbatim {
                                let pat = format!("\\end{{{env}}}");
                                match src[i..end].find(&pat) {
                                    Some(k) => {
                                        i += k + pat.len();
                                        continue;
                                    }
                                    None => {
                                        out.push(unclosed(env, (start, name_end)));
                                        i = end;
                                        continue;
                                    }
                                }
                            }
                            envs.push(Env {
                                name: env,
                                begin: (start, name_end),
                            });
                        } else {
                            end_env(src, env, (start, name_end), &mut envs, out);
                        }
                    }
                    _ if definition_groups(name) > 0 => {
                        let groups = definition_groups(name);
                        defs_until = defs_until.max(definition_end(src, i, end, groups));
                    }
                    _ => {}
                }
            }
            _ => i += 1,
        }
    }

    for &open in braces
        .iter()
        .take(MAX_BRACE_DIAGS.saturating_sub(brace_diags))
    {
        out.push(RawDiag::new(
            open,
            open + 1,
            Severity::Error,
            "syntax",
            rules::UNBALANCED_BRACE,
            "Unclosed brace `{`: missing matching `}`",
        ));
    }
    for env in envs {
        out.push(unclosed(env.name, env.begin));
    }
}

fn unclosed(name: &str, range: (usize, usize)) -> RawDiag {
    RawDiag::new(
        range.0,
        range.1,
        Severity::Error,
        "syntax",
        rules::ENV_UNCLOSED,
        format!("`\\begin{{{name}}}` is never closed (missing `\\end{{{name}}}`)"),
    )
}

fn end_env<'a>(
    src: &str,
    name: &'a str,
    range: (usize, usize),
    envs: &mut Vec<Env<'a>>,
    out: &mut Vec<RawDiag>,
) {
    match envs.last() {
        Some(top) if top.name == name => {
            envs.pop();
        }
        Some(_) if envs.iter().any(|e| e.name == name) => {
            // Everything opened after the matching \begin was left unclosed.
            while let Some(e) = envs.pop() {
                if e.name == name {
                    break;
                }
                out.push(unclosed(e.name, e.begin));
            }
        }
        Some(top) => {
            let line = line_of(src, top.begin.0);
            out.push(
                RawDiag::new(
                    range.0,
                    range.1,
                    Severity::Error,
                    "syntax",
                    rules::ENV_MISMATCH,
                    format!(
                        "`\\end{{{name}}}` does not match `\\begin{{{}}}` (line {line})",
                        top.name
                    ),
                )
                .with_suggestions([format!("\\end{{{}}}", top.name)]),
            );
            envs.pop();
        }
        None => {
            out.push(
                RawDiag::new(
                    range.0,
                    range.1,
                    Severity::Error,
                    "syntax",
                    rules::ENV_UNOPENED,
                    format!("`\\end{{{name}}}` without a matching `\\begin{{{name}}}`"),
                )
                .with_suggestions([""]),
            );
        }
    }
}

/// Reads `{name}` at `i` (after optional spaces). Returns the name and the position after `}`.
fn read_env_name(src: &str, i: usize, end: usize) -> Option<(&str, usize)> {
    let b = src.as_bytes();
    let mut p = i;
    while p < end && matches!(b[p], b' ' | b'\t') {
        p += 1;
    }
    if p >= end || b[p] != b'{' {
        return None;
    }
    let limit = end.min(p + 128);
    let close = b[p + 1..limit].iter().position(|&c| c == b'}')? + p + 1;
    let name = src.get(p + 1..close)?.trim();
    if name.is_empty() || name.contains(['{', '\\', '\n']) {
        return None;
    }
    Some((name, close + 1))
}

/// Skips `\verb<d>...<d>` (the position is right after `verb`).
fn skip_verb(src: &str, mut i: usize, end: usize) -> usize {
    let b = src.as_bytes();
    if i < end && b[i] == b'*' {
        i += 1;
    }
    let Some(delim) = src.get(i..end).and_then(|s| s.chars().next()) else {
        return i;
    };
    if delim.is_alphabetic() || delim.is_whitespace() {
        return i;
    }
    let from = i + delim.len_utf8();
    let line_end = b[from.min(end)..end]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(end, |k| from + k);
    match src.get(from..line_end).and_then(|s| s.find(delim)) {
        Some(k) => from + k + delim.len_utf8(),
        None => line_end,
    }
}

/// Skips `\Verb[opts]<d>...<d>`, `\lstinline[opts]<d>...<d>` / `{...}`, and
/// `\mintinline[opts]{lang}<d>...<d>` / `{...}`.
fn skip_inline_verbatim(src: &str, mut i: usize, end: usize, has_lang: bool) -> usize {
    let b = src.as_bytes();
    if i < end && b[i] == b'*' {
        i += 1;
    }
    while i < end && matches!(b[i], b' ' | b'\t') {
        i += 1;
    }
    if i < end && b[i] == b'[' {
        let mut d = 0usize;
        while i < end {
            if b[i] == b'[' {
                d += 1;
            } else if b[i] == b']' {
                d -= 1;
                if d == 0 {
                    i += 1;
                    break;
                }
            }
            i += 1;
        }
    }
    if has_lang {
        while i < end && matches!(b[i], b' ' | b'\t') {
            i += 1;
        }
        if i < end && b[i] == b'{' {
            let mut d = 0usize;
            while i < end {
                if b[i] == b'{' {
                    d += 1;
                } else if b[i] == b'}' {
                    d -= 1;
                    if d == 0 {
                        i += 1;
                        break;
                    }
                }
                i += 1;
            }
        }
    }
    while i < end && matches!(b[i], b' ' | b'\t') {
        i += 1;
    }
    if i < end && b[i] == b'{' {
        let mut d = 0usize;
        while i < end {
            if b[i] == b'{' {
                d += 1;
            } else if b[i] == b'}' {
                d -= 1;
                if d == 0 {
                    return i + 1;
                }
            }
            i += 1;
        }
        return end;
    }
    skip_verb(src, i, end)
}

/// Number of groups (name + bodies) taken by a definition command, 0 if not one.
fn definition_groups(name: &str) -> usize {
    match name {
        "newcommand"
        | "renewcommand"
        | "providecommand"
        | "DeclareRobustCommand"
        | "def"
        | "gdef"
        | "edef"
        | "xdef" => 2,
        "newenvironment"
        | "renewenvironment"
        | "NewDocumentCommand"
        | "RenewDocumentCommand"
        | "ProvideDocumentCommand"
        | "DeclareDocumentCommand" => 3,
        "NewDocumentEnvironment" | "RenewDocumentEnvironment" => 4,
        _ => 0,
    }
}

/// End of the arguments of a definition command starting at `i` (right after its name):
/// skips `*`, a control-sequence or braced name, optional args, parameter text and up to
/// `max_groups` groups (name + bodies) in total. Unbalanced input yields `i`.
fn definition_end(src: &str, i: usize, end: usize, max_groups: usize) -> usize {
    let b = src.as_bytes();
    let mut p = i;
    let skip_ws = |mut p: usize| {
        while p < end && matches!(b[p], b' ' | b'\t' | b'\r' | b'\n') {
            p += 1;
        }
        p
    };
    if p < end && b[p] == b'*' {
        p += 1;
    }
    let mut groups = 0;
    let mut last = i;
    for _ in 0..8 {
        p = skip_ws(p);
        if p >= end {
            break;
        }
        match b[p] {
            b'\\' if groups == 0 => {
                p += 1;
                while p < end && (b[p].is_ascii_alphabetic() || b[p] == b'@') {
                    p += 1;
                }
                groups += 1;
                last = p;
            }
            b'{' => match find_group_end(b, p, end, 200_000) {
                Some(close) => {
                    p = close + 1;
                    groups += 1;
                    last = p;
                }
                None => return i,
            },
            b'[' => match b[p..end.min(p + 256)].iter().position(|&c| c == b']') {
                Some(k) => p += k + 1,
                None => break,
            },
            b'#' => {
                p += 1;
                while p < end && b[p].is_ascii_digit() {
                    p += 1;
                }
            }
            _ => break,
        }
        if groups >= max_groups {
            break;
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules_of(src: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        check(src, &mut out);
        out.into_iter()
            .map(|d| (d.rule, src[d.from..d.to].to_string()))
            .collect()
    }

    #[test]
    fn balanced_is_clean() {
        let src = "\\begin{document}\n\\begin{itemize}\\item {a} \\{ \\}\\end{itemize}\n% { unbalanced in comment\n\\verb|{|\n\\begin{verbatim}\n{{{\n\\end{verbatim}\n\\end{document}\n}}} after end";
        assert!(rules_of(src).is_empty(), "{:?}", rules_of(src));
    }

    #[test]
    fn braces() {
        assert_eq!(
            rules_of("a { b"),
            vec![("unbalanced-brace".to_string(), "{".to_string())]
        );
        assert_eq!(
            rules_of("a } b"),
            vec![("unbalanced-brace".to_string(), "}".to_string())]
        );
    }

    #[test]
    fn environments() {
        assert_eq!(
            rules_of("\\begin{itemize}\\end{enumerate}"),
            vec![("env-mismatch".to_string(), "\\end{enumerate}".to_string())]
        );
        assert_eq!(
            rules_of("\\begin{center}x"),
            vec![("env-unclosed".to_string(), "\\begin{center}".to_string())]
        );
        assert_eq!(
            rules_of("x\\end{center}"),
            vec![("env-unopened".to_string(), "\\end{center}".to_string())]
        );
        assert_eq!(
            rules_of("\\begin{figure}\\begin{center}\\end{figure}"),
            vec![("env-unclosed".to_string(), "\\begin{center}".to_string())]
        );
    }

    #[test]
    fn definitions_ignored() {
        let src = "\\newcommand{\\bi}{\\begin{itemize}}\n\\newcommand\\ei{\\end{itemize}}\n\\def\\x#1{\\begin{center}#1}\n\\newenvironment{foo}{\\begin{center}}{\\end{center}}";
        assert!(rules_of(src).is_empty(), "{:?}", rules_of(src));
    }
}
