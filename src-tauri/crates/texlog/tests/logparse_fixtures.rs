//! Log parser tests against real TeX Live 2026 logs. The fixture projects (sources + logs) were
//! compiled with `pdflatex -interaction=nonstopmode -file-line-error -synctex=1
//! -output-directory=<tmp>` and max_print_line=10000 (`main.narrow.log`: without
//! -file-line-error and with the default 79-column wrapping), plus bibtex/biber runs.

use vt_texlog::{parse_bibtex_log, parse_latex_log, LogEntry, LogLevel, LogSummary};
use std::path::{Path, PathBuf};

fn fixture(p: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(p)
}

fn read(p: &str) -> String {
    let bytes = std::fs::read(fixture(p)).unwrap_or_else(|e| panic!("read {p}: {e}"));
    String::from_utf8_lossy(&bytes).into_owned()
}

fn parse(project: &str, log: &str) -> LogSummary {
    parse_latex_log(&read(&format!("{project}/{log}")), &fixture(project))
}

fn find<'a>(s: &'a LogSummary, file: &str, line: u32, msg_part: &str) -> &'a LogEntry {
    s.entries
        .iter()
        .find(|e| {
            e.file.as_deref() == Some(file) && e.line == Some(line) && e.message.contains(msg_part)
        })
        .unwrap_or_else(|| panic!("no entry {file}:{line} '{msg_part}' in {:#?}", brief(s)))
}

fn brief(s: &LogSummary) -> Vec<String> {
    s.entries
        .iter()
        .map(|e| format!("{:?} {:?}:{:?} {}", e.level, e.file, e.line, e.message))
        .collect()
}

#[test]
fn errors_first_run_file_line_error() {
    let s = parse("errors", "main.run1.log");
    assert_eq!(s.errors, 14, "{:#?}", brief(&s));
    assert_eq!(s.typesetting, 1);
    assert!(s.rerun_needed && s.undefined_references && s.undefined_citations);
    assert!(s.missing_bbl && s.wants_bibtex && !s.wants_biber && !s.fatal);

    let e = find(&s, "chapters/c1.tex", 2, "Undefined control sequence");
    assert!(e
        .content
        .contains("l.2 Here is an image: \\includegraphics"));
    let h = e.hint.as_ref().expect("hint");
    assert!(h.title.contains("\\includegraphics"), "{h:?}");
    assert!(h.suggestions[0].contains("\\usepackage{graphicx}"));

    let e = find(&s, "chapters/c1.tex", 3, "Undefined control sequence");
    let h = e.hint.as_ref().expect("hint");
    assert!(h.suggestions[0].contains("\\section"), "{h:?}");

    let e = find(&s, "chapters/c1.tex", 4, "Missing $ inserted");
    assert!(e.hint.as_ref().expect("hint").suggestions[0].contains("\\_"));

    let e = find(&s, "chapters/c1.tex", 6, "Unicode character");
    assert_eq!(
        e.message,
        "LaTeX Error: Unicode character − (U+2212) not set up for use with LaTeX."
    );
    assert!(e.hint.as_ref().expect("hint").suggestions[0].contains("$-$"));

    let e = find(
        &s,
        "chapters/c1.tex",
        2,
        "Overfull \\hbox (419.2455pt too wide) in paragraph at lines 2--10",
    );
    assert_eq!(e.level, LogLevel::Typesetting);

    let e = find(&s, "chapters/c1.tex", 13, "Paragraph ended before");
    assert!(e.content.starts_with("Runaway argument?"));
    assert!(e.hint.as_ref().expect("hint").suggestions[0].contains("{start of bold"));

    let e = find(&s, "chapters/c1.tex", 14, "Environment align undefined");
    assert!(e.hint.as_ref().expect("hint").suggestions[0].contains("amsmath"));
    find(
        &s,
        "chapters/c1.tex",
        20,
        "\\begin{itemize} on input line 18 ended by \\end{enumerate}",
    );
    find(&s, "chapters/c1.tex", 8, "Extra alignment tab");

    // warnings in main.tex before and after the chapter files, and in the \include'd file
    let w = find(&s, "main.tex", 8, "Token not allowed in a PDF string");
    assert_eq!(w.package.as_deref(), Some("hyperref"));
    assert!(
        w.message.contains("removing `math shift'"),
        "continuation joined: {}",
        w.message
    );
    find(
        &s,
        "main.tex",
        9,
        "Reference `sec:missing' on page 1 undefined",
    );
    find(&s, "main.tex", 9, "Citation `nokey' on page 1 undefined");
    find(&s, "chapters/c2.tex", 11, "Reference `fig:nonexistent'");
    let rr = s
        .entries
        .iter()
        .find(|e| e.package.as_deref() == Some("rerunfilecheck"))
        .expect("rerunfilecheck");
    assert_eq!(rr.file.as_deref(), Some("main.tex"));

    // every error has a hint; duplicates are collapsed
    assert!(s
        .entries
        .iter()
        .filter(|e| e.level == LogLevel::Error)
        .all(|e| e.hint.is_some()));
    let mut keys: Vec<_> = s
        .entries
        .iter()
        .map(|e| (e.level, e.file.clone(), e.line, e.message.clone()))
        .collect();
    let n = keys.len();
    keys.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
    keys.dedup();
    assert_eq!(keys.len(), n);
}

