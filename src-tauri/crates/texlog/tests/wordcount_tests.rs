//! Word count tests. Expected numbers for the fixture projects were produced with TeX Live's
//! `texcount -inc -total main.tex`.

use vt_texlog::{count_project, count_text, WordCount};
use std::path::{Path, PathBuf};

fn fixture(p: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(p)
}

fn tmp_project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vt-texlog-wc-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (path, content) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(&p, content).expect("write");
    }
    dir
}

fn summary(wc: &WordCount) -> (u32, u32, u32, u32, u32, u32, u32) {
    (
        wc.words,
        wc.header_words,
        wc.caption_words,
        wc.headers,
        wc.floats,
        wc.math_inline,
        wc.math_display,
    )
}

#[test]
fn good_fixture_matches_texcount() {
    // texcount: text 2549, headers 7, captions 3, 4 headers, 1 float, 0 inline, 1 display
    let wc = count_project(&fixture("good"), Path::new("main.tex")).expect("count");
    assert_eq!(summary(&wc), (2549, 7, 3, 4, 1, 0, 1));
    assert_eq!(
        wc.files,
        vec!["main.tex", "chapters/c1.tex", "chapters/c2.tex"]
    );
    let titles: Vec<&str> = wc.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, vec!["Introduction", "Chapter one", "Chapter two"]);
    assert_eq!(wc.sections.iter().map(|s| s.words).sum::<u32>(), wc.words);
    assert!(wc.sections.iter().all(|s| s.level == 2));
    assert!(wc.characters > 10_000);
}

#[test]
fn biblatex_fixture_ignores_citation_keys() {
    // texcount reports 7 because it doesn't know \textcite/\parencite and counts their keys;
    // we ignore citation keys: "As shown by and , and ." = 5 words.
    let wc = count_project(&fixture("biblatex"), Path::new("main.tex")).expect("count");
    assert_eq!(summary(&wc), (5, 1, 0, 1, 0, 0, 0));
}

