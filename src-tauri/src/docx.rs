//! Word (.docx) import and export.
//!
//! Two converters:
//! * **Pandoc** (preferred when available): best fidelity, Word equations <-> LaTeX math, citations
//!   formatted with `--citeproc`. Found via the setting, a bundled `tools/pandoc/pandoc[.exe]` next to the
//!   app (like `texlive/`), the copy installed by VellTeX, `PATH`, or the standard install folders.
//! * **Built-in** (`vt-docx` crate): no external tools; used when Pandoc is missing or fails.
//!
//! Export first prepares the LaTeX for either converter: `\input`/`\include`/`\subfile` are expanded,
//! cross-references are filled in from the last compile's `.aux` files, and PDF/EPS figures are
//! rasterized to PNG with Ghostscript (TeX Live's `rungs` on Windows, `gs` elsewhere; Word cannot
//! show PDF images).

use crate::tex::distro::TexDistro;
use crate::util::run_capture_timeout;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Converter {
    Auto,
    Pandoc,
    BuiltIn,
}

impl Converter {
    pub fn parse(s: &str) -> Self {
        match s {
            "pandoc" => Converter::Pandoc,
            "builtin" => Converter::BuiltIn,
            _ => Converter::Auto,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ToolsInfo {
    pub pandoc_path: Option<String>,
    pub pandoc_version: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConvertReport {
    /// "Pandoc 3.14" or "VellTeX's built-in converter".
    pub converter: String,
    pub warnings: Vec<String>,
}

// ------------------------------------------------------------------------------------ Pandoc

fn is_pandoc_exe(p: &Path) -> bool {
    if !p.is_file() {
        return false;
    }
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if cfg!(windows) {
        name.eq_ignore_ascii_case("pandoc.exe")
    } else {
        name == "pandoc" && crate::util::is_executable(p)
    }
}

/// Locate Pandoc (`pandoc.exe` on Windows, `pandoc` elsewhere): explicit setting, bundled copy,
/// the copy installed by VellTeX's installer (`<local_dir>/tools/pandoc`), PATH, standard install
/// folders (Windows: `%LOCALAPPDATA%`/`%ProgramFiles%\Pandoc`; macOS: Homebrew/MacPorts;
/// Linux: `/usr/bin`, `/usr/local/bin`, `~/.local/bin`).
pub fn find_pandoc(setting: &str) -> Option<PathBuf> {
    let exe = crate::util::exe_name("pandoc");
    let s = setting.trim();
    if !s.is_empty() {
        let p = PathBuf::from(s);
        let p = if p.is_dir() { p.join(&exe) } else { p };
        if is_pandoc_exe(&p) {
            return Some(p);
        }
    }
    let bundled = |dir: &Path| dir.join("tools").join("pandoc").join(&exe);
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1).take(6) {
            let cand = bundled(dir);
            if is_pandoc_exe(&cand) {
                return Some(cand);
            }
        }
    }
    #[cfg(debug_assertions)]
    {
        let dev = Path::new(env!("CARGO_MANIFEST_DIR")).parent().map(Path::to_path_buf).unwrap_or_default();
        let cand = bundled(&dev);
        if is_pandoc_exe(&cand) {
            return Some(cand);
        }
    }
    let installed = bundled(&crate::util::local_dir());
    if is_pandoc_exe(&installed) {
        return Some(installed);
    }
    if let Some(p) = crate::util::which("pandoc") {
        if is_pandoc_exe(&p) {
            return Some(p);
        }
    }
    let mut std_dirs: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    for var in ["LOCALAPPDATA", "ProgramFiles"] {
        if let Some(base) = std::env::var_os(var) {
            std_dirs.push(PathBuf::from(base).join("Pandoc"));
        }
    }
    #[cfg(target_os = "macos")]
    std_dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(PathBuf::from));
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std_dirs.extend(["/usr/bin", "/usr/local/bin"].map(PathBuf::from));
        if let Some(h) = dirs::home_dir() {
            std_dirs.push(h.join(".local").join("bin"));
        }
    }
    std_dirs.into_iter().map(|d| d.join(&exe)).find(|c| is_pandoc_exe(c))
}

pub fn pandoc_version(p: &Path) -> Option<String> {
    let (code, out, _) = run_capture_timeout(p, &["--version"], None, None, Duration::from_secs(10)).ok()?;
    if code != 0 {
        return None;
    }
    out.lines().next().map(|l| l.trim().replace("pandoc", "Pandoc"))
}

pub fn tools_info(setting: &str) -> ToolsInfo {
    let p = find_pandoc(setting);
    ToolsInfo { pandoc_version: p.as_deref().and_then(pandoc_version), pandoc_path: p.map(|p| p.to_string_lossy().to_string()) }
}

fn run_pandoc(pandoc: &Path, args: &[String], cwd: &Path) -> anyhow::Result<Vec<String>> {
    let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let (code, _out, err) = run_capture_timeout(pandoc, &a, Some(cwd), None, Duration::from_secs(120))?;
    if code != 0 {
        let msg = err.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        anyhow::bail!("Pandoc failed (exit code {code}){}", if msg.is_empty() { String::new() } else { format!(": {msg}") });
    }
    Ok(err
        .lines()
        .filter_map(|l| l.trim().strip_prefix("[WARNING]").map(|w| w.trim().to_string()))
        .filter(|w| !w.is_empty())
        .collect())
}

/// Portable TeX Live / Overleaf font for CJK text in XeLaTeX (via Pandoc's `CJKmainfont` + `CJKoptions`).
fn cjk_font(text: &str) -> (&'static str, &'static str) {
    let kana = text.chars().any(|c| ('\u{3040}'..='\u{30FF}').contains(&c));
    let hangul = text.chars().any(|c| ('\u{AC00}'..='\u{D7AF}').contains(&c));
    if hangul {
        ("UnBatang.ttf", "BoldFont=UnBatangBold.ttf")
    } else if kana {
        ("HaranoAjiMincho-Regular.otf", "BoldFont=HaranoAjiMincho-Bold.otf")
    } else {
        ("FandolSong-Regular.otf", "BoldFont=FandolSong-Bold.otf")
    }
}

/// Pick the converter for this request; `Err` when Pandoc was required but not found.
fn choose(choice: Converter, pandoc: Option<&Path>) -> anyhow::Result<Option<PathBuf>> {
    match (choice, pandoc) {
        (Converter::BuiltIn, _) | (Converter::Auto, None) => Ok(None),
        (Converter::Pandoc, None) => anyhow::bail!(
            "Pandoc was not found. Install it (pandoc.org), set its location in Settings → Word (.docx), or choose the built-in converter."
        ),
        (_, Some(p)) => Ok(Some(p.to_path_buf())),
    }
}

// ------------------------------------------------------------------------------------ import

/// Convert `docx` into `dir/main.tex` plus its images. Returns the engine to use and the report.
pub fn import_docx(docx: &Path, dir: &Path, choice: Converter, pandoc: Option<&Path>) -> anyhow::Result<(String, ConvertReport)> {
    std::fs::create_dir_all(dir)?;
    match choose(choice, pandoc)? {
        None => builtin_import(docx, dir, Vec::new()),
        Some(p) => match pandoc_import(&p, docx, dir) {
            Ok(r) => Ok(r),
            Err(e) if choice == Converter::Auto => {
                let _ = std::fs::remove_dir_all(dir.join("media"));
                builtin_import(docx, dir, vec![format!("{e:#}. The built-in converter was used instead.")])
            }
            Err(e) => Err(e),
        },
    }
}

fn builtin_import(docx: &Path, dir: &Path, mut warnings: Vec<String>) -> anyhow::Result<(String, ConvertReport)> {
    let r = vt_docx::docx_to_latex(docx, dir, "figures")?;
    let (mut tex, needs_unicode_engine) = fix_unicode_for_latex(&r.latex);
    ensure_amssymb_if_needed(&mut tex);
    let mut engine = r.engine;
    if needs_unicode_engine && engine == "pdflatex" {
        engine = "xelatex".into();
    } else if engine == "xelatex" && !needs_unicode_engine && !vt_docx::needs_xelatex(&tex) {
        // The reader chose XeLaTeX for characters the clean-up has since replaced: pdfLaTeX is enough
        // (and faster, with the precompiled preamble).
        if let Some(i) = tex.find("\\usepackage{fontspec}\n") {
            tex.replace_range(i..i + "\\usepackage{fontspec}\n".len(), "\\usepackage[T1]{fontenc}\n\\usepackage{lmodern}\n");
            engine = "pdflatex".into();
        }
    }
    crate::util::write_atomic(&dir.join("main.tex"), tex.as_bytes())?;
    warnings.extend(r.warnings);
    Ok((engine, ConvertReport { converter: "VellTeX's built-in converter".into(), warnings }))
}

fn find_uncommented_marker(tex: &str, marker: &str, from: usize) -> Option<usize> {
    let mut offset = from;
    let slice = tex.get(from..)?;
    for line in slice.split_inclusive('\n') {
        let code = strip_comment(line);
        if let Some(pos) = code.find(marker) {
            return Some(offset + pos);
        }
        offset += line.len();
    }
    None
}

fn has_cmd_token(text: &str, cmd: &str) -> bool {
    let mut from = 0;
    while let Some(pos) = text[from..].find(cmd) {
        let abs = from + pos;
        let after = abs + cmd.len();
        let next_is_alpha = text[after..].chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false);
        if !next_is_alpha {
            return true;
        }
        from = after;
    }
    false
}