#[test]
fn wrapped_log_without_file_line_error_matches() {
    let wide = parse("errors", "main.run1.log");
    let narrow = parse("errors", "main.narrow.log");
    let key = |s: &LogSummary| -> Vec<(LogLevel, Option<String>, Option<u32>, String)> {
        s.entries
            .iter()
            .map(|e| (e.level, e.file.clone(), e.line, e.message.clone()))
            .collect()
    };
    assert_eq!(key(&wide), key(&narrow), "narrow:\n{:#?}", brief(&narrow));
    assert_eq!(
        (
            wide.rerun_needed,
            wide.missing_bbl,
            wide.undefined_citations
        ),
        (
            narrow.rerun_needed,
            narrow.missing_bbl,
            narrow.undefined_citations
        )
    );
}

#[test]
fn errors_final_run() {
    let s = parse("errors", "main.final.log");
    assert!(!s.rerun_needed && !s.missing_bbl && !s.fatal);
    assert!(s.undefined_references && s.undefined_citations);
    let w = s
        .entries
        .iter()
        .find(|e| e.message.contains("Label `sec:first' multiply defined"))
        .expect("label");
    assert!(w.hint.as_ref().expect("hint").title.contains("sec:first"));
    assert!(s
        .entries
        .iter()
        .any(|e| e.message == "There were multiply-defined labels."));
}

#[test]
fn missing_package_is_fatal_with_missing_file() {
    let s = parse("missingpkg", "main.log");
    assert!(s.fatal);
    let e = s
        .entries
        .iter()
        .find(|e| e.missing_file.is_some())
        .expect("missing file");
    assert_eq!(e.missing_file.as_deref(), Some("graphix.sty"));
    assert_eq!(e.file.as_deref(), Some("main.tex"));
    let h = e.hint.as_ref().expect("hint");
    assert!(h.suggestions[0].contains("graphicx"), "{h:?}");
    let stop = s
        .entries
        .iter()
        .find(|e| e.message == "Emergency stop.")
        .expect("stop");
    assert_eq!(stop.line, Some(3));
    assert!(stop
        .hint
        .as_ref()
        .expect("hint")
        .title
        .contains("file not found"));
    // the "==> Fatal error occurred" line (with file:line: prefix) is not an extra entry
    assert_eq!(s.errors, 2, "{:#?}", brief(&s));
}

#[test]
fn fontspec_under_pdflatex() {
    let s = parse("fontspec", "main.log");
    assert!(s.fatal);
    let e = &s.entries[0];
    assert_eq!(e.package.as_deref(), Some("fontspec"));
    assert!(e
        .message
        .contains("requires either XeTeX or LuaTeX. You must change your typesetting engine"));
    assert!(e
        .file
        .as_deref()
        .is_some_and(|f| f.ends_with("fontspec/fontspec.sty")));
    let h = e.hint.as_ref().expect("hint");
    assert!(h.title.contains("XeLaTeX"));
    assert!(h.suggestions[0].contains("XeLaTeX or LuaLaTeX"));
}

#[test]
fn control_character_and_missing_begin_document() {
    let s = parse("ctrlchar", "main.log");
    assert!(s.fatal);
    find(&s, "main.tex", 2, "Unicode character ^^H (U+0008)");
    let e = find(&s, "main.tex", 2, "Missing \\begin{document}");
    assert_eq!(
        e.hint.as_ref().expect("hint").title,
        "Missing \\begin{document}"
    );
}

#[test]
fn missing_end_document() {
    let s = parse("noend", "main.log");
    assert!(s.fatal);
    assert_eq!(s.errors, 1);
    let h = s.entries[0].hint.as_ref().expect("hint");
    assert_eq!(h.title, "Missing \\end{document}");
}

#[test]
fn tex_capacity_exceeded() {
    let s = parse("capacity", "main.log");
    assert!(s.fatal);
    let e = find(&s, "main.tex", 4, "TeX capacity exceeded");
    assert!(e.content.contains("\\myloop ->\\myloop"));
    assert!(e
        .hint
        .as_ref()
        .expect("hint")
        .title
        .contains("input stack size"));
}

