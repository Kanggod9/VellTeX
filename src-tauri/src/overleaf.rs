//! Overleaf interoperability: zip import/export and an "Overleaf compatibility" checker.
//!
//! Overleaf projects are plain file trees compiled with TeX Live + latexmk on Linux, so the main
//! portability risks are: case-sensitive file names, absolute paths, system fonts that only exist on
//! Windows or macOS, engine selection (set in Overleaf's menu, not in files), and Overleaf's size limits.

use crate::util::rel_path;
use serde::Serialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_ZIP_FILE_BYTES: u64 = 100 * 1024 * 1024;
const MAX_ZIP_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

struct CleanupOnErr(Option<PathBuf>);
impl CleanupOnErr {
    fn disarm(&mut self) {
        self.0 = None;
    }
}
impl Drop for CleanupOnErr {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Strip a TeX comment (`%...`), respecting backslash escapes (`\%` is literal, `\\%` starts a comment).
pub(crate) fn strip_tex_comment(line: &str) -> &str {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] == b'%' {
            return &line[..i];
        }
        i += 1;
    }
    line
}

/// Import an Overleaf (or any) project zip into `projects_root`. Returns the new project folder.
pub fn import_zip(zip_path: &Path, projects_root: &Path, name: Option<&str>) -> anyhow::Result<PathBuf> {
    let f = std::fs::File::open(zip_path)?;
    let mut zip = zip::ZipArchive::new(f)?;
    // If every real entry lives under one top-level folder (ignoring macOS metadata), strip it.
    let mut tops = std::collections::HashSet::new();
    let mut top_is_dir = false;
    for i in 0..zip.len() {
        let e = zip.by_index(i)?;
        if let Some(p) = e.enclosed_name() {
            let Some(first) = p.components().next() else { continue };
            let first_s = first.as_os_str().to_string_lossy();
            if first_s == "__MACOSX" || first_s == ".DS_Store" {
                continue;
            }
            if p.components().count() > 1 || e.is_dir() {
                top_is_dir = true;
            }
            tops.insert(first_s.into_owned());
        }
    }
    let strip_top = if tops.len() == 1 && top_is_dir {
        tops.into_iter().next()
    } else {
        None
    };
    let default_name = strip_top.clone().unwrap_or_else(|| {
        zip_path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Imported project".into())
    });
    std::fs::create_dir_all(projects_root)?;
    let dst = crate::project::unique_dir(projects_root, name.unwrap_or(&default_name));
    std::fs::create_dir_all(&dst)?;
    let mut cleanup = CleanupOnErr(Some(dst.clone()));
    let mut total_extracted: u64 = 0;
    for i in 0..zip.len() {
        let mut e = zip.by_index(i)?;
        // enclosed_name() rejects zip-slip paths (../, absolute)
        let Some(rel) = e.enclosed_name() else { continue };
        let rel_raw = rel.to_string_lossy();
        if rel_raw.starts_with("__MACOSX") || rel_raw.ends_with(".DS_Store") {
            continue;
        }
        let rel = match &strip_top {
            Some(t) => match rel.strip_prefix(t) {
                Ok(r) => r.to_path_buf(),
                Err(_) => continue,
            },
            None => rel,
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let rel_s = rel.to_string_lossy();
        if rel_s.starts_with("__MACOSX") || rel_s.ends_with(".DS_Store") {
            continue;
        }
        let out = dst.join(&rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p)?;
            }
            let mut out_file = std::fs::File::create(&out)?;
            let copied = std::io::copy(&mut (&mut e).take(MAX_ZIP_FILE_BYTES + 1), &mut out_file)?;
            if copied > MAX_ZIP_FILE_BYTES {
                anyhow::bail!("Zip entry `{}` exceeds {} MB limit", rel_s, MAX_ZIP_FILE_BYTES / (1024 * 1024));
            }
            total_extracted = total_extracted.saturating_add(copied);
            if total_extracted > MAX_ZIP_TOTAL_BYTES {
                anyhow::bail!("Zip archive exceeds {} MB uncompressed limit", MAX_ZIP_TOTAL_BYTES / (1024 * 1024));
            }
        }
    }
    let mut meta = crate::project::detect_meta(&dst);
    meta.created = crate::util::now_ms();
    meta.name = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    crate::project::write_meta(&dst, &meta)?;
    cleanup.disarm();
    Ok(dst)
}