/// Ensure `\usepackage{amssymb}` is present when `\square`, `\blacksquare`, or `\checkmark` appear
/// outside verbatim/comments and neither `amssymb` nor `unicode-math` is already loaded.
fn ensure_amssymb_if_needed(tex: &mut String) {
    let mut needs = false;
    for_each_non_verbatim(tex, |chunk| {
        if !needs
            && (has_cmd_token(chunk, "\\square")
                || has_cmd_token(chunk, "\\blacksquare")
                || has_cmd_token(chunk, "\\checkmark"))
        {
            needs = true;
        }
    });
    if !needs {
        return;
    }
    let Some(doc_idx) = find_uncommented_marker(tex, "\\begin{document}", 0) else {
        return;
    };
    let pre = &tex[..doc_idx];
    let loaded = pre_loaded_packages(pre);
    if loaded.contains("amssymb") || loaded.contains("unicode-math") {
        return;
    }
    tex.insert_str(doc_idx, "\\usepackage{amssymb}\n");
}

/// Advance past a balanced `{...}` group (starting at `{`), returning the byte index right after `}`.
fn skip_braced_group(s: &str, start: usize) -> Option<usize> {
    if !s.get(start..)?.starts_with('{') {
        return None;
    }
    let mut depth = 0i32;
    let mut escaped = false;
    for (rel, ch) in s[start..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + rel + ch.len_utf8());
                }
            }
            _ => {}
        }
    }
    None
}

/// Advance past an optional `[...]` argument (starting at `[`), returning the byte index right after `]`.
fn skip_bracket_group(s: &str, start: usize) -> Option<usize> {
    if !s.get(start..)?.starts_with('[') {
        return None;
    }
    let mut depth = 0i32;
    let mut brace_depth = 0i32;
    let mut escaped = false;
    for (rel, ch) in s[start..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '{' => brace_depth += 1,
            '}' if brace_depth > 0 => brace_depth -= 1,
            '[' if brace_depth == 0 => depth += 1,
            ']' if brace_depth == 0 => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + rel + ch.len_utf8());
                }
            }
            _ => {}
        }
    }
    None
}

/// Skip whitespace, returning the next byte index.
fn skip_ws(s: &str, mut i: usize) -> usize {
    while let Some(ch) = s[i..].chars().next() {
        if ch == ' ' || ch == '\t' {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    i
}

/// Skip a raw inline span starting at `\` if it is `\verb`, `\lstinline`, `\mintinline`, `\url`,
/// `\href`'s URL arg, `\includegraphics`, `\detokenize`, `\texttt`, `\label`, `\ref`-family, or `\cite`-family.
/// Returns `(end_byte_idx, check_pdflatex_safety)`.
fn match_protected_command(s: &str, start: usize) -> Option<(usize, bool)> {
    let rest = s.get(start..)?;
    if !rest.starts_with('\\') {
        return None;
    }
    let mut name_end = 1;
    for ch in rest[1..].chars() {
        if ch.is_ascii_alphabetic() {
            name_end += ch.len_utf8();
        } else {
            break;
        }
    }
    if name_end == 1 {
        return None;
    }
    let cmd = &rest[1..name_end];
    let mut pos = start + name_end;
    if s[pos..].starts_with('*') {
        pos += 1;
    }
    match cmd {
        "verb" => {
            let delim = s[pos..].chars().next()?;
            if delim == '\n' || delim == '\r' {
                return None;
            }
            let after_open = pos + delim.len_utf8();
            let rel_close = s[after_open..].find(delim)?;
            let end = after_open + rel_close + delim.len_utf8();
            Some((end, true))
        }
        "lstinline" | "mintinline" => {
            pos = skip_ws(s, pos);
            while let Some(next) = skip_bracket_group(s, pos) {
                pos = skip_ws(s, next);
            }
            if cmd == "mintinline" {
                pos = skip_braced_group(s, pos)?;
                pos = skip_ws(s, pos);
            }
            if s[pos..].starts_with('{') {
                Some((skip_braced_group(s, pos)?, true))
            } else {
                let delim = s[pos..].chars().next()?;
                if delim == '\n' || delim == '\r' {
                    return None;
                }
                let after_open = pos + delim.len_utf8();
                let rel_close = s[after_open..].find(delim)?;
                Some((after_open + rel_close + delim.len_utf8(), true))
            }
        }
        "href" => {
            // Protect only the URL (first brace arg); display text (second arg) may still be converted.
            pos = skip_ws(s, pos);
            while let Some(next) = skip_bracket_group(s, pos) {
                pos = skip_ws(s, next);
            }
            Some((skip_braced_group(s, pos)?, false))
        }
        "url" | "includegraphics" | "detokenize" | "label" | "ref" | "eqref" | "pageref" | "autoref" | "cref" | "Cref"
        | "cpageref" | "Cpageref" | "nameref" | "vref" | "Vref" | "cite" | "citep" | "citet" | "autocite" | "parencite"
        | "textcite" | "footcite" | "fullcite" | "nocite" => {
            pos = skip_ws(s, pos);
            while let Some(next) = skip_bracket_group(s, pos) {
                pos = skip_ws(s, next);
            }
            Some((skip_braced_group(s, pos)?, false))
        }
        "texttt" => {
            pos = skip_ws(s, pos);
            Some((skip_braced_group(s, pos)?, true))
        }
        _ => None,
    }
}

fn replace_unicode_char(ch: char) -> Option<&'static str> {
    match ch {
        '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}' => Some(""),
        '\u{2009}' | '\u{202F}' | '\u{2006}' | '\u{2005}' | '\u{200A}' => Some("\\,"),
        '\u{2000}'..='\u{2008}' | '\u{205F}' | '\u{3000}' => Some(" "),
        '\u{2212}' => Some("\\ensuremath{-}"),
        '\u{25FB}' | '\u{25A1}' | '\u{2610}' | '\u{25FD}' => Some("\\ensuremath{\\square}"),
        '\u{25A0}' | '\u{25FC}' | '\u{220E}' => Some("\\ensuremath{\\blacksquare}"),
        '\u{2713}' | '\u{2714}' | '\u{2611}' => Some("\\ensuremath{\\checkmark}"),
        '\u{2717}' | '\u{2718}' => Some("\\ensuremath{\\times}"),
        '\u{2192}' => Some("\\ensuremath{\\rightarrow}"),
        '\u{2190}' => Some("\\ensuremath{\\leftarrow}"),
        '\u{2194}' => Some("\\ensuremath{\\leftrightarrow}"),
        '\u{21D2}' => Some("\\ensuremath{\\Rightarrow}"),
        '\u{21D4}' => Some("\\ensuremath{\\Leftrightarrow}"),
        '\u{2264}' => Some("\\ensuremath{\\leq}"),
        '\u{2265}' => Some("\\ensuremath{\\geq}"),
        '\u{2260}' => Some("\\ensuremath{\\neq}"),
        '\u{2248}' => Some("\\ensuremath{\\approx}"),
        '\u{221E}' => Some("\\ensuremath{\\infty}"),
        '\u{2032}' => Some("\\ensuremath{'}"),
        '\u{2033}' => Some("\\ensuremath{''}"),
        '\u{223C}' => Some("\\ensuremath{\\sim}"),
        '\u{2605}' | '\u{22C6}' => Some("\\ensuremath{\\star}"),
        '\u{2026}' => Some("\\ldots{}"),
        'α' => Some("\\ensuremath{\\alpha}"),
        'β' => Some("\\ensuremath{\\beta}"),
        'γ' => Some("\\ensuremath{\\gamma}"),
        'δ' => Some("\\ensuremath{\\delta}"),
        'ε' => Some("\\ensuremath{\\varepsilon}"),
        'θ' => Some("\\ensuremath{\\theta}"),
        'λ' => Some("\\ensuremath{\\lambda}"),
        'μ' => Some("\\ensuremath{\\mu}"),
        'π' => Some("\\ensuremath{\\pi}"),
        'σ' => Some("\\ensuremath{\\sigma}"),
        'τ' => Some("\\ensuremath{\\tau}"),
        'φ' => Some("\\ensuremath{\\varphi}"),
        'ω' => Some("\\ensuremath{\\omega}"),
        'Δ' => Some("\\ensuremath{\\Delta}"),
        'Σ' => Some("\\ensuremath{\\Sigma}"),
        'Ω' => Some("\\ensuremath{\\Omega}"),
        _ => None,
    }
}

/// Make Word text safe for pdfLaTeX: common symbols become LaTeX commands (`\ensuremath`, so they also
/// work inside math), Unicode spaces become normal or thin spaces, zero-width characters are dropped.
/// Verbatim environments, comments, inline verbatim, URLs, paths, keys, and `\texttt` are left intact.
/// Returns the new text and whether characters remain that need XeLaTeX (e.g. Cyrillic, rare symbols).
pub fn fix_unicode_for_latex(tex: &str) -> (String, bool) {
    let mut out = String::with_capacity(tex.len());
    let mut needs_unicode = false;
    let mut verbatim: Option<String> = None;
    for line in tex.split_inclusive('\n') {
        if let Some(env) = &verbatim {
            out.push_str(line);
            if env != "comment" && line.chars().any(|c| !pdflatex_safe(c)) {
                needs_unicode = true;
            }
            if line.contains(&format!("\\end{{{env}}}")) {
                verbatim = None;
            }
            continue;
        }
        let code = strip_comment(line);
        if let Some(env) = VERBATIM_ENVS.iter().find(|e| code.contains(&format!("\\begin{{{e}}}"))) {
            out.push_str(line);
            if *env != "comment" && line.chars().any(|c| !pdflatex_safe(c)) {
                needs_unicode = true;
            }
            if !code.contains(&format!("\\end{{{env}}}")) {
                verbatim = Some((*env).to_string());
            }
            continue;
        }
        // Process up to an unescaped `%` comment, copying any trailing comment untouched.
        let mut i = 0;
        let len = line.len();
        while i < len {
            let ch = line[i..].chars().next().unwrap();
            if ch == '%' {
                out.push_str(&line[i..]);
                break;
            }
            if ch == '\\' {
                if let Some((end, check_safety)) = match_protected_command(line, i) {
                    let seg = &line[i..end];
                    out.push_str(seg);
                    if check_safety && seg.chars().any(|c| !pdflatex_safe(c)) {
                        needs_unicode = true;
                    }
                    i = end;
                    continue;
                }
                // Copy escaped character (e.g. `\%`) intact so `\%` does not start a comment.
                out.push('\\');
                i += 1;
                if i < len {
                    let next = line[i..].chars().next().unwrap();
                    if let Some(r) = replace_unicode_char(next) {
                        out.push_str(r);
                    } else {
                        out.push(next);
                        if !pdflatex_safe(next) {
                            needs_unicode = true;
                        }
                    }
                    i += next.len_utf8();
                }
                continue;
            }
            match replace_unicode_char(ch) {
                Some(r) => out.push_str(r),
                None => {
                    out.push(ch);
                    if !pdflatex_safe(ch) {
                        needs_unicode = true;
                    }
                }
            }
            i += ch.len_utf8();
        }
    }
    (out, needs_unicode)
}

/// Characters pdfLaTeX handles with the usual T1 + utf8 setup.
fn pdflatex_safe(ch: char) -> bool {
    let c = ch as u32;
    c < 0x80
        || (0xA0..=0x17F).contains(&c)
        || matches!(ch, '‘' | '’' | '‚' | '“' | '”' | '„' | '–' | '—' | '•' | '†' | '‡' | '‰' | '€' | '™' | '‹' | '›')
}

fn pandoc_import(pandoc: &Path, docx: &Path, dir: &Path) -> anyhow::Result<(String, ConvertReport)> {
    let docx_str = docx.to_string_lossy().to_string();
    let flags = vec![
        "--from=docx".to_string(),
        "--to=latex".into(),
        "--standalone".into(),
        "--wrap=none".into(),
        "--extract-media=.".into(),
        "--output=main.tex".into(),
    ];
    let mut args = flags.clone();
    args.push("--".into());
    args.push(docx_str.clone());
    let mut warnings = run_pandoc(pandoc, &args, dir)?;
    let mut tex = std::fs::read_to_string(dir.join("main.tex"))?;
    let mut engine = "pdflatex".to_string();
    if vt_docx::needs_xelatex(&tex) {
        let (main_font, font_opts) = cjk_font(&tex);
        let mut cjk_args = flags;
        cjk_args.push("--variable".into());
        cjk_args.push(format!("CJKmainfont={main_font}"));
        cjk_args.push("--variable".into());
        cjk_args.push(format!("CJKoptions={font_opts}"));
        cjk_args.push("--".into());
        cjk_args.push(docx_str);
        warnings = run_pandoc(pandoc, &cjk_args, dir)?;
        tex = std::fs::read_to_string(dir.join("main.tex"))?;
        engine = "xelatex".into();
    }
    let (fixed, img_warnings) = replace_unsupported_images(&tex);
    let (mut fixed, needs_unicode) = fix_unicode_for_latex(&fixed);
    ensure_amssymb_if_needed(&mut fixed);
    if needs_unicode {
        // Pandoc's template works with either engine; XeLaTeX copes with the remaining characters.
        engine = "xelatex".into();
    }
    if fixed != tex {
        crate::util::write_atomic(&dir.join("main.tex"), fixed.as_bytes())?;
    }
    warnings.extend(img_warnings);
    let converter = pandoc_version(pandoc).unwrap_or_else(|| "Pandoc".into());
    Ok((engine, ConvertReport { converter, warnings }))
}

static INCLUDEGRAPHICS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\\includegraphics\s*(\[[^\]]*\])?\s*\{([^}]*)\}").unwrap());