#[test]
fn no_pages_of_output() {
    let s = parse("nopages", "main.log");
    assert!(s.fatal);
    assert!(s.entries.iter().any(|e| e.message == "No pages of output."));
}

#[test]
fn biblatex_first_run_wants_biber() {
    let s = parse("biblatex", "main.run1.log");
    assert!(s.wants_biber && !s.wants_bibtex && s.missing_bbl && s.undefined_citations && !s.fatal);
    let c = find(
        &s,
        "chapters/intro.tex",
        2,
        "Citation 'missing2020' on page 1 undefined",
    );
    assert!(c.hint.as_ref().expect("hint").title.contains("missing2020"));
    let b = s
        .entries
        .iter()
        .find(|e| e.message.starts_with("Please (re)run Biber"))
        .expect("biber request");
    assert_eq!(b.package.as_deref(), Some("biblatex"));
    assert_eq!(b.hint.as_ref().expect("hint").title, "Biber needs to run");
}

#[test]
fn biblatex_after_biber_with_windows_path_in_bbl() {
    let s = parse("biblatex_ok", "main.log");
    assert!(s.wants_biber && s.rerun_needed && !s.missing_bbl && s.undefined_citations);
    // biblatex relays a biber warning containing C:\Users\... which TeX reads as \Users
    let e = s
        .entries
        .iter()
        .find(|e| e.level == LogLevel::Error)
        .expect("error");
    assert_eq!(e.line, Some(80));
    assert!(e.file.as_deref().is_some_and(|f| f.ends_with("main.bbl")));
    let h = e.hint.as_ref().expect("hint");
    assert!(h.explanation.contains("Windows path"), "{h:?}");
    // the warning text inside the error context must not become separate bogus warnings
    assert_eq!(s.errors, 1, "{:#?}", brief(&s));
    assert!(
        !s.entries.iter().any(|e| e.message.contains("\\ifdef")),
        "{:#?}",
        brief(&s)
    );
    assert!(s.entries.iter().any(|e| e
        .message
        .starts_with("The following entry could not be found")));
}

#[test]
fn bibtex_blg_errors() {
    let root = fixture("errors");
    let v = parse_bibtex_log(&read("errors/main.blg"), &root);
    let syntax = v
        .iter()
        .find(|e| e.message.starts_with("I was expecting"))
        .expect("syntax");
    assert_eq!(
        (syntax.file.as_deref(), syntax.line, syntax.level),
        (Some("refs.bib"), Some(10), LogLevel::Error)
    );
    assert!(syntax
        .content
        .contains("(Error may have been on previous line)"));
    assert_eq!(syntax.source, "bibtex");
    let rep = v
        .iter()
        .find(|e| e.message == "Repeated entry")
        .expect("repeated");
    assert_eq!(
        (rep.file.as_deref(), rep.line),
        (Some("refs.bib"), Some(12))
    );
    assert_eq!(
        rep.hint.as_ref().expect("hint").title,
        "Duplicate .bib entry"
    );
    let w = v
        .iter()
        .find(|e| e.level == LogLevel::Warning)
        .expect("warning");
    assert!(w.hint.as_ref().expect("hint").title.contains("nokey"));

    let v = parse_bibtex_log(&read("errors/missing_db.blg"), &root);
    let e = &v[0];
    assert_eq!(e.missing_file.as_deref(), Some("refs.bib"));
    assert_eq!((e.file.as_deref(), e.line), (Some("main.aux"), Some(12)));
    assert!(v
        .iter()
        .any(|e| e.message.starts_with("I found no database files") && e.hint.is_some()));
    assert_eq!(v.iter().filter(|e| e.level == LogLevel::Warning).count(), 2);
}

#[test]
fn biber_blg_errors() {
    let v = parse_bibtex_log(&read("biblatex/main.blg"), &fixture("biblatex"));
    assert!(v.iter().all(|e| e.source == "biber"));
    let e = v
        .iter()
        .find(|e| e.level == LogLevel::Error)
        .expect("error");
    assert!(
        e.file.as_deref().is_some_and(|f| f.ends_with("refs.bib")),
        "{e:?}"
    );
    assert_eq!(e.line, Some(21));
    assert_eq!(e.hint.as_ref().expect("hint").title, ".bib syntax error");
    let d = v
        .iter()
        .find(|e| e.message.contains("Invalid format '1994-13-45'"))
        .expect("date");
    assert!(d.file.as_deref().is_some_and(|f| f.ends_with("refs.bib")));
    assert_eq!(d.hint.as_ref().expect("hint").title, "Invalid date in .bib");

    let v = parse_bibtex_log(&read("biblatex_ok/main.blg"), &fixture("biblatex_ok"));
    let m = v
        .iter()
        .find(|e| e.message.contains("missing2020"))
        .expect("missing");
    assert_eq!(m.level, LogLevel::Warning);
    assert!(m.hint.as_ref().expect("hint").title.contains("missing2020"));
}