const EXPORT_SKIP_DIRS: &[&str] = &[".git", ".velltex", "node_modules", "_minted", ".vscode", ".idea"];
const EXPORT_SKIP_EXT: &[&str] = &[
    "aux", "log", "synctex", "synctex.gz", "fls", "fdb_latexmk", "bbl", "blg", "bcf", "run.xml", "toc", "lof", "lot", "out", "nav",
    "snm", "vrb", "xdv", "dvi", "idx", "ind", "ilg", "glo", "gls", "glg", "acn", "acr", "alg", "vt-tmp",
];

/// Export the project as an Overleaf-ready zip (sources only).
pub fn export_zip(root: &Path, dest: &Path, include_pdf: Option<&Path>) -> anyhow::Result<usize> {
    let dest_norm = crate::util::normalize_for_compare(dest);
    let f = std::fs::File::create(dest)?;
    let mut zw = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut n = 0;
    for e in walkdir::WalkDir::new(root).into_iter().filter_entry(|e| {
        e.depth() == 0 || !EXPORT_SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref())
    }) {
        let e = e?;
        if !e.file_type().is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_lowercase();
        if EXPORT_SKIP_EXT.iter().any(|x| name.ends_with(&format!(".{x}"))) || name == "desktop.ini" || name == "thumbs.db" {
            continue;
        }
        if crate::util::normalize_for_compare(e.path()) == dest_norm {
            continue;
        }
        let rel = rel_path(root, e.path());
        zw.start_file(rel, opts)?;
        let mut src = std::fs::File::open(e.path())?;
        std::io::copy(&mut src, &mut zw)?;
        n += 1;
    }
    if let Some(pdf) = include_pdf {
        if pdf.is_file() {
            zw.start_file("output.pdf", opts)?;
            let mut src = std::fs::File::open(pdf)?;
            std::io::copy(&mut src, &mut zw)?;
        }
    }
    zw.finish()?;
    Ok(n)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompatIssue {
    /// "error" (will break on Overleaf) | "warning" (may break) | "info"
    pub severity: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
    pub fix: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompatReport {
    pub issues: Vec<CompatIssue>,
    pub file_count: usize,
    pub total_bytes: u64,
    pub engine: String,
    pub main_file: String,
    pub overleaf_compiler_setting: String,
}

/// System fonts of Windows and macOS that may not exist on Overleaf (TeX Live on Linux), with the
/// OS they come from and portable alternatives.
const NON_OVERLEAF_FONTS: &[(&str, &str, &str)] = &[
    ("Times New Roman", "Windows/macOS", "TeX Gyre Termes (or \\usepackage{newtxtext,newtxmath} with pdfLaTeX)"),
    ("Arial", "Windows/macOS", "TeX Gyre Heros"),
    ("Calibri", "Windows", "Carlito (metric-compatible, available on Overleaf)"),
    ("Cambria", "Windows", "Caladea (metric-compatible)"),
    ("Georgia", "Windows/macOS", "TeX Gyre Bonum or Gelasio"),
    ("Segoe UI", "Windows", "Noto Sans / Source Sans Pro"),
    ("Consolas", "Windows", "Inconsolata / Fira Mono"),
    ("Courier New", "Windows/macOS", "TeX Gyre Cursor"),
    ("SimSun", "Windows", "Fandol fonts (\\documentclass[fontset=fandol]{ctexart})"),
    ("SimHei", "Windows", "Fandol fonts"),
    ("KaiTi", "Windows", "FandolKai"),
    ("Microsoft YaHei", "Windows", "Noto Sans CJK SC"),
    ("MS Mincho", "Windows", "Noto Serif CJK JP / IPAex Mincho"),
    ("Garamond", "Windows", "EB Garamond"),
    ("Palatino Linotype", "Windows", "TeX Gyre Pagella"),
    ("Book Antiqua", "Windows", "TeX Gyre Pagella"),
    ("Verdana", "Windows/macOS", "DejaVu Sans"),
    ("Tahoma", "Windows/macOS", "DejaVu Sans"),
    ("Helvetica", "macOS", "TeX Gyre Heros"),
    ("Helvetica Neue", "macOS", "TeX Gyre Heros"),
    ("Lucida Grande", "macOS", "DejaVu Sans"),
    ("SF Pro", "macOS", "Noto Sans / Source Sans Pro"),
    ("SF Pro Text", "macOS", "Noto Sans / Source Sans Pro"),
    ("SF Pro Display", "macOS", "Noto Sans / Source Sans Pro"),
    ("SF Mono", "macOS", "Fira Mono / Source Code Pro"),
    ("Menlo", "macOS", "DejaVu Sans Mono"),
    ("Monaco", "macOS", "DejaVu Sans Mono / Inconsolata"),
    ("Avenir", "macOS", "TeX Gyre Adventor"),
    ("Avenir Next", "macOS", "TeX Gyre Adventor"),
    ("Futura", "macOS", "TeX Gyre Adventor"),
    ("Hoefler Text", "macOS", "EB Garamond"),
    ("Baskerville", "macOS", "Libre Baskerville / Baskervaldx"),
    ("Palatino", "macOS", "TeX Gyre Pagella"),
    ("Optima", "macOS", "URW Classico"),
    ("Gill Sans", "macOS", "Gillius ADF"),
    ("PingFang SC", "macOS", "Noto Sans CJK SC / FandolHei"),
    ("Songti SC", "macOS", "FandolSong"),
    ("STSong", "macOS", "FandolSong"),
    ("Heiti SC", "macOS", "FandolHei"),
    ("STHeiti", "macOS", "FandolHei"),
    ("Hiragino Sans", "macOS", "Noto Sans CJK JP / IPAex Gothic"),
    ("Hiragino Mincho ProN", "macOS", "Noto Serif CJK JP / IPAex Mincho"),
    ("Apple SD Gothic Neo", "macOS", "Noto Sans CJK KR / UnDotum"),
    ("Apple Color Emoji", "macOS", "the twemojis package"),
];

pub fn check_compat(root: &Path) -> CompatReport {
    let meta = crate::project::read_meta(root);
    let mut issues = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    let mut total: u64 = 0;
    for e in walkdir::WalkDir::new(root).into_iter().filter_entry(|e| {
        e.depth() == 0 || !EXPORT_SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref())
    }).flatten() {
        if e.file_type().is_file() {
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            total += len;
            if len > 50 * 1024 * 1024 {
                issues.push(CompatIssue {
                    severity: "error".into(),
                    file: Some(rel_path(root, e.path())),
                    line: None,
                    message: format!("File is {:.1} MB; Overleaf rejects files larger than 50 MB.", len as f64 / 1048576.0),
                    fix: "Compress or downscale it (e.g. export figures as PDF/JPEG at lower resolution).".into(),
                });
            }
            files.push(e.into_path());
        }
    }
    // Overleaf: max 7 MB of editable (text) material per project, 2 MB per editable file.
    let mut editable: u64 = 0;
    for f in &files {
        if crate::util::is_text_file(f) {
            let len = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
            editable += len;
            if len > 2 * 1024 * 1024 {
                issues.push(CompatIssue {
                    severity: "warning".into(),
                    file: Some(rel_path(root, f)),
                    line: None,
                    message: format!("Text file is {:.1} MB; Overleaf may not let you edit text files larger than 2 MB.", len as f64 / 1048576.0),
                    fix: "Split it (e.g. \\input smaller chapter files) or keep large data in a non-editable format.".into(),
                });
            }
        }
    }
    if editable > 7 * 1024 * 1024 {
        issues.push(CompatIssue {
            severity: "error".into(),
            file: None,
            line: None,
            message: format!("{:.1} MB of editable text; Overleaf allows at most 7 MB per project.", editable as f64 / 1048576.0),
            fix: "Move large data files (CSV, logs) out of the project or compress them.".into(),
        });
    }
    if files.len() > 2000 {
        issues.push(CompatIssue {
            severity: "error".into(),
            file: None,
            line: None,
            message: format!("{} files; Overleaf projects are limited to 2000 files.", files.len()),
            fix: "Remove unused files or merge figure folders.".into(),
        });
    }
    // Case-sensitive lookup table: lowercase rel path -> actual rel path
    let mut actual: HashMap<String, String> = HashMap::new();
    let mut exact: std::collections::HashSet<String> = std::collections::HashSet::new();
    for f in &files {
        let r = rel_path(root, f);
        actual.insert(r.to_lowercase(), r.clone());
        exact.insert(r);
    }
    static REF_RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"\\(input|include|includegraphics|subfile|bibliography|addbibresource|lstinputlisting|includepdf|import|subimport|usepackage|documentclass)\s*(\[[^\]]*\])?\s*\{([^}]+)\}").unwrap()
    });
    static FONT_RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"\\(setmainfont|setsansfont|setmonofont|setCJKmainfont|setCJKsansfont|newfontfamily\\\w+|fontspec)\s*(\[[^\]]*\])?\s*\{([^}]+)\}").unwrap()
    });
    static GRAPHICSPATH_RE: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"\\graphicspath\s*\{((?:\{[^}]*\}\s*)+)\}").unwrap());
    static SHELL_PKG_RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"\\usepackage(?:\s*\[[^\]]*\])?\s*\{[^}]*\b(minted|svg)\b[^}]*\}").unwrap()
    });
    let main_dir_rel = Path::new(&meta.main_file).parent().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    let mut graphics_paths: Vec<String> = vec![String::new()];
    let mut uses_shell_escape = false;
    let mut needs_engine: Option<&str> = None;
    let mut tex_files: Vec<(String, String)> = Vec::new();
    for f in &files {
        let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ext != "tex" && ext != "sty" && ext != "cls" {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        for line in text.lines() {
            let code = strip_tex_comment(line);
            if let Some(c) = GRAPHICSPATH_RE.captures(code) {
                for p in c[1].split('}') {
                    let p = p.trim().trim_start_matches('{').trim();
                    if !p.is_empty() {
                        graphics_paths.push(p.trim_start_matches("./").to_string());
                    }
                }
            }
            if !uses_shell_escape && (SHELL_PKG_RE.is_match(code) || code.contains("\\write18")) {
                uses_shell_escape = true;
            }
            if needs_engine.is_none()
                && (code.contains("{fontspec}")
                    || code.contains("{ctex")
                    || code.contains("{xeCJK}")
                    || code.contains("{unicode-math}"))
            {
                needs_engine = Some("XeLaTeX or LuaLaTeX");
            }
        }
        if ext == "tex" {
            tex_files.push((rel_path(root, f), text));
        }
    }
    // All paths have now been collected. A repeated reference can reuse its
    // lookup, but every occurrence still gets its own diagnostic in source order.
    let main_prefix = if main_dir_rel.is_empty() { String::new() } else { format!("{main_dir_rel}/") };
    let mut mismatches: HashMap<(&str, &str), Option<&str>> = HashMap::new();
    for (frel, text) in &tex_files {
        for (lineno, line) in text.lines().enumerate() {
            if !line.contains('\\') {
                continue;
            }
            let code = strip_tex_comment(line);
            for c in REF_RE.captures_iter(code) {
                let cmd = c.get(1).unwrap().as_str();
                let arg = c.get(3).unwrap().as_str().trim();
                if cmd == "usepackage" || cmd == "documentclass" {
                    continue;
                }
                for item in arg.split(',') {
                    let item = item.trim();
                    if item.is_empty() {
                        continue;
                    }
                    // Check absolute paths BEFORE skipping backslashes, otherwise Windows `C:\...` and `\\server\...` are missed.
                    if item.contains(":/") || item.contains(":\\") || item.starts_with('/') || item.starts_with("\\\\") {
                        issues.push(CompatIssue {
                            severity: "error".into(),
                            file: Some(frel.clone()),
                            line: Some(lineno as u32 + 1),
                            message: format!("Absolute path `{item}` will not exist on Overleaf."),
                            fix: "Copy the file into the project and use a relative path.".into(),
                        });
                        continue;
                    }
                    if item.contains('\\') || item.contains('#') {
                        continue;
                    }
                    // Bound the scratch space even for generated projects with
                    // millions of distinct references. A miss just repeats the lookup.
                    if mismatches.len() >= 2048 {
                        mismatches.clear();
                    }
                    let mismatch = mismatches.entry((cmd, item)).or_insert_with(|| {
                        let exts: &[&str] = match cmd {
                            "includegraphics" => &["", ".pdf", ".png", ".jpg", ".jpeg", ".eps", ".PDF", ".PNG", ".JPG"],
                            "bibliography" => &[".bib", ""],
                            "addbibresource" | "lstinputlisting" | "includepdf" => &[""],
                            _ => &["", ".tex"],
                        };
                        // The first graphics prefix is always the empty string.
                        let prefixes = if cmd == "includegraphics" { &graphics_paths[..] } else { &graphics_paths[..1] };
                        let mut found_ci = None;
                        for pre in prefixes {
                            let mut cand = format!("{main_prefix}{pre}{}", item.trim_start_matches("./")).replace("//", "/");
                            let stem = cand.len();
                            for x in exts {
                                cand.truncate(stem);
                                cand.push_str(x);
                                if exact.contains(&cand) {
                                    return None;
                                }
                                if let Some(a) = actual.get(&cand.to_lowercase()) {
                                    found_ci = Some(a.as_str());
                                }
                            }
                        }
                        found_ci
                    });
                    if let Some(a) = *mismatch {
                        issues.push(CompatIssue {
                            severity: "error".into(),
                            file: Some(frel.clone()),
                            line: Some(lineno as u32 + 1),
                            message: format!("`{item}` only matches `{a}` when ignoring case. Windows and macOS accept this, Overleaf (Linux) does not."),
                            fix: format!("Rename the reference to match the file name exactly: `{a}`."),
                        });
                    }
                }
            }
            for c in FONT_RE.captures_iter(code) {
                let font = c[3].trim();
                if let Some((_, os, alt)) = NON_OVERLEAF_FONTS.iter().find(|(n, _, _)| font.eq_ignore_ascii_case(n)) {
                    issues.push(CompatIssue {
                        severity: "warning".into(),
                        file: Some(frel.clone()),
                        line: Some(lineno as u32 + 1),
                        message: format!("Font `{font}` is a {os} system font that may not exist on Overleaf."),
                        fix: format!("Use {alt}, which is available in TeX Live on both sides."),
                    });
                }
            }
        }
    }
    let engine = meta.engine.clone();
    let setting = match engine.as_str() {
        "xelatex" => "XeLaTeX",
        "lualatex" => "LuaLaTeX",
        "latex" => "LaTeX",
        _ => "pdfLaTeX",
    }
    .to_string();
    if engine == "pdflatex" {
        if let Some(e) = needs_engine {
            issues.push(CompatIssue {
                severity: "warning".into(),
                file: None,
                line: None,
                message: format!("The project uses fontspec/ctex/xeCJK/unicode-math, which need {e}, but the compiler is pdfLaTeX."),
                fix: "Switch the compiler (here and in Overleaf's Menu → Compiler).".into(),
            });
        }
    }
    if engine != "pdflatex" {
        issues.push(CompatIssue {
            severity: "info".into(),
            file: None,
            line: None,
            message: "Overleaf stores the compiler in its project settings, not in files.".to_string(),
            fix: format!("After uploading, set Menu → Compiler → {setting} on Overleaf."),
        });
    }
    if meta.main_file != "main.tex" {
        issues.push(CompatIssue {
            severity: "info".into(),
            file: Some(meta.main_file.clone()),
            line: None,
            message: "The main document is not main.tex.".into(),
            fix: format!("On Overleaf set Menu → Main document → {}.", meta.main_file),
        });
    }
    if uses_shell_escape {
        issues.push(CompatIssue {
            severity: "info".into(),
            file: None,
            line: None,
            message: "The project uses shell-escape features (minted/svg/\\write18).".into(),
            fix: "Overleaf enables shell-escape by default; enable it in VellTeX's compile settings too.".into(),
        });
    }
    CompatReport {
        issues,
        file_count: files.len(),
        total_bytes: total,
        engine,
        main_file: meta.main_file,
        overleaf_compiler_setting: setting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn strip_tex_comment_handles_escapes() {
        assert_eq!(strip_tex_comment(r"100\% real % comment"), r"100\% real ");
        assert_eq!(strip_tex_comment(r"line break \\% comment"), r"line break \\");
        assert_eq!(strip_tex_comment(r"% full comment"), "");
    }

    #[test]
    fn compat_catches_windows_abs_path_and_ignores_commented_svg() {
        let dir = std::env::temp_dir().join(format!("vt_test_compat_{}", crate::util::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("main.tex"),
            "\\documentclass{article}\n% \\usepackage{svg}\n\\begin{document}\n\\includegraphics{C:\\Users\\alice\\fig.png}\n\\end{document}\n",
        )
        .unwrap();
        let rep = check_compat(&dir);
        assert!(
            rep.issues.iter().any(|i| i.severity == "error" && i.message.contains("Absolute path")),
            "{:?}",
            rep.issues
        );
        assert!(
            !rep.issues.iter().any(|i| i.message.contains("shell-escape")),
            "{:?}",
            rep.issues
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repeated_references_keep_line_numbers_extension_rules_and_exact_match_priority() {
        let dir = std::env::temp_dir().join(format!("vt-compat-refs-{}", crate::util::now_ms()));
        std::fs::create_dir_all(dir.join("one")).unwrap();
        std::fs::create_dir_all(dir.join("two")).unwrap();
        std::fs::write(dir.join("one/Logo.pdf"), []).unwrap();
        std::fs::write(dir.join("two/Logo.png"), []).unwrap();
        std::fs::write(dir.join("logo.tex"), "source").unwrap();
        std::fs::write(
            dir.join("main.tex"),
            concat!(
                "\\documentclass{article}\n",
                "\\graphicspath{{one/}{two/}}\n",
                "\\input{logo}\\includegraphics{logo}\n",
                "\\includegraphics{logo}% \\includegraphics{logo}\n",
                "\\includegraphics{./logo}\\includegraphics{logo}\n",
                "\\includegraphics{Logo}\\input{logo}\n",
            ),
        ).unwrap();
        let report = check_compat(&dir);
        let refs: Vec<_> = report.issues.iter().filter(|i| i.severity == "error").collect();
        assert_eq!(refs.iter().filter_map(|i| i.line).collect::<Vec<_>>(), [3, 4, 5, 5]);
        assert!(refs.iter().all(|i| i.message.contains("`two/Logo.png`")));
        // A later exact hit must win over an earlier case-insensitive match.
        std::fs::write(dir.join("two/logo.jpg"), []).unwrap();
        assert!(check_compat(&dir).issues.iter().all(|i| i.severity != "error"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_and_import_zip_preserve_tar_gz_and_strip_macosx() {
        let base = std::env::temp_dir().join(format!("vt_test_zip_{}", crate::util::now_ms()));
        let proj = base.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("main.tex"), "\\documentclass{article}\\begin{document}Hi\\end{document}").unwrap();
        std::fs::write(proj.join("data.tar.gz"), b"tgz").unwrap();
        std::fs::write(proj.join("main.synctex.gz"), b"synctex").unwrap();

        let exported = base.join("out.zip");
        let count = export_zip(&proj, &exported, None).unwrap();
        assert_eq!(count, 2); // main.tex + data.tar.gz (synctex.gz skipped)

        // Build a zip containing __MACOSX + single top-level folder
        let mac_zip = base.join("mac.zip");
        {
            let mut zw = zip::ZipWriter::new(std::fs::File::create(&mac_zip).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("__MACOSX/._paper", opts).unwrap();
            zw.write_all(b"junk").unwrap();
            zw.start_file("paper/main.tex", opts).unwrap();
            zw.write_all(b"\\documentclass{article}\\begin{document}Hello\\end{document}").unwrap();
            zw.finish().unwrap();
        }
        let imported = import_zip(&mac_zip, &base.join("imports"), None).unwrap();
        assert!(imported.join("main.tex").is_file());
        assert!(!imported.join("paper").exists());

        let _ = std::fs::remove_dir_all(&base);
    }
}