/// Word documents can contain EMF/WMF/SVG/TIFF images that LaTeX cannot include: replace them with a
/// visible placeholder so the document still compiles.
fn replace_unsupported_images(tex: &str) -> (String, Vec<String>) {
    let mut warnings = Vec::new();
    let out = map_non_verbatim(tex, |chunk| {
        INCLUDEGRAPHICS
            .replace_all(chunk, |c: &regex::Captures| {
                let path = c[2].trim().to_string();
                let ext = Path::new(&path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                if matches!(ext.as_str(), "emf" | "wmf" | "svg" | "tif" | "tiff" | "wdp" | "jxr" | "emz" | "wmz") {
                    warnings.push(format!(
                        "Image {path} is in {} format, which LaTeX cannot include. A placeholder was inserted; convert the image to PNG or PDF and replace it.",
                        ext.to_uppercase()
                    ));
                    format!("\\fbox{{\\parbox{{0.8\\linewidth}}{{\\centering Image \\texttt{{\\detokenize{{{path}}}}} ({}) needs converting to PNG or PDF.}}}}", ext.to_uppercase())
                } else {
                    c[0].to_string()
                }
            })
            .into_owned()
    });
    (out, warnings)
}

/// Import a Word document into an existing project as a new `.tex` file holding only the body
/// (to be `\input` from the main document). Images go to `<stem>-media/`. Returns the new file and
/// the report; the warnings list packages the main preamble is missing.
pub fn import_docx_into(
    docx: &Path,
    project: &Path,
    main_file: &str,
    choice: Converter,
    pandoc: Option<&Path>,
) -> anyhow::Result<(String, ConvertReport)> {
    let stem: String = docx
        .file_stem()
        .map(|s| s.to_string_lossy().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect())
        .unwrap_or_else(|| "imported".into());
    let stem = if stem.trim_matches('-').is_empty() { "imported".to_string() } else { stem };
    let tmp = temp_dir("import");
    let res = (|| -> anyhow::Result<(String, ConvertReport)> {
        let (_engine, mut report) = import_docx(docx, &tmp, choice, pandoc)?;
        let full = std::fs::read_to_string(tmp.join("main.tex"))?;
        // Pick a free file name and media folder.
        let mut name = format!("{stem}.tex");
        let mut media = format!("{stem}-media");
        let mut n = 2;
        while project.join(&name).exists() || project.join(&media).exists() {
            name = format!("{stem}-{n}.tex");
            media = format!("{stem}-{n}-media");
            n += 1;
        }
        // Move images, then point \includegraphics at them relative to the main file's folder.
        let main_abs = crate::util::resolve_in(project, main_file)?;
        let main_dir = main_abs.parent().unwrap_or(project).to_path_buf();
        let prefix = relative_prefix(&main_dir, project);
        let mut body = document_body(&full);
        for sub in ["media", "figures"] {
            let src = tmp.join(sub);
            if src.is_dir() {
                crate::project::copy_tree(&src, &project.join(&media).join(sub), &[])?;
                let repl = format!("{{{prefix}{media}/{sub}/");
                body = map_non_verbatim(&body, |chunk| {
                    chunk
                        .replace(&format!("{{./{sub}/"), &repl)
                        .replace(&format!("{{{sub}/"), &repl)
                });
            }
        }
        let header = "% Imported from a Word document by VellTeX. Include it from your main file with \\input{...}.\n\
\\providecommand{\\tightlist}{\\setlength{\\itemsep}{0pt}\\setlength{\\parskip}{0pt}}\n\
\\providecommand{\\pandocbounded}[1]{\\resizebox{\\ifdim\\width>\\linewidth\\linewidth\\else\\width\\fi}{!}{#1}}\n\n";
        crate::util::write_atomic(&project.join(&name), format!("{header}{}\n", body.trim()).as_bytes())?;
        let main_text = read_tex_file(&main_abs).unwrap_or_default();
        let missing = missing_packages(&body, &main_text);
        if !missing.is_empty() {
            report.warnings.insert(
                0,
                format!("Add to the preamble of {main_file}: \\usepackage{{{}}}", missing.join(",")),
            );
        }
        report.warnings.insert(0, format!("Add \\input{{{prefix}{}}} where the text should appear.", name.trim_end_matches(".tex")));
        Ok((name, report))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

fn relative_prefix(from_dir: &Path, project: &Path) -> String {
    let depth = from_dir.strip_prefix(project).map(|r| r.components().count()).unwrap_or(0);
    "../".repeat(depth)
}

fn document_body(full: &str) -> String {
    let start = find_uncommented_marker(full, "\\begin{document}", 0)
        .map(|i| i + "\\begin{document}".len())
        .unwrap_or(0);
    let end = find_uncommented_marker(full, "\\end{document}", start).unwrap_or(full.len());
    let body = if start <= end { &full[start..end] } else { full };
    // A title block belongs to the main document, not to an \input-ed part.
    body.replace("\\maketitle", "")
}

fn pre_loaded_packages(pre: &str) -> HashSet<String> {
    static PKG_RE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"\\(?:usepackage|RequirePackage)\s*(?:\[[^\]]*\])?\s*\{([^}]*)\}").unwrap());
    let mut loaded = HashSet::new();
    for line in pre.lines() {
        let code = strip_comment(line);
        for c in PKG_RE.captures_iter(code) {
            for p in c[1].split(',').map(|p| p.trim()).filter(|p| !p.is_empty()) {
                loaded.insert(p.to_string());
            }
        }
    }
    loaded
}

/// Packages an imported body needs that the main file's preamble does not load.
fn missing_packages(body: &str, main_text: &str) -> Vec<String> {
    let needs: &[(&str, &str)] = &[
        ("\\begin{longtable}", "longtable"),
        ("\\toprule", "booktabs"),
        (">{", "array"),
        ("\\real{", "calc"),
        ("\\includegraphics", "graphicx"),
        ("\\href", "hyperref"),
        ("\\url{", "hyperref"),
        ("\\sout{", "ulem"),
        ("\\uline{", "ulem"),
        ("\\begin{align", "amsmath"),
        ("\\text{", "amsmath"),
        ("\\mathbb{", "amssymb"),
        ("\\square", "amssymb"),
        ("\\blacksquare", "amssymb"),
        ("\\checkmark", "amssymb"),
        ("\\textcolor", "xcolor"),
        ("\\multirow", "multirow"),
        ("\\begin{CJK", "CJKutf8"),
    ];
    let pre_end = find_uncommented_marker(main_text, "\\begin{document}", 0).unwrap_or(main_text.len());
    let pre = &main_text[..pre_end];
    let mut loaded = pre_loaded_packages(pre);
    // Packages that load (or stand in for) others.
    for (pkg, implies) in [("bookmark", "hyperref"), ("mathtools", "amsmath"), ("color", "xcolor"), ("unicode-math", "amssymb")] {
        if loaded.contains(pkg) {
            loaded.insert(implies.to_string());
        }
    }
    let has_amsfonts = loaded.contains("amsfonts");
    let class_has_graphics = pre.contains("{beamer}");
    let mut out: Vec<String> = Vec::new();
    for (pat, pkg) in needs {
        if body.contains(pat) && !loaded.contains(*pkg) && !out.iter().any(|p| p == pkg) {
            if *pkg == "graphicx" && class_has_graphics {
                continue;
            }
            // `amsfonts` provides `\mathbb` (but NOT `\checkmark` / `\square` / `\blacksquare`).
            if *pat == "\\mathbb{" && has_amsfonts {
                continue;
            }
            out.push(pkg.to_string());
        }
    }
    out
}

// ------------------------------------------------------------------------------------ export

/// Export the project to `out` (.docx). `build_dir` holds the last compile's `.aux` files.
pub fn export_docx(
    root: &Path,
    main_file: &str,
    build_dir: &Path,
    out: &Path,
    choice: Converter,
    pandoc: Option<&Path>,
    distro: Option<&TexDistro>,
) -> anyhow::Result<ConvertReport> {
    let main_abs = crate::util::resolve_in(root, main_file)?;
    let tex_cwd = main_abs.parent().unwrap_or(root).to_path_buf();
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    let flat = flatten_file(&main_abs, &tex_cwd, root, 0, &mut seen, &mut warnings)?;
    let labels = read_aux_labels_for(build_dir, Some(main_file));
    let flat = if labels.is_empty() {
        let mut has_ref = false;
        for_each_non_verbatim(&flat, |c| {
            if !has_ref && REF_CMD.is_match(c) {
                has_ref = true;
            }
        });
        if has_ref {
            warnings.push("References (\\ref, \\cref…) could not be numbered: compile the project once before exporting.".into());
        }
        flat
    } else {
        resolve_refs(&flat, &labels)
    };
    let tmp = temp_dir("export");
    let mut missing = HashSet::new();
    let res = (|| -> anyhow::Result<ConvertReport> {
        let flat = prepare_images(&flat, &tex_cwd, root, &tmp, distro, &mut warnings, &mut missing);
        let bibs = find_bib_files(&flat, &tex_cwd, root);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut report = match choose(choice, pandoc)? {
            None => builtin_export(&flat, &tmp, &tex_cwd, root, &bibs, out, Vec::new())?,
            Some(p) => match pandoc_export(&p, &flat, &tmp, &tex_cwd, root, &bibs, out) {
                Ok(r) => r,
                Err(e) if choice == Converter::Auto => {
                    builtin_export(&flat, &tmp, &tex_cwd, root, &bibs, out, vec![format!("{e:#}. The built-in converter was used instead.")])?
                }
                Err(e) => return Err(e),
            },
        };
        let mut all = std::mem::take(&mut warnings);
        // Pandoc repeats "Could not fetch resource X" for figures already reported as missing.
        report.warnings.retain(|w| !missing.iter().any(|m| w.starts_with("Could not fetch resource") && w.contains(m.as_str())));
        all.append(&mut report.warnings);
        report.warnings = dedup(all);
        Ok(report)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res.map_err(|e| {
        let msg = format!("{e:#}");
        if msg.contains("os error 32") || msg.to_lowercase().contains("permission denied") || msg.contains("being used by another process") {
            anyhow::anyhow!("{} is open in another program (Word?). Close it and export again.", out.display())
        } else {
            e
        }
    })
}

fn dedup(v: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    v.into_iter().filter(|w| seen.insert(w.clone())).collect()
}

fn builtin_export(
    flat: &str,
    tmp: &Path,
    tex_cwd: &Path,
    root: &Path,
    bibs: &[PathBuf],
    out: &Path,
    mut warnings: Vec<String>,
) -> anyhow::Result<ConvertReport> {
    let mut resource_dirs = vec![tmp.to_path_buf(), tex_cwd.to_path_buf()];
    if tex_cwd != root {
        resource_dirs.push(root.to_path_buf());
    }
    let input = vt_docx::ExportInput {
        latex: flat.to_string(),
        resource_dirs,
        bib_files: bibs.to_vec(),
    };
    let r = vt_docx::latex_to_docx(&input, out)?;
    warnings.extend(r.warnings);
    Ok(ConvertReport { converter: "VellTeX's built-in converter".into(), warnings })
}

fn pandoc_export(pandoc: &Path, flat: &str, tmp: &Path, tex_cwd: &Path, root: &Path, bibs: &[PathBuf], out: &Path) -> anyhow::Result<ConvertReport> {
    std::fs::write(tmp.join("document.tex"), flat)?;
    let mut res_dirs = vec![tmp.to_path_buf(), tex_cwd.to_path_buf()];
    if tex_cwd != root {
        res_dirs.push(root.to_path_buf());
    }
    let resource_path = std::env::join_paths(&res_dirs)
        .map(|os| os.to_string_lossy().to_string())
        .unwrap_or_else(|_| {
            let sep = if cfg!(windows) { ";" } else { ":" };
            res_dirs.iter().map(|d| d.to_string_lossy().to_string()).collect::<Vec<_>>().join(sep)
        });
    let mut args = vec![
        "--from=latex".to_string(),
        "--to=docx".into(),
        format!("--output={}", out.display()),
        format!("--resource-path={resource_path}"),
    ];
    if !bibs.is_empty() {
        args.push("--citeproc".into());
        for b in bibs {
            args.push(format!("--bibliography={}", b.display()));
        }
        // Pandoc's only built-in style is Chicago author-date; match numeric LaTeX documents.
        if citations_are_numeric(flat) {
            let csl = tmp.join("numeric.csl");
            std::fs::write(&csl, NUMERIC_CSL)?;
            args.push(format!("--csl={}", csl.display()));
        }
    }
    let mut has_numbered_sec = false;
    let mut has_toc = false;
    for_each_non_verbatim(flat, |chunk| {
        if !has_numbered_sec && NUMBERED_SECTION.is_match(chunk) {
            has_numbered_sec = true;
        }
        if !has_toc && has_cmd_token(chunk, "\\tableofcontents") {
            has_toc = true;
        }
    });
    if has_numbered_sec {
        args.push("--number-sections".into());
    }
    if has_toc {
        args.push("--toc".into());
    }
    args.push("--".into());
    args.push("document.tex".into());
    let warnings = run_pandoc(pandoc, &args, tmp)?;
    let converter = pandoc_version(pandoc).unwrap_or_else(|| "Pandoc".into());
    Ok(ConvertReport { converter, warnings })
}

const NUMERIC_CSL: &str = include_str!("docx_numeric.csl");

/// Does the document cite with numbers ([1]) rather than author-year? biblatex's default style and
/// classic BibTeX styles are numeric; natbib without `numbers` and author-year styles are not.
fn citations_are_numeric(tex: &str) -> bool {
    let pre_end = find_uncommented_marker(tex, "\\begin{document}", 0).unwrap_or(tex.len());
    let pre = &tex[..pre_end];
    static BIBLATEX: Lazy<Regex> = Lazy::new(|| Regex::new(r"\\usepackage\s*\[([^\]]*)\]\s*\{biblatex\}").unwrap());
    static NATBIB: Lazy<Regex> = Lazy::new(|| Regex::new(r"\\usepackage\s*(?:\[([^\]]*)\])?\s*\{natbib\}").unwrap());
    static BST: Lazy<Regex> = Lazy::new(|| Regex::new(r"\\bibliographystyle\s*\{([^}]*)\}").unwrap());
    let author_year = |s: &str| {
        let s = s.to_lowercase();
        ["authoryear", "authortitle", "apa", "chicago", "mla", "verbose", "harv", "nat", "apalike", "agsm", "aer", "dcu", "kluwer"]
            .iter()
            .any(|k| s.contains(k))
    };
    if let Some(c) = BIBLATEX.captures(pre) {
        let opts = &c[1];
        return !opts.split(',').any(|o| {
            let o = o.trim();
            (o.starts_with("style=") || o.starts_with("citestyle=")) && author_year(o)
        });
    }
    if let Some(b) = BST.captures(tex) {
        if author_year(&b[1]) {
            return NATBIB.captures(pre).and_then(|c| c.get(1)).map(|o| o.as_str().contains("numbers")).unwrap_or(false);
        }
        return true;
    }
    if let Some(c) = NATBIB.captures(pre) {
        return c.get(1).map(|o| o.as_str().contains("numbers")).unwrap_or(false);
    }
    true
}

static NUMBERED_SECTION: Lazy<Regex> = Lazy::new(|| Regex::new(r"\\(chapter|section)\s*(\[[^\]]*\])?\s*\{").unwrap());

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(kind: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("velltex-docx-{kind}-{}-{}-{seq}", std::process::id(), crate::util::now_ms()));
    let _ = std::fs::create_dir_all(&d);
    d
}

// ---- verbatim/comment-aware splitting & safe path helpers

/// Apply `f` only to non-verbatim, non-comment code segments (leaving verbatim/comment environments,
/// inline `\verb`, and `%` comments untouched).
fn map_non_verbatim<F>(tex: &str, mut f: F) -> String
where
    F: FnMut(&str) -> String,
{
    let mut out = String::with_capacity(tex.len());
    let mut verbatim: Option<String> = None;
    for line in tex.split_inclusive('\n') {
        if let Some(env) = &verbatim {
            out.push_str(line);
            if line.contains(&format!("\\end{{{env}}}")) {
                verbatim = None;
            }
            continue;
        }
        let code = strip_comment(line);
        if let Some(env) = VERBATIM_ENVS.iter().find(|e| code.contains(&format!("\\begin{{{e}}}"))) {
            out.push_str(line);
            if !code.contains(&format!("\\end{{{env}}}")) {
                verbatim = Some((*env).to_string());
            }
            continue;
        }
        // Split out any trailing `%` comment and inline `\verb` spans on this line.
        let (active, comment) = split_code_and_comment(line);
        let mut cursor = 0;
        let mut seg_start = 0;
        while cursor < active.len() {
            if active.as_bytes()[cursor] == b'\\' {
                if let Some((end, _)) = match_inline_verb(active, cursor) {
                    if cursor > seg_start {
                        out.push_str(&f(&active[seg_start..cursor]));
                    }
                    out.push_str(&active[cursor..end]);
                    cursor = end;
                    seg_start = end;
                    continue;
                }
                cursor += 1;
                if cursor < active.len() {
                    let ch = active[cursor..].chars().next().unwrap();
                    cursor += ch.len_utf8();
                }
                continue;
            }
            let ch = active[cursor..].chars().next().unwrap();
            cursor += ch.len_utf8();
        }
        if seg_start < active.len() {
            out.push_str(&f(&active[seg_start..]));
        }
        out.push_str(comment);
    }
    out
}

fn for_each_non_verbatim<F>(tex: &str, mut f: F)
where
    F: FnMut(&str),
{
    let mut verbatim: Option<String> = None;
    for line in tex.split_inclusive('\n') {
        if let Some(env) = &verbatim {
            if line.contains(&format!("\\end{{{env}}}")) {
                verbatim = None;
            }
            continue;
        }
        let code = strip_comment(line);
        if let Some(env) = VERBATIM_ENVS.iter().find(|e| code.contains(&format!("\\begin{{{e}}}"))) {
            if !code.contains(&format!("\\end{{{env}}}")) {
                verbatim = Some((*env).to_string());
            }
            continue;
        }
        let (active, _) = split_code_and_comment(line);
        let mut cursor = 0;
        let mut seg_start = 0;
        while cursor < active.len() {
            if active.as_bytes()[cursor] == b'\\' {
                if let Some((end, _)) = match_inline_verb(active, cursor) {
                    if cursor > seg_start {
                        f(&active[seg_start..cursor]);
                    }
                    cursor = end;
                    seg_start = end;
                    continue;
                }
                cursor += 1;
                if cursor < active.len() {
                    let ch = active[cursor..].chars().next().unwrap();
                    cursor += ch.len_utf8();
                }
                continue;
            }
            let ch = active[cursor..].chars().next().unwrap();
            cursor += ch.len_utf8();
        }
        if seg_start < active.len() {
            f(&active[seg_start..]);
        }
    }
}

/// Split a single line into `(active_code_before_percent, comment_from_percent_onwards)`.
fn split_code_and_comment(line: &str) -> (&str, &str) {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'%' => return (&line[..i], &line[i..]),
            _ => i += 1,
        }
    }
    (line, "")
}

/// Match inline `\verb<d>...<d>`, `\verb*<d>...<d>`, `\lstinline`, or `\mintinline`.
fn match_inline_verb(s: &str, start: usize) -> Option<(usize, bool)> {
    let rest = s.get(start..)?;
    if !rest.starts_with('\\') {
        return None;
    }
    let mut name_end = 1;
    for ch in rest[1..].chars() {
        if ch.is_ascii_alphabetic() {
            name_end += ch.len_utf8();
        } else {
            break;
        }
    }
    let cmd = &rest[1..name_end];
    if matches!(cmd, "verb" | "lstinline" | "mintinline") {
        match_protected_command(s, start)
    } else {
        None
    }
}

fn lexical_normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                // Only pop a normal segment; never pop prefix or root.
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(c.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve a relative file reference against `base`, ensuring the result stays strictly inside `root`
/// (rejecting absolute paths, Windows drive/UNC prefixes, `..` escapes, and symlinks leaving `root`).
fn resolve_existing_within(root: &Path, base: &Path, raw: &str) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with("\\\\") || raw.starts_with("//") || raw.chars().any(|c| c.is_control()) {
        return None;
    }
    let rp = Path::new(raw);
    if rp.is_absolute() || rp.components().any(|c| matches!(c, Component::Prefix(_) | Component::RootDir)) {
        return None;
    }
    let norm = lexical_normalize(&base.join(rp));
    if norm.is_file() && crate::util::is_within_dir(root, &norm, false) {
        Some(norm)
    } else {
        None
    }
}

/// Resolve a relative directory reference (e.g. from `\graphicspath`) against `base`, staying within `root`.
fn resolve_dir_within(root: &Path, base: &Path, raw: &str) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with("\\\\") || raw.starts_with("//") || raw.chars().any(|c| c.is_control()) {
        return None;
    }
    let rp = Path::new(raw);
    if rp.is_absolute() || rp.components().any(|c| matches!(c, Component::Prefix(_) | Component::RootDir)) {
        return None;
    }
    let norm = lexical_normalize(&base.join(rp));
    if crate::util::is_within_dir(root, &norm, true) {
        Some(norm)
    } else {
        None
    }
}