/// Recreates the generated 85-page report used to validate against texcount
/// (texcount: text 31104, headers 96, 48 headers, 1944 inline, 36 displayed).
#[test]
fn large_generated_report_matches_texcount() {
    let mut files: Vec<(String, String)> = Vec::new();
    let mut main = String::from("\\documentclass[11pt]{report}\n\\usepackage{amsmath}\n\\begin{document}\n\\tableofcontents\n");
    for c in 1..=12 {
        main.push_str(&format!("\\input{{chapters/ch{c}}}\n"));
        let mut ch = format!("\\chapter{{Chapter {c}}}\n");
        for s in 1..=3 {
            ch.push_str(&format!("\\section{{Section {c}.{s}}}\n"));
            for p in 1..=9 {
                for l in 1..=6 {
                    ch.push_str(&format!(
                        "Paragraph {p} line {l} of section {c}.{s} discusses results in detail, with \\emph{{emphasis}} and some $x_{l} + y^2$ math.\n"
                    ));
                }
                ch.push('\n');
            }
            ch.push_str(
                "\\begin{equation} \\int_0^1 f(x)\\,dx = \\sum_{k=1}^{n} a_k \\end{equation}\n",
            );
        }
        files.push((format!("chapters/ch{c}.tex"), ch));
    }
    main.push_str("\\end{document}\n");
    files.push(("main.tex".into(), main));
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let dir = tmp_project("report", &refs);
    let t = std::time::Instant::now();
    let wc = count_project(&dir, Path::new("main.tex")).expect("count");
    println!("counted 85-page report in {:?}", t.elapsed());
    assert_eq!(summary(&wc), (31104, 96, 0, 48, 0, 1944, 36));
    assert_eq!(wc.sections.len(), 48);
    assert_eq!(wc.sections[0].level, 1);
    assert_eq!(wc.sections[1].level, 2);
    assert_eq!(wc.files.len(), 13);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn follows_all_include_forms_and_is_cycle_safe() {
    let dir = tmp_project(
        "includes",
        &[
            ("main.tex", "\\documentclass{article}\n\\usepackage{import}\n\\begin{document}\n\\section{Main}\nOne two.\n\\input{a}\n\\include{chapters/b}\n\\subfile{parts/sub.tex}\n\\import{imp/}{c}\n\\input d % primitive syntax\n\\input{missing}\n\\end{document}\n"),
            ("a.tex", "Alpha words here. \\input{a}\n\\input{main}\n"),
            ("chapters/b.tex", "\\section{Bee}\nBravo bravo.\n"),
            ("parts/sub.tex", "\\documentclass[../main.tex]{subfiles}\n\\begin{document}\nSub file text.\n\\end{document}\n"),
            ("imp/c.tex", "Charlie. \\subimport{deeper/}{e}\n"),
            ("imp/deeper/e.tex", "Echo echo echo.\n"),
            ("d.tex", "Delta.\n\\endinput\nNot counted after endinput.\n"),
        ],
    );
    let wc = count_project(&dir, Path::new("main.tex")).expect("count");
    // One two (2) + Alpha words here (3) + Bravo bravo (2) + Sub file text (3) + Charlie (1)
    // + Echo echo echo (3) + Delta (1) = 15
    assert_eq!(wc.words, 15, "{wc:#?}");
    assert_eq!(wc.headers, 2);
    assert_eq!(
        wc.files,
        vec![
            "main.tex",
            "a.tex",
            "chapters/b.tex",
            "parts/sub.tex",
            "imp/c.tex",
            "imp/deeper/e.tex",
            "d.tex"
        ]
    );
    assert_eq!(wc.sections[0].words, 5);
    assert_eq!(wc.sections[1].title, "Bee");
    assert_eq!(wc.sections[1].words, 10);
    // absolute main file path works too, and a missing main file is an error
    assert_eq!(
        count_project(&dir, &dir.join("main.tex"))
            .expect("abs")
            .words,
        15
    );
    assert!(count_project(&dir, Path::new("nope.tex")).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn text_rules() {
    let cases: &[(&str, u32)] = &[
        ("Hello world", 2),
        ("% only a comment", 0),
        (
            "Visit \\url{https://example.com/a_b} or \\href{https://x.org}{our site}.",
            4,
        ),
        (
            "See \\cite[p.~5]{knuth} and \\citep[see][]{a,b} and Fig.~\\ref{f}, Eq.~\\eqref{e}.",
            5,
        ),
        ("Text\\footnote{A footnote here.} more.", 5),
        ("\\textbf{Bold} \\emph{emph} \\textit{it\\textsc{al}ic}", 3),
        ("Math $a+b=c$ and \\(x\\) and \\[y\\] and $$z$$ done", 5),
        (
            "\\begin{verbatim}\nnot counted at all\n\\end{verbatim}\nafter",
            1,
        ),
        (
            "\\begin{lstlisting}[language=C]\nint main() {}\n\\end{lstlisting}",
            0,
        ),
        ("Use \\verb|some code {| here", 2),
        ("\\newcommand{\\foo}[1]{Definition text #1}Real text", 2),
        (
            "\\begin{itemize}\\item First item \\item[Label] Second\\end{itemize}",
            4,
        ),
        (
            "\\begin{tabular}{|l|c|} a & b \\\\ \\hline c & d \\end{tabular}",
            4,
        ),
        (
            "\\label{sec:intro}\\vspace{2cm}\\hspace*{1em}\\includegraphics[width=3cm]{fig}",
            0,
        ),
        ("Schr\\\"odinger and Stra\\ss e and na\\\"{\\i}ve", 5),
        ("well-known self-consistent don't", 3),
        ("\\textcolor{red}{Red words} \\colorbox{blue}{Box}", 3),
        ("中文字符", 4),
        ("\\begin{align}a&=b\\\\c&=d\\end{align} text", 1),
        ("50\\% of \\$10", 3),
    ];
    for (src, expected) in cases {
        let wc = count_text(src);
        assert_eq!(wc.words, *expected, "{src:?} → {wc:?}");
    }
}

#[test]
fn floats_captions_and_sections() {
    let doc = "\\documentclass{article}\\begin{document}\n\
\\section{First Section}Intro words.\n\
\\begin{figure*}[t]\\centering\\includegraphics{x}\\caption[Short]{Long caption with $x$ math.}\\label{f}\\end{figure*}\n\
\\begin{table}\\begin{tabular}{ll} cell & cell \\end{tabular}\\caption{Table cap.}\\end{table}\n\
\\subsection*{Starred \\emph{sub}}Body \\paragraph{Para} text.\n\
\\chapter{Chap}\\part{Part One}\n\\end{document}";
    let wc = count_text(doc);
    assert_eq!(wc.floats, 2);
    assert_eq!(wc.caption_words, 6, "{wc:?}"); // "Long caption with math" (4) + "Table cap" (2)
    assert_eq!(wc.math_inline, 1);
    assert_eq!(wc.headers, 5);
    assert_eq!(wc.header_words, 2 + 2 + 1 + 1 + 2);
    assert_eq!(wc.words, 4); // Intro words. Body text.
    let levels: Vec<u8> = wc.sections.iter().map(|s| s.level).collect();
    assert_eq!(levels, vec![2, 3, 5, 1, 0]);
    assert_eq!(wc.sections[1].title, "Starred sub");
}

#[test]
fn snippet_without_document_and_text_before_first_heading() {
    let wc = count_text("Some words before.\n\\section{S}\nAfter.");
    assert_eq!(wc.words, 4);
    assert_eq!(
        wc.sections[0].title,
        vt_texlog::wordcount::PREAMBLE_SECTION_TITLE
    );
    assert_eq!(wc.sections[0].words, 3);
    assert_eq!(wc.sections[1].words, 1);
}