#[test]
fn serializes_with_contract_names() {
    let s = parse("missingpkg", "main.log");
    let json = serde_json::to_value(&s).expect("json");
    assert_eq!(json["fatal"], true);
    assert!(
        json.get("missingBbl").is_some()
            && json.get("wantsBiber").is_some()
            && json.get("rerunNeeded").is_some()
    );
    let e = &json["entries"][0];
    assert_eq!(e["level"], "error");
    assert_eq!(e["missingFile"], "graphix.sty");
    assert_eq!(e["source"], "latex");
    assert!(e["hint"]["suggestions"].is_array());
    assert_eq!(
        serde_json::to_value(LogLevel::Typesetting).expect("json"),
        "typesetting"
    );
}

#[test]
fn absolute_paths_inside_project_become_relative() {
    let root = if cfg!(windows) {
        "D:/Work/Thesis"
    } else {
        "/work/thesis"
    };
    let log = format!(
        "This is pdfTeX\n({root}/main.tex\n({root}/chapters/intro.tex\n{root}/chapters/intro.tex:7: Undefined control sequence.\nl.7 \\foo\n       \n\n)\n\nLaTeX Warning: Reference `x' on page 1 undefined on input line 3.\n\n)\n"
    );
    let s = parse_latex_log(&log, Path::new(root));
    assert_eq!(s.entries[0].file.as_deref(), Some("chapters/intro.tex"));
    assert_eq!(s.entries[1].file.as_deref(), Some("main.tex"));
    if cfg!(windows) {
        let s = parse_latex_log(&log.replace("D:/Work", "d:\\work"), Path::new(root));
        assert_eq!(s.entries[0].file.as_deref(), Some("chapters/intro.tex"));
    }
}

#[test]
fn hand_made_messages() {
    let log = "(./main.tex\n\
! LaTeX Error: Option clash for package xcolor.\n\nSee the LaTeX manual or LaTeX Companion for explanation.\nType  H <return>  for immediate help.\n ...                                              \n                                                  \nl.5 \\begin\n          {document}\nThe package xcolor has already been loaded with options:\n\n\n\
LaTeX Font Warning: Font shape `OT1/cmr/bx/sc' undefined\n(Font)              using `OT1/cmr/bx/n' instead on input line 9.\n\n\
Package natbib Warning: Citation `smith' on page 2 undefined on input line 12.\n\n\
Underfull \\hbox (badness 10000) in paragraph at lines 14--15\n\n []\n\n\
Overfull \\vbox (12.0pt too high) has occurred while \\output is active []\n\n\
Package longtable Warning: Table widths have changed. Rerun LaTeX.\n\n\
Package biblatex Warning: Please (re)run BibTeX on the file:\n(biblatex)                main\n(biblatex)                and rerun LaTeX afterwards.\n\n\
! I can't write on file `main.pdf'.\n(Press Enter to retry, or Control-D to exit; default file extension is `.pdf')\nPlease type another output file name\n! Emergency stop.\n<*> main.tex\n            \n)\n";
    let s = parse_latex_log(log, Path::new("."));
    let clash = &s.entries[0];
    assert_eq!(clash.line, Some(5));
    assert!(clash.hint.as_ref().expect("hint").title.contains("xcolor"));
    let font = s
        .entries
        .iter()
        .find(|e| e.message.contains("Font shape"))
        .expect("font");
    assert_eq!(font.line, Some(9));
    assert!(font.message.contains("using `OT1/cmr/bx/n' instead"));
    assert!(font.hint.as_ref().expect("hint").suggestions[0].contains("small caps"));
    assert!(
        s.undefined_citations
            && s.rerun_needed
            && s.missing_bbl
            && s.wants_bibtex
            && !s.wants_biber
            && s.fatal
    );
    assert_eq!(s.typesetting, 2);
    let pdf = s
        .entries
        .iter()
        .find(|e| e.message.contains("I can't write on file"))
        .expect("pdf");
    assert!(pdf.hint.as_ref().expect("hint").suggestions[0].contains("Close the PDF"));
    assert!(
        s.entries
            .iter()
            .all(|e| e.file.as_deref() == Some("main.tex")),
        "{:#?}",
        brief(&s)
    );
}