/// Read a TeX file with UTF-8 BOM stripping and Latin-1 fallback (matching `project::read_text`).
fn read_tex_file(path: &Path) -> anyhow::Result<String> {
    let bytes = std::fs::read(path)?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    Ok(match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    })
}

// ---- flattening

/// `\import{dir}{file}` / `\subimport{dir}{file}` (groups 1-3) or `\input{file}`-like commands (groups 4-5).
static INCLUDE_CMD: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\\(?:(import|subimport)\s*\{([^{}]*)\}\s*\{([^{}]*)\}|(input|include|subfile|includeonly)\s*\{([^{}]*)\})").unwrap()
});
static PAGE_OPT: Lazy<Regex> = Lazy::new(|| Regex::new(r"page\s*=\s*(\d+)").unwrap());

/// Strip a comment from a line of TeX, keeping the `%` (it still swallows the line end).
fn strip_comment(line: &str) -> &str {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'%' => return &line[..=i],
            _ => i += 1,
        }
    }
    line
}

const VERBATIM_ENVS: &[&str] = &["verbatim", "verbatim*", "Verbatim", "lstlisting", "minted", "comment", "BVerbatim", "LVerbatim"];

/// Expand `\input`, `\include`, `\subfile`, `\import`, `\subimport` recursively (cycle-safe) and drop
/// comments (outside verbatim environments). Paths resolve like TeX does: relative to the main
/// file's folder (`tex_cwd`); `\subimport` relative to the including file.
fn flatten_file(
    file: &Path,
    tex_cwd: &Path,
    root: &Path,
    depth: usize,
    seen: &mut HashSet<PathBuf>,
    warnings: &mut Vec<String>,
) -> anyhow::Result<String> {
    let key = PathBuf::from(crate::util::normalize_for_compare(file));
    if depth > 24 || !seen.insert(key.clone()) {
        warnings.push(format!("Skipped a repeated or too deeply nested \\input of {}", file.display()));
        return Ok(String::new());
    }
    let text = read_tex_file(file)?;
    let here = file.parent().unwrap_or(tex_cwd).to_path_buf();
    let is_subfile = text.contains("{subfiles}") && depth > 0;
    let text = if is_subfile { document_body(&text) } else { text };
    let mut out = String::with_capacity(text.len());
    let mut verbatim: Option<String> = None;
    for line in text.lines() {
        if let Some(env) = &verbatim {
            out.push_str(line);
            out.push('\n');
            if line.contains(&format!("\\end{{{env}}}")) {
                verbatim = None;
            }
            continue;
        }
        let code = strip_comment(line);
        if let Some(env) = VERBATIM_ENVS.iter().find(|e| code.contains(&format!("\\begin{{{e}}}"))) {
            if !code.contains(&format!("\\end{{{env}}}")) {
                verbatim = Some(env.to_string());
            }
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let mut last = 0;
        for c in INCLUDE_CMD.captures_iter(code) {
            let m = c.get(0).unwrap();
            out.push_str(&code[last..m.start()]);
            last = m.end();
            let (cmd, target, fallback) = if let Some(imp) = c.get(1) {
                let dir = c[2].trim();
                let file = c[3].trim();
                let base = if imp.as_str() == "subimport" { here.join(dir) } else { tex_cwd.join(dir) };
                ("import", lexical_normalize(&base.join(file)), None)
            } else {
                let a = c[5].trim();
                (
                    c.get(4).map(|m| m.as_str()).unwrap_or(""),
                    lexical_normalize(&tex_cwd.join(a)),
                    Some(lexical_normalize(&here.join(a))),
                )
            };
            if cmd == "includeonly" {
                continue;
            }
            let resolved = resolve_tex(&target).or_else(|| fallback.as_deref().and_then(resolve_tex));
            match resolved {
                Some(p) if crate::util::is_within_dir(root, &p, false) => {
                    let inner = flatten_file(&p, tex_cwd, root, depth + 1, seen, warnings)?;
                    out.push_str(&inner);
                    if cmd == "include" {
                        out.push_str("\n\\clearpage\n");
                    }
                }
                // Not a project file (e.g. \input{glyphtounicode} from TeX Live): not document content.
                _ => {}
            }
        }
        out.push_str(&code[last..]);
        out.push('\n');
    }
    seen.remove(&key);
    Ok(out)
}

fn resolve_tex(p: &Path) -> Option<PathBuf> {
    if p.is_file() {
        return Some(p.to_path_buf());
    }
    let with = PathBuf::from(format!("{}.tex", p.display()));
    with.is_file().then_some(with)
}

// ---- cross-references from .aux

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Label {
    pub number: String,
    pub page: String,
    pub title: String,
    pub kind: String,
}

fn parse_aux_file(
    path: &Path,
    build_dir: &Path,
    visited: &mut HashSet<String>,
    labels: &mut HashMap<String, Label>,
    kinds: &mut HashMap<String, String>,
) {
    let key = crate::util::normalize_for_compare(path);
    if !visited.insert(key) {
        return;
    }
    let Ok(text) = read_tex_file(path) else { return };
    let here = path.parent().unwrap_or(build_dir);
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("\\@input{") {
            if let Some((sub, _)) = split_group(rest) {
                if let Some(sub_path) = resolve_existing_within(build_dir, build_dir, sub)
                    .or_else(|| resolve_existing_within(build_dir, here, sub))
                {
                    parse_aux_file(&sub_path, build_dir, visited, labels, kinds);
                }
            }
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("\\newlabel{") else { continue };
        let Some((key, rest)) = split_group(rest) else { continue };
        let Some(body) = rest.trim_start().strip_prefix('{') else { continue };
        let Some((inner, _)) = split_group(body) else { continue };
        let groups = brace_groups(inner);
        if let Some(base) = key.strip_suffix("@cref") {
            // cleveref: {[figure][1][]1}{...} — the counter name is the first bracket.
            if let Some(t) = groups.first().and_then(|g| g.strip_prefix('[')).and_then(|g| g.split(']').next()) {
                kinds.insert(base.to_string(), t.to_string());
            }
            continue;
        }
        let clean = |s: Option<&String>| s.map(|x| clean_aux_text(x)).unwrap_or_default();
        let anchor = clean(groups.get(3));
        let kind = anchor.split('.').next().unwrap_or("").to_string();
        labels.insert(key.to_string(), Label { number: clean(groups.first()), page: clean(groups.get(1)), title: clean(groups.get(2)), kind });
    }
}

/// Parse `\newlabel` lines from the `.aux` tree of `main_file` (or every `.aux` in `build_dir` when
/// `main_file` is `None`). Following only `{stem}.aux` + `\@input{...}` avoids mixing stale labels
/// from previously compiled main files.
pub fn read_aux_labels_for(build_dir: &Path, main_file: Option<&str>) -> HashMap<String, Label> {
    let mut labels: HashMap<String, Label> = HashMap::new();
    let mut kinds: HashMap<String, String> = HashMap::new();
    let mut visited: HashSet<String> = HashSet::new();
    if let Some(mf) = main_file {
        if let Some(stem) = Path::new(mf).file_stem().and_then(|s| s.to_str()) {
            let main_aux = build_dir.join(format!("{stem}.aux"));
            if main_aux.is_file() {
                parse_aux_file(&main_aux, build_dir, &mut visited, &mut labels, &mut kinds);
            }
        }
    } else {
        for e in walkdir::WalkDir::new(build_dir).max_depth(6).into_iter().filter_entry(|e| e.file_name() != "_view").flatten() {
            if e.path().extension().and_then(|x| x.to_str()) == Some("aux") {
                parse_aux_file(e.path(), build_dir, &mut visited, &mut labels, &mut kinds);
            }
        }
    }
    for (k, t) in kinds {
        if let Some(l) = labels.get_mut(&k) {
            l.kind = t;
        }
    }
    labels
}

/// Parse `\newlabel` lines from every `.aux` file of the last compile.
pub fn read_aux_labels(build_dir: &Path) -> HashMap<String, Label> {
    read_aux_labels_for(build_dir, None)
}

/// Split `key}rest` at the unescaped brace that closes the current group.
fn split_group(s: &str) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    let mut escaped = false;
    for (i, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' if depth == 0 => return Some((&s[..i], &s[i + 1..])),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Top-level `{...}` groups of a string.
fn brace_groups(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s.trim_start();
    while let Some(r) = rest.strip_prefix('{') {
        let Some((g, after)) = split_group(r) else { break };
        out.push(g.to_string());
        rest = after.trim_start();
    }
    out
}

/// Clean `.aux` label text: remove TeX housekeeping commands and unwrap bare grouping braces `{...}`
/// while preserving braces that belong to macro arguments (such as `\emph{Foo}`).
fn clean_aux_text(s: &str) -> String {
    let s = s.replace("\\relax", "").replace("\\ignorespaces", "").replace("\\protect", "");
    let mut out = String::with_capacity(s.len());
    // Stack of `keep_braces` flags for each open `{`.
    let mut stack: Vec<bool> = Vec::new();
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut idx = 0;
    let mut after_macro = false;
    while idx < chars.len() {
        let (byte_i, ch) = chars[idx];
        if ch == '\\' {
            out.push('\\');
            idx += 1;
            if idx < chars.len() {
                let (_, next) = chars[idx];
                if next.is_ascii_alphabetic() {
                    while idx < chars.len() && chars[idx].1.is_ascii_alphabetic() {
                        out.push(chars[idx].1);
                        idx += 1;
                    }
                    after_macro = true;
                } else {
                    out.push(next);
                    idx += 1;
                    after_macro = false;
                }
            }
            continue;
        }
        match ch {
            '[' if after_macro => {
                // Keep optional argument on macro and stay in macro-argument mode for following `{...}`.
                if let Some(end) = skip_bracket_group(&s, byte_i) {
                    out.push_str(&s[byte_i..end]);
                    while idx < chars.len() && chars[idx].0 < end {
                        idx += 1;
                    }
                    continue;
                }
                out.push('[');
                after_macro = false;
            }
            '{' => {
                let keep = after_macro;
                stack.push(keep);
                if keep {
                    out.push('{');
                }
                after_macro = false;
            }
            '}' => {
                let keep = stack.pop().unwrap_or(false);
                if keep {
                    out.push('}');
                }
                // Consecutive braced arguments (e.g. \textcolor{red}{text}) remain macro arguments.
                after_macro = keep;
            }
            c if c.is_whitespace() => {
                out.push(c);
                // Whitespace after a control word doesn't cancel its braced argument.
            }
            _ => {
                out.push(ch);
                after_macro = false;
            }
        }
        idx += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

static REF_CMD: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\\(ref|eqref|pageref|autoref|cref|Cref|cpageref|Cpageref|nameref|vref|Vref)\*?\s*\{([^{}]*)\}").unwrap());

fn kind_names(kind: &str) -> (&'static str, &'static str) {
    // (cleveref \cref abbreviation, full name)
    match kind {
        "figure" | "subfigure" => ("fig.", "Figure"),
        "table" | "subtable" => ("tab.", "Table"),
        "chapter" => ("chapter", "Chapter"),
        "section" | "subsection" | "subsubsection" | "paragraph" | "subparagraph" => ("sec.", "Section"),
        "equation" | "AMS" | "align" => ("eq.", "Equation"),
        "appendix" => ("appendix", "Appendix"),
        "theorem" => ("theorem", "Theorem"),
        "lemma" => ("lemma", "Lemma"),
        "definition" => ("definition", "Definition"),
        "proposition" => ("proposition", "Proposition"),
        "corollary" => ("corollary", "Corollary"),
        "listing" | "lstlisting" => ("listing", "Listing"),
        "algorithm" => ("algorithm", "Algorithm"),
        "Item" | "item" | "enumi" => ("item", "Item"),
        _ => ("", ""),
    }
}

/// Replace cross-reference commands with the numbers TeX assigned (from `.aux`), skipping verbatim
/// and comment environments.
pub fn resolve_refs(text: &str, labels: &HashMap<String, Label>) -> String {
    map_non_verbatim(text, |chunk| {
        REF_CMD
            .replace_all(chunk, |c: &regex::Captures| {
                let cmd = &c[1];
                let keys: Vec<&str> = c[2].split(',').map(|k| k.trim()).filter(|k| !k.is_empty()).collect();
                if keys.is_empty() || keys.iter().any(|k| !labels.contains_key(*k)) {
                    return c[0].to_string();
                }
                let parts: Vec<String> = keys
                    .iter()
                    .map(|k| {
                        let l = &labels[*k];
                        let eq = matches!(l.kind.as_str(), "equation" | "AMS" | "align");
                        let num = if eq && cmd != "ref" && cmd != "vref" { format!("({})", l.number) } else { l.number.clone() };
                        let (abbr, full) = kind_names(&l.kind);
                        match cmd {
                            "ref" | "vref" => l.number.clone(),
                            "eqref" => format!("({})", l.number),
                            "pageref" | "cpageref" | "Cpageref" => l.page.clone(),
                            "nameref" => if l.title.is_empty() { l.number.clone() } else { l.title.clone() },
                            "autoref" if !full.is_empty() => format!("{full}~{}", l.number),
                            "cref" if !abbr.is_empty() => format!("{abbr}~{num}"),
                            "Cref" | "Vref" if !full.is_empty() => format!("{full}~{num}"),
                            _ => num,
                        }
                    })
                    .collect();
                match parts.len() {
                    1 => parts[0].clone(),
                    2 => format!("{} and {}", parts[0], parts[1]),
                    n => format!("{} and {}", parts[..n - 1].join(", "), parts[n - 1]),
                }
            })
            .into_owned()
    })
}

// ---- figures

static GRAPHICSPATH: Lazy<Regex> = Lazy::new(|| Regex::new(r"\\graphicspath\s*\{((?:\s*\{[^{}]*\})*)\s*\}").unwrap());

/// Resolve every `\includegraphics` (outside verbatim/comment blocks) to a safe path inside
/// `[tmp, tex_cwd, root]`: project raster images as relative paths, PDF/EPS rasterized to PNG in
/// `tmp`, and TeX Live `kpsewhich` raster images copied into `tmp`.
fn prepare_images(
    tex: &str,
    tex_cwd: &Path,
    root: &Path,
    tmp: &Path,
    distro: Option<&TexDistro>,
    warnings: &mut Vec<String>,
    missing: &mut HashSet<String>,
) -> String {
    let mut dirs = vec![tex_cwd.to_path_buf()];
    for_each_non_verbatim(tex, |chunk| {
        for c in GRAPHICSPATH.captures_iter(chunk) {
            for g in brace_groups(&c[1]) {
                if let Some(d) = resolve_dir_within(root, tex_cwd, g.trim()) {
                    if !dirs.contains(&d) {
                        dirs.push(d);
                    }
                }
            }
        }
    });
    let rungs = find_ghostscript(distro);
    let mut cache: HashMap<String, String> = HashMap::new();
    let mut n = 0usize;
    map_non_verbatim(tex, |chunk| {
        INCLUDEGRAPHICS
            .replace_all(chunk, |c: &regex::Captures| {
                let opts = c.get(1).map(|m| m.as_str()).unwrap_or("");
                let raw = c[2].trim().trim_matches('"').to_string();
                let page = PAGE_OPT.captures(opts).map(|m| m[1].to_string()).unwrap_or_else(|| "1".into());
                let ckey = format!("{raw}#{page}");
                if let Some(done) = cache.get(&ckey) {
                    return format!("\\includegraphics{opts}{{{done}}}");
                }
                // Project files first (strictly inside `root`), then TeX Live's own images (e.g. mwe's example-image-a).
                let (found, from_kpse) = if let Some(p) = find_graphic(&raw, &dirs, root) {
                    (p, false)
                } else if let Some(p) = distro.and_then(|d| kpse_graphic(d, &raw)) {
                    (p, true)
                } else {
                    warnings.push(format!("Figure file not found: {raw}"));
                    missing.insert(raw.clone());
                    return c[0].to_string();
                };
                let ext = found.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                let rel_ref = if matches!(ext.as_str(), "pdf" | "eps" | "ps") {
                    n += 1;
                    let fname = format!("figure-{n}.png");
                    let out = tmp.join(&fname);
                    match rungs.as_deref().map(|gs| rasterize(gs, &found, &out, &page, ext != "pdf")) {
                        Some(Ok(())) => fname,
                        Some(Err(e)) => {
                            warnings.push(format!("Could not convert {raw} to an image for Word: {e:#}"));
                            return c[0].to_string();
                        }
                        None => {
                            warnings.push(format!("{raw} is a PDF/EPS figure and {} to convert it for Word.", GS_MISSING));
                            return c[0].to_string();
                        }
                    }
                } else if from_kpse {
                    // Copy TeX Live's bundled raster image into `tmp` so converters only read inside resource_dirs.
                    n += 1;
                    let fname = format!("figure-{n}.{ext}");
                    let out = tmp.join(&fname);
                    if std::fs::copy(&found, &out).is_ok() {
                        fname
                    } else {
                        warnings.push(format!("Could not copy TeX Live figure {raw}."));
                        return c[0].to_string();
                    }
                } else if crate::util::is_within_dir(tex_cwd, &found, false) {
                    crate::util::rel_path(tex_cwd, &found)
                } else if crate::util::is_within_dir(root, &found, false) {
                    crate::util::rel_path(root, &found)
                } else {
                    warnings.push(format!("Figure file is outside the project folder: {raw}"));
                    return c[0].to_string();
                };
                cache.insert(ckey, rel_ref.clone());
                format!("\\includegraphics{opts}{{{rel_ref}}}")
            })
            .into_owned()
    })
}

fn find_graphic(raw: &str, dirs: &[PathBuf], root: &Path) -> Option<PathBuf> {
    let has_ext = Path::new(raw).extension().map(|e| {
        let e = e.to_string_lossy().to_lowercase();
        matches!(e.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "pdf" | "eps" | "ps")
    }) == Some(true);
    for d in dirs {
        if has_ext {
            if let Some(p) = resolve_existing_within(root, d, raw) {
                return Some(p);
            }
            continue;
        }
        // Word needs raster images: prefer PNG/JPEG over PDF when both exist.
        for ext in ["png", "jpg", "jpeg", "gif", "bmp", "pdf", "eps"] {
            let cand = format!("{raw}.{ext}");
            if let Some(p) = resolve_existing_within(root, d, &cand) {
                return Some(p);
            }
        }
    }
    None
}

/// Why no figure conversion is possible, completing "… and {GS_MISSING} to convert it".
#[cfg(windows)]
const GS_MISSING: &str = "no TeX Live Ghostscript was found";
#[cfg(target_os = "macos")]
const GS_MISSING: &str = "Ghostscript (`gs`) was not found; install it with `brew install ghostscript` (MacTeX also includes it)";
#[cfg(all(unix, not(target_os = "macos")))]
const GS_MISSING: &str = "Ghostscript (`gs`) was not found; install it with your package manager (e.g. `sudo apt install ghostscript`)";
#[cfg(not(any(windows, unix)))]
const GS_MISSING: &str = "Ghostscript (`gs`) was not found";

/// Ghostscript for rasterizing PDF/EPS figures. Windows: TeX Live's `rungs.exe` (TeX Live ships
/// Ghostscript only on Windows). macOS/Linux: `gs` next to the TeX binaries, then Homebrew/MacPorts,
/// `/usr/local/bin` (MacTeX's Ghostscript package), `/usr/bin`, PATH.
fn find_ghostscript(distro: Option<&TexDistro>) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(d) = distro {
            for name in ["rungs.exe", "mgs.exe"] {
                let p = d.bin_dir.join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        ["gswin64c", "gswin32c", "gs"].into_iter().find_map(crate::util::which)
    }
    #[cfg(not(windows))]
    {
        let mut cands: Vec<PathBuf> = distro.map(|d| d.bin_dir.join("gs")).into_iter().collect();
        for d in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin", "/usr/bin"] {
            cands.push(Path::new(d).join("gs"));
        }
        cands.into_iter().find(|p| crate::util::is_executable(p)).or_else(|| crate::util::which("gs"))
    }
}

/// Look a graphics file up in the TeX distribution (kpsewhich), preferring raster formats.
fn kpse_graphic(d: &TexDistro, raw: &str) -> Option<PathBuf> {
    let kpse = d.bin_dir.join(crate::util::exe_name("kpsewhich"));
    let raw = raw.trim();
    if !kpse.is_file()
        || raw.is_empty()
        || raw.starts_with('-')
        || raw.contains("..")
        || raw.starts_with('/')
        || raw.starts_with('\\')
        || Path::new(raw).is_absolute()
        || raw.chars().any(|c| c.is_control())
    {
        return None;
    }
    let names: Vec<String> = if Path::new(raw).extension().is_some() {
        vec![raw.to_string()]
    } else {
        ["png", "jpg", "jpeg", "pdf", "eps"].iter().map(|e| format!("{raw}.{e}")).collect()
    };
    let args: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let (_, out, _) = run_capture_timeout(&kpse, &args, None, None, Duration::from_secs(15)).ok()?;
    out.lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .map(PathBuf::from)
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "pdf" | "eps" | "ps"))
                    .unwrap_or(false)
        })
}

