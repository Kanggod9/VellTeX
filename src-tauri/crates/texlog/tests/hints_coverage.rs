//! Every knowledge-base rule fires on a representative message and produces a specific hint.

use vt_texlog::hints::rule_count;
use vt_texlog::{hint_for, LogEntry, LogLevel};
use std::collections::HashSet;

fn entry(source: &str, level: LogLevel, message: &str, content: &str) -> LogEntry {
    let mut e = LogEntry::new(level, message);
    e.source = source.to_string();
    if !content.is_empty() {
        e.content = content.to_string();
    }
    e.file = Some("chapters/intro.tex".into());
    e.line = Some(12);
    e
}

#[test]
fn all_rules_fire_with_specific_titles() {
    use LogLevel::*;
    let cases: &[(&str, LogLevel, &str, &str, &str)] = &[
        ("latex", Error, "Package minted Error: You must invoke LaTeX with the -shell-escape flag.", "", "Shell escape"),
        ("latex", Error, "Undefined control sequence.", "x\nl.12 \\SI\n   {3}{m}", "\\SI"),
        ("latex", Error, "Undefined control sequence.", "x\nl.12 \\frametitle\n   {x}", "\\frametitle"),
        ("latex", Error, "Undefined control sequence.", "x\nl.12 \\argmax\n  ", "\\argmax"),
        ("latex", Error, "LaTeX Error: Environment tikzpicture undefined.", "", "tikzpicture"),
        ("latex", Error, "LaTeX Error: Environment lemma undefined.", "", "lemma"),
        ("latex", Error, "LaTeX Error: Environment itemze undefined.", "", "itemze"),
        ("latex", Error, "Fatal Package fontspec Error: The fontspec package requires either XeTeX or LuaTeX.", "", "XeLaTeX"),
        ("latex", Error, "Package fontspec Error: The font \"Arial Nova\" cannot be found.", "", "Arial Nova"),
        ("latex", Error, "LaTeX Error: File `figures/plot.png' not found.", "", "Image figures/plot.png"),
        ("latex", Error, "LaTeX Error: File `elsarticl.cls' not found.", "", "Document class"),
        ("latex", Error, "I can't find file `chapters/intro'.", "", "chapters/intro"),
        ("latex", Error, "Font \\T1/cmr/m/n/10=ecrm1000 at 10.0pt not loadable: Metric (TFM) file not found.", "", "Font file"),
        ("latex", Error, "LaTeX Error: Unicode character 漢 (U+6F22) not set up for use with LaTeX.", "", "U+6F22"),
        ("latex", Error, "Package inputenc Error: Invalid UTF-8 byte \"E9.", "", "UTF-8"),
        ("latex", Error, "Text line contains an invalid character.", "", "Invalid character"),
        ("latex", Error, "Missing $ inserted.", "", "Missing $"),
        ("latex", Error, "Display math should end with $$.", "", "Display math"),
        ("latex", Error, "LaTeX Error: Bad math environment delimiter.", "", "math delimiter"),
        ("latex", Error, "Double superscript.", "", "Double superscript"),
        ("latex", Error, "Double subscript.", "", "Double subscript"),
        ("latex", Error, "Missing \\right. inserted.", "", "\\left"),
        ("latex", Error, "Package amsmath Error: \\begin{equation} allowed only in paragraph mode.", "", "Nested math"),
        ("latex", Error, "Package amsmath Error: Multiple \\label's: label `eq:a' will be lost.", "", "Multiple labels"),
        ("latex", Error, "Package amsmath Error: \\tag not allowed here.", "", "\\tag"),
        ("latex", Warning, "Command \\textbf invalid in math mode on input line 3.", "", "\\textbf"),
        ("latex", Error, "Extra }, or forgotten $.", "", "Extra }"),
        ("latex", Error, "Too many }'s.", "", "Too many }"),
        ("latex", Error, "Missing } inserted.", "", "Missing }"),
        ("latex", Error, "Missing { inserted.", "", "Missing {"),
        ("latex", Error, "Paragraph ended before \\section was complete.", "Runaway argument?\n{Intro\n! Paragraph", "Argument not closed"),
        ("latex", Error, "File ended while scanning use of \\textbf.", "", "\\textbf"),
        ("latex", Error, "Argument of \\@caption has an extra }.", "", "extra }"),
        ("latex", Error, "Use of \\foo doesn't match its definition.", "", "\\foo"),
        ("latex", Error, "Illegal parameter number in definition of \\mycmd.", "", "\\mycmd"),
        ("latex", Error, "Missing \\endcsname inserted.", "", "\\endcsname"),
        ("latex", Error, "Incomplete \\iffalse; all text was ignored after line 7.", "", "\\if"),
        ("latex", Error, "Extra \\fi.", "", "Unbalanced"),
        ("latex", Error, "Extra alignment tab has been changed to \\cr.", "", "Too many &"),
        ("latex", Error, "Misplaced alignment tab character &.", "", "& outside"),
        ("latex", Error, "Misplaced \\noalign.", "", "\\hline"),
        ("latex", Error, "Misplaced \\omit.", "", "\\multicolumn"),
        ("latex", Error, "Misplaced \\cr.", "", "Row end"),
        ("latex", Error, "Package array Error: Illegal pream-token (S): `c' used.", "", "column type"),
        ("latex", Error, "LaTeX Error: There's no line here to end.", "", "No line to end"),
        ("latex", Error, "LaTeX Error: Lonely \\item--perhaps a missing list environment.", "", "\\item outside"),
        ("latex", Error, "LaTeX Error: Something's wrong--perhaps a missing \\item.", "", "missing \\item"),
        ("latex", Error, "LaTeX Error: Too deeply nested.", "", "nested too deeply"),
        ("latex", Error, "LaTeX Error: \\begin{document} ended by \\end{figure}.", "", "\\end{figure}"),
        ("latex", Error, "LaTeX Error: \\begin{figure} on input line 3 ended by \\end{table}.", "", "\\begin{figure}"),
        ("latex", Error, "LaTeX Error: Missing \\begin{document}.", "", "Missing \\begin{document}"),
        ("latex", Error, "LaTeX Error: Can be used only in preamble.", "", "preamble"),
        ("latex", Error, "LaTeX Error: \\include cannot be nested.", "", "\\include"),
        ("latex", Error, "LaTeX Error: Not in outer par mode.", "", "Float inside"),
        ("latex", Error, "LaTeX Error: Command \\vec already defined.", "", "\\vec already defined"),
        ("latex", Error, "You can't use `\\hrule' here except with leaders.", "", "LaTeX error"),
        ("latex", Error, "You can't use `macro parameter character #' in horizontal mode.", "", "horizontal mode"),
        ("latex", Error, "LaTeX Error: Counter too large.", "", "Counter too large"),
        ("latex", Error, "LaTeX Error: No counter 'thm' defined.", "", "thm"),
        ("latex", Error, "Illegal unit of measure (pt inserted).", "", "unit"),
        ("latex", Error, "Missing number, treated as zero.", "", "Missing number"),
        ("latex", Error, "Dimension too large.", "", "Dimension too large"),
        ("latex", Error, "Arithmetic overflow.", "", "Arithmetic overflow"),
        ("latex", Error, "Infinite glue shrinkage found in a paragraph.", "", "glue"),
        ("latex", Error, "LaTeX Error: Too many unprocessed floats.", "", "unprocessed floats"),
        ("latex", Error, "LaTeX Error: Float(s) lost.", "", "lost"),
        ("latex", Warning, "`h' float specifier changed to `ht'.", "", "placement"),
        ("latex", Error, "LaTeX Error: Unknown graphics extension: .svg.", "", ".svg"),
        ("latex", Error, "LaTeX Error: Cannot determine size of graphic in fig.eps (no BoundingBox).", "", "image size"),
        ("latex", Error, "Package graphics Error: Division by 0.", "", "Division by 0"),
        ("latex", Error, "pdfTeX error: pdflatex.exe (file ./fig.pdf): cannot find image file", "", "Image could not be read"),
        ("latex", Error, "Package caption Error: \\caption outside float.", "", "\\caption outside"),
        ("latex", Warning, "Marginpar on page 3 moved.", "", "Margin note"),
        ("latex", Error, "LaTeX Error: Option clash for package xcolor.", "", "xcolor"),
        ("latex", Error, "LaTeX Error: Unknown option `a4' for package `geometry'.", "", "geometry"),
        ("latex", Error, "Package babel Error: Unknown option `ngerma'. Either you misspelled it", "", "ngerma"),
        ("latex", Warning, "You have requested package `styles/mystyle', but the package provides `mystyle'.", "", "name mismatch"),
        ("latex", Error, "Package xcolor Error: Undefined color `darkblue'.", "", "darkblue"),
        ("latex", Error, "Package pgfkeys Error: I do not know the key '/tikz/arow', to which you passed '>', and I am going to ignore it.", "", "arow"),
        ("latex", Error, "Package keyval Error: widht undefined.", "", "widht"),
        ("latex", Error, "Package tikz Error: Giving up on this path. Did you forget a semicolon?.", "", "TikZ path"),
        ("latex", Warning, "running in backwards compatibility mode (unsuitable tick labels; missing features). Consider writing \\pgfplotsset{compat=1.18} into your preamble.", "", "compatibility"),
        ("latex", Error, "Package siunitx Error: Invalid number '1,5'.", "", "siunitx"),
        ("latex", Warning, "\\headheight is too small (12.0pt): Make it at least 14.49998pt.", "", "\\headheight"),
        ("latex", Warning, "Over-specification in `h'-direction. `width' (597.50787pt) is ignored.", "", "page dimensions"),
        ("latex", Error, "LaTeX Error: Command \\textdegree unavailable in encoding OT1.", "", "encoding"),
        ("latex", Error, "LaTeX Error: Encoding scheme `T2A' unknown.", "", "T2A"),
        ("latex", Warning, "Font shape `OT1/cmr/bx/sc' undefined using `OT1/cmr/bx/n' instead on input line 9.", "", "OT1/cmr/bx/sc"),
        ("latex", Warning, "Font shape `OT1/cmr/m/n' in size <4> not available size <5> substituted on input line 3.", "", "size substituted"),
        ("latex", Warning, "Some font shapes were not available, defaults substituted.", "", "Font substitutions"),
        ("latex", Warning, "Missing character: There is no 漢 (U+6F22) in font [lmroman10-regular]:mapping=tex-text;!", "", "missing from font"),
        ("latex", Warning, "Citation `knuth' on page 1 undefined on input line 3.", "", "knuth"),
        ("latex", Warning, "Reference `fig:x' on page 1 undefined on input line 3.", "", "fig:x"),
        ("latex", Warning, "There were undefined references.", "", "Undefined references"),
        ("latex", Warning, "Label `a' multiply defined.", "", "defined twice"),
        ("latex", Warning, "There were multiply-defined labels.", "", "Duplicate labels"),
        ("latex", Warning, "Label(s) may have changed. Rerun to get cross-references right.", "", "Rerun"),
        ("latex", Warning, "Please (re)run Biber on the file: main and rerun LaTeX afterwards.", "", "Biber"),
        ("latex", Warning, "Please (re)run BibTeX on the file: main and rerun LaTeX afterwards.", "", "BibTeX"),
        ("latex", Info, "No file main.bbl.", "", "Bibliography not generated"),
        ("latex", Warning, "Empty bibliography on input line 6.", "", "Empty bibliography"),
        ("latex", Warning, "The following entry could not be found in the database: smith20 Please verify the spelling and rerun LaTeX afterwards.", "", "smith20"),
        ("latex", Error, "Package natbib Error: Bibliography not compatible with author-year citations.", "", "natbib"),
        ("latex", Error, "Package biblatex Error: Incompatible package 'natbib'.", "", "natbib"),
        ("latex", Error, "Package biblatex Error: '\\bibliographystyle' invalid.", "", "\\bibliographystyle"),
        ("latex", Warning, "Token not allowed in a PDF string (Unicode): removing `math shift' on input line 8.", "", "PDF bookmarks"),
        ("latex", Warning, "pdfTeX warning (ext4): destination with the same identifier (name{page.1}) has been already used, duplicate ignored", "", "Duplicate hyperlink"),
        ("latex", Error, "pdfTeX error (ext5): \\pdfendlink ended up in different nesting level than \\pdfstartlink.", "", "Link broken"),
        ("latex", Warning, "Suppressing link with empty target on input line 4.", "", "Empty link"),
        ("latex", Error, "I can't write on file `main.pdf'.", "", "main.pdf"),
        ("latex", Error, "LaTeX Error: \\verb illegal in argument.", "", "\\verb"),
        ("latex", Error, "TeX capacity exceeded, sorry [main memory size=5000000].", "", "main memory"),
        ("latex", Error, "Emergency stop.", "", "Compilation stopped"),
        ("latex", Error, "Fatal error occurred, no output PDF file produced!", "", "No PDF"),
        ("latex", Warning, "No pages of output.", "", "Empty document"),
        ("latex", Typesetting, "Overfull \\hbox (12.5pt too wide) in alignment at lines 3--9", "", "12.5pt"),
        ("latex", Typesetting, "Underfull \\hbox (badness 10000) in paragraph at lines 3--4", "", "badness 10000"),
        ("latex", Typesetting, "Overfull \\vbox (20.0pt too high) has occurred while \\output is active", "", "too high"),
        ("latex", Typesetting, "Underfull \\vbox (badness 10000) has occurred while \\output is active", "", "Underfull \\vbox"),
        ("latex", Error, "Package foo Error: Something odd.", "", "foo error"),
        ("bibtex", Warning, "I didn't find a database entry for \"knuth\"", "", "knuth"),
        ("bibtex", Error, "I couldn't open database file refs.bib", "", "refs.bib"),
        ("bibtex", Error, "I couldn't open style file ieeetran.bst", "", "ieeetran"),
        ("bibtex", Error, "I couldn't open file name `main.aux'", "", ".aux"),
        ("bibtex", Error, "I found no database files", "", "No usable .bib"),
        ("bibtex", Error, "I found no \\citation commands", "", "No citations"),
        ("bibtex", Error, "I found no \\bibdata command", "", "\\bibliography"),
        ("bibtex", Error, "I found no \\bibstyle command", "", "\\bibliographystyle"),
        ("bibtex", Error, "Repeated entry", "", "Duplicate .bib entry"),
        ("bibtex", Error, "I was expecting a `,' or a `}'", "", ".bib syntax error"),
        ("bibtex", Error, "Illegal end of database file", "", ".bib syntax error"),
        ("bibtex", Warning, "empty journal in smith2020", "", "journal"),
        ("bibtex", Warning, "can't use both author and editor fields in x", "", "author"),
        ("bibtex", Warning, "entry type for \"x\" isn't style-file defined", "", "entry type"),
        ("bibtex", Warning, "I'm ignoring smith's extra \"year\" field", "", "year"),
        ("bibtex", Warning, "string name \"jan\" is undefined", "", "jan"),
        ("bibtex", Error, "Sorry---you've exceeded BibTeX's hash size 35307", "", "capacity"),
        ("biber", Error, "BibTeX subsystem: refs.bib, line 21, syntax error: at end of input", "", ".bib syntax error"),
        ("biber", Error, "Cannot find control file 'main.bcf'! - Did latex run successfully on your .tex file before you ran biber?", "", ".bcf"),
        ("biber", Error, "Cannot find 'nonexist.bib'!", "", "nonexist.bib"),
        ("biber", Error, "Error: Found biblatex control file version 3.7, expected version 3.10.", "", "version mismatch"),
        ("biber", Warning, "Duplicate entry key 'knuth' in file 'refs.bib', skipping ...", "", "knuth"),
        ("biber", Warning, "Datamodel: book entry 'x' (refs.bib): Missing mandatory field 'author'", "", "author"),
        ("biber", Warning, "book entry 'x' (refs.bib): Invalid format '1994-13-45' of date field 'date' - ignoring", "", "date"),
        ("biber", Warning, "Datamodel: article entry 'x' (refs.bib): Invalid field 'foo' for entrytype 'article'", "", "Unknown .bib field"),
        ("biber", Warning, "Overwriting field 'year' with field 'date' for entry 'x'", "", "year"),
        ("biber", Warning, "Name \"Doe, John, Jr, X\" has too many commas, skipping name", "", "author name"),
        ("biber", Warning, "I didn't find a database entry for 'missing2020' (section 0)", "", "missing2020"),
    ];
    let mut titles = HashSet::new();
    let mut failures = Vec::new();
    for (source, level, msg, content, expect) in cases {
        let e = entry(source, *level, msg, content);
        let Some(h) = hint_for(&e) else {
            failures.push(format!("no hint for {source} {msg:?}"));
            continue;
        };
        if !h.title.contains(expect) {
            failures.push(format!("{msg:?}: title {:?} lacks {expect:?}", h.title));
        }
        assert!(
            !h.explanation.is_empty() && !h.suggestions.is_empty(),
            "{msg:?}"
        );
        if let Some(u) = &h.url {
            assert!(u.starts_with("https://"), "{u}");
        }
        titles.insert(h.title);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    println!(
        "{} cases, {} distinct titles, {} rules",
        cases.len(),
        titles.len(),
        rule_count()
    );
    assert!(rule_count() >= 60);
    assert!(titles.len() >= 120);
}

#[test]
fn undefined_command_hints_name_packages() {
    for (cs, pkg) in [
        ("includegraphics", "graphicx"),
        ("url", "url"),
        ("SI", "siunitx"),
        ("mathbb", "amssymb"),
        ("toprule", "booktabs"),
        ("autoref", "hyperref"),
        ("citep", "natbib"),
        ("textcolor", "xcolor"),
        ("multirow", "multirow"),
        ("cref", "cleveref"),
        ("printbibliography", "biblatex"),
        ("lstinline", "listings"),
    ] {
        let content =
            format!("./main.tex:3: Undefined control sequence.\nl.3 Some text \\{cs}\n   {{x}}");
        let e = entry(
            "latex",
            LogLevel::Error,
            "Undefined control sequence.",
            &content,
        );
        let h = hint_for(&e).expect("hint");
        assert!(
            h.suggestions[0].contains(&format!("{{{pkg}}}")),
            "\\{cs}: {h:?}"
        );
        assert_eq!(
            h.url.as_deref(),
            Some(format!("https://ctan.org/pkg/{pkg}").as_str())
        );
    }
    // rowcolor needs an option
    let e = entry(
        "latex",
        LogLevel::Error,
        "Undefined control sequence.",
        "x\nl.3 \\rowcolor\n {gray}",
    );
    assert!(hint_for(&e).expect("hint").suggestions[0].contains("\\usepackage[table]{xcolor}"));
    // \chapter in article
    let e = entry(
        "latex",
        LogLevel::Error,
        "Undefined control sequence.",
        "x\nl.3 \\chapter\n {Intro}",
    );
    assert!(hint_for(&e).expect("hint").explanation.contains("article"));
    // fontspec commands also tell to switch engine
    let e = entry(
        "latex",
        LogLevel::Error,
        "Undefined control sequence.",
        "x\nl.3 \\setmainfont\n {Arial}",
    );
    assert!(hint_for(&e)
        .expect("hint")
        .suggestions
        .iter()
        .any(|s| s.contains("XeLaTeX")));
}