fn rasterize(rungs: &Path, input: &Path, out: &Path, page: &str, eps: bool) -> anyhow::Result<()> {
    let mut in_str = crate::util::strip_win_verbatim(&input.to_string_lossy());
    if in_str.starts_with('-') {
        in_str = format!("./{in_str}");
    }
    let mut args = vec![
        "-q".to_string(),
        "-dSAFER".into(),
        "-dBATCH".into(),
        "-dNOPAUSE".into(),
        "-sDEVICE=png16m".into(),
        "-r200".into(),
        "-dTextAlphaBits=4".into(),
        "-dGraphicsAlphaBits=4".into(),
        format!("-dFirstPage={page}"),
        format!("-dLastPage={page}"),
    ];
    args.push(if eps { "-dEPSCrop".into() } else { "-dUseCropBox".into() });
    args.push(format!("-sOutputFile={}", out.display()));
    args.push("-f".into());
    args.push(in_str);
    let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let (code, _o, err) = run_capture_timeout(rungs, &a, input.parent(), None, Duration::from_secs(60))?;
    if code != 0 || !out.is_file() {
        anyhow::bail!("Ghostscript exit code {code}: {}", err.lines().last().unwrap_or("").trim());
    }
    Ok(())
}

// ---- bibliography

static BIB_CMD: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\\(?:bibliography|addbibresource|addglobalbib)\s*(?:\[[^\]]*\])?\s*\{([^{}]*)\}").unwrap());

fn find_bib_files(tex: &str, tex_cwd: &Path, root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for_each_non_verbatim(tex, |chunk| {
        for c in BIB_CMD.captures_iter(chunk) {
            for name in c[1].split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
                let name = if name.to_lowercase().ends_with(".bib") { name.to_string() } else { format!("{name}.bib") };
                for base in [tex_cwd, root] {
                    if let Some(p) = resolve_existing_within(root, base, &name) {
                        if !out.contains(&p) {
                            out.push(p);
                        }
                        break;
                    }
                }
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = temp_dir(&format!("test-{name}"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn flatten_expands_inputs_and_strips_comments() {
        let root = tmp("flatten");
        std::fs::create_dir_all(root.join("chapters")).unwrap();
        std::fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\n\\input{glyphtounicode}\n\\begin{document}\n\\input{chapters/one} % note\n\\include{chapters/two}\n100\\% sure % gone\n\\begin{verbatim}\n% kept\n\\input{chapters/one}\n\\end{verbatim}\n\\end{document}\n",
        )
        .unwrap();
        // Write chapter one with Latin-1 (non-UTF-8) byte 0xE9 ('é') to verify Latin-1 fallback.
        std::fs::write(root.join("chapters/one.tex"), b"One text caf\xe9. % secret\n").unwrap();
        std::fs::write(root.join("chapters/two.tex"), "\\section{Two}\\label{sec:two}\n\\input{chapters/one}\n").unwrap();
        let mut w = Vec::new();
        let flat = flatten_file(&root.join("main.tex"), &root, &root, 0, &mut HashSet::new(), &mut w).unwrap();
        assert!(!flat.contains("glyphtounicode"));
        assert_eq!(flat.matches("One text café.").count(), 2);
        assert!(!flat.contains("secret") && !flat.contains("note") && !flat.contains("gone"));
        assert!(flat.contains("100\\% sure %"));
        assert!(flat.contains("% kept\n\\input{chapters/one}"), "verbatim must be untouched: {flat}");
        assert!(flat.contains("\\section{Two}"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn aux_labels_and_refs() {
        let b = tmp("aux");
        std::fs::write(
            b.join("main.aux"),
            "\\relax\n\\@input{ch1.aux}\n\\newlabel{sec:intro}{{1}{1}{Introduction to \\emph{LaTeX} \\{v1\\}}{section.1}{}}\n\\newlabel{fig:plot}{{2.1}{3}{A plot}{figure.caption.4}{}}\n\\newlabel{fig:plot@cref}{{[figure][1][2]2.1}{[1][3][]3}}\n\\newlabel{eq:e}{{\\relax 3}{4}{}{equation.0.3}{}}\n\\newlabel{plain}{{7}{9}}\n",
        )
        .unwrap();
        std::fs::write(b.join("ch1.aux"), "\\newlabel{sec:ch1}{{2}{5}{Chapter One}{section.2}{}}\n").unwrap();
        std::fs::write(b.join("stale_other.aux"), "\\newlabel{sec:intro}{{99}{99}{Wrong}{section.99}{}}\n").unwrap();

        let l = read_aux_labels_for(&b, Some("main.tex"));
        assert_eq!(l["sec:intro"].number, "1");
        assert_eq!(l["sec:intro"].title, "Introduction to \\emph{LaTeX} \\{v1\\}");
        assert_eq!(l["sec:ch1"].number, "2");
        assert_eq!(l["fig:plot"].number, "2.1");
        assert_eq!(l["fig:plot"].kind, "figure");
        assert_eq!(l["eq:e"].number, "3");
        assert_eq!(l["plain"], Label { number: "7".into(), page: "9".into(), title: String::new(), kind: String::new() });

        let src = "See \\ref{sec:intro}, \\autoref{fig:plot}, \\eqref{eq:e}, \\cref{eq:e}, \\Cref{fig:plot,sec:intro}, p.~\\pageref{fig:plot}, \\nameref{sec:intro}, \\ref{missing}.\n\\begin{verbatim}\n\\ref{sec:intro}\n\\end{verbatim}\n";
        let t = resolve_refs(src, &l);
        assert!(t.contains("See 1, Figure~2.1, (3), eq.~(3), Figure~2.1 and Section~1, p.~3, Introduction to \\emph{LaTeX} \\{v1\\}, \\ref{missing}."));
        assert!(t.contains("\\begin{verbatim}\n\\ref{sec:intro}\n\\end{verbatim}"), "verbatim must not have refs rewritten: {t}");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn unicode_is_made_pdflatex_safe_and_preserves_verbatim_and_adds_amssymb() {
        let (t, x) = fix_unicode_for_latex("Proof done ◻. a\u{2006}b, x ≥ 2, α-decay, “quoted” – café\u{200B}.");
        assert_eq!(t, "Proof done \\ensuremath{\\square}. a\\,b, x \\ensuremath{\\geq} 2, \\ensuremath{\\alpha}-decay, “quoted” – café.");
        assert!(!x);
        assert!(fix_unicode_for_latex("Привет").1, "Cyrillic needs XeLaTeX");

        // Verbatim, URLs, paths, and \texttt must not have \ensuremath injected.
        let doc = "\\documentclass{article}\n\\begin{document}\nDone ✓\n\\href{https://example.com/α}{link α}\n\\includegraphics{figs/α.png}\n\\begin{verbatim}\nα → β\n\\end{verbatim}\n\\end{document}\n";
        let (mut fixed, needs_uni) = fix_unicode_for_latex(doc);
        ensure_amssymb_if_needed(&mut fixed);
        assert!(needs_uni, "non-ascii in verbatim should request xelatex");
        assert!(fixed.contains("\\usepackage{amssymb}\n\\begin{document}"), "amssymb must be added: {fixed}");
        assert!(fixed.contains("Done \\ensuremath{\\checkmark}"));
        assert!(fixed.contains("\\href{https://example.com/α}{link \\ensuremath{\\alpha}}"));
        assert!(fixed.contains("\\includegraphics{figs/α.png}"));
        assert!(fixed.contains("\\begin{verbatim}\nα → β\n\\end{verbatim}"));
    }

    #[test]
    fn unsupported_images_get_placeholders() {
        let (t, w) = replace_unsupported_images("\\pandocbounded{\\includegraphics[keepaspectratio]{media/image_1.emf}} and \\includegraphics{media/ok.png}\n\\begin{verbatim}\n\\includegraphics{media/skip.emf}\n\\end{verbatim}");
        assert!(t.contains("\\detokenize{media/image_1.emf}"));
        assert!(t.contains("\\includegraphics{media/ok.png}"));
        assert!(t.contains("\\begin{verbatim}\n\\includegraphics{media/skip.emf}\n\\end{verbatim}"));
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn path_traversal_and_verbatim_blocked_in_images_and_bibs() {
        let outer = tmp("sec");
        let root = outer.join("proj");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(outer.join("secret.bib"), "@article{s, title={Secret}}").unwrap();
        std::fs::write(outer.join("secret.png"), b"PNG").unwrap();
        std::fs::write(root.join("ok.png"), b"PNG").unwrap();
        std::fs::write(root.join("refs.bib"), "@article{a, title={T}}").unwrap();

        let tex = format!(
            "\\bibliography{{../secret,refs}}\n\\begin{{comment}}\n\\bibliography{{refs}}\n\\includegraphics{{ok.png}}\n\\end{{comment}}\n\\includegraphics{{../secret.png}}\n\\includegraphics{{{}}}\n\\includegraphics{{ok.png}}\n\\begin{{verbatim}}\n\\includegraphics{{ok.png}}\n\\end{{verbatim}}\n",
            outer.join("secret.png").to_string_lossy().replace('\\', "/")
        );
        let bibs = find_bib_files(&tex, &root, &root);
        assert_eq!(bibs, vec![root.join("refs.bib")]);

        let mut warnings = Vec::new();
        let mut missing = HashSet::new();
        let export_tmp = tmp("sec-out");
        let out = prepare_images(&tex, &root, &root, &export_tmp, None, &mut warnings, &mut missing);
        assert!(missing.contains("../secret.png"));
        assert!(warnings.len() >= 2, "traversal and absolute image outside root must be rejected: {warnings:?}");
        assert!(out.contains("\\includegraphics{ok.png}"));
        assert!(out.contains("\\begin{verbatim}\n\\includegraphics{ok.png}\n\\end{verbatim}"));

        // Commented \begin{document} must be ignored by document_body.
        let full = "% \\begin{document}\n\\documentclass{article}\n\\begin{document}\nHello body\n\\end{document}\n";
        assert_eq!(document_body(full).trim(), "Hello body");

        let _ = std::fs::remove_dir_all(&outer);
        let _ = std::fs::remove_dir_all(&export_tmp);
    }

    #[test]
    fn packages_and_bib_detection() {
        let main = "\\documentclass{article}\n\\usepackage{graphicx,booktabs}\n\\begin{document}\\end{document}";
        let body = "\\begin{longtable}[]{@{}ll@{}}\\toprule a & b \\\\ \\end{longtable}\\includegraphics{x}\\href{u}{t}";
        assert_eq!(missing_packages(body, main), vec!["longtable".to_string(), "hyperref".to_string()]);
        let pandoc_main = "\\documentclass{article}\n\\usepackage{longtable,booktabs,array,graphicx}\n\\usepackage{bookmark}\n\\begin{document}";
        assert!(missing_packages(body, pandoc_main).is_empty(), "bookmark loads hyperref");
        let root = tmp("bib");
        std::fs::write(root.join("refs.bib"), "@article{a, title={T}}").unwrap();
        let found = find_bib_files("\\bibliography{refs,missing}\\addbibresource[label=x]{refs.bib}", &root, &root);
        assert_eq!(found, vec![root.join("refs.bib")]);
        assert_eq!(relative_prefix(&root.join("src"), &root), "../");
        assert!(citations_are_numeric("\\usepackage[style=numeric-comp,backend=biber]{biblatex}"));
        assert!(!citations_are_numeric("\\usepackage[style=authoryear]{biblatex}"));
        assert!(citations_are_numeric("\\bibliographystyle{IEEEtran}"));
        assert!(!citations_are_numeric("\\usepackage{natbib}\n\\bibliographystyle{plainnat}"));
        assert!(citations_are_numeric("\\usepackage[numbers]{natbib}\n\\bibliographystyle{plainnat}"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
