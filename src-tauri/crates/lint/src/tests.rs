//! End-to-end tests of [`Linter::lint`].

use super::*;
use std::sync::OnceLock;
use std::time::Instant;

const CLEAN: &str = include_str!("../testdata/clean_chapter.tex");
const ERRORS: &str = include_str!("../testdata/errors.tex");

/// One shared linter (loading the dictionary takes a few hundred ms).
fn linter() -> &'static Linter {
    static L: OnceLock<Linter> = OnceLock::new();
    L.get_or_init(Linter::new)
}

fn structure_only() -> LintOptions {
    LintOptions {
        spelling: false,
        grammar: false,
        ..LintOptions::default()
    }
}

fn prose_only() -> LintOptions {
    LintOptions {
        structure: false,
        ..LintOptions::default()
    }
}

/// Text covered by a diagnostic (UTF-16 offsets → string).
fn covered(text: &str, d: &LintDiagnostic) -> String {
    let u: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16_lossy(&u[d.from..d.to])
}

fn lint(text: &str, opts: &LintOptions) -> Vec<LintDiagnostic> {
    let diags = linter().lint(text, opts);
    let len = text.encode_utf16().count();
    for d in &diags {
        assert!(d.from <= d.to && d.to <= len, "bad range {d:?}");
        assert!(d.suggestions.len() <= MAX_SUGGESTIONS);
    }
    diags
}

/// `(rule, covered text)` pairs.
fn found(text: &str, opts: &LintOptions) -> Vec<(String, String)> {
    lint(text, opts)
        .iter()
        .map(|d| (d.rule.clone(), covered(text, d)))
        .collect()
}

fn find<'a>(diags: &'a [LintDiagnostic], rule: &str) -> Option<&'a LintDiagnostic> {
    diags.iter().find(|d| d.rule == rule)
}

fn has(text: &str, opts: &LintOptions, rule: &str, cover: &str) -> bool {
    found(text, opts)
        .iter()
        .any(|(r, c)| r == rule && c == cover)
}

fn assert_rule(text: &str, rule: &str, cover: &str) {
    let f = found(text, &structure_only());
    assert!(
        f.iter().any(|(r, c)| r == rule && c == cover),
        "expected {rule} on {cover:?} in {text:?}, got {f:?}"
    );
}

fn assert_no_rule(text: &str, rule: &str) {
    let f = found(text, &structure_only());
    assert!(
        !f.iter().any(|(r, _)| r == rule),
        "unexpected {rule} in {text:?}: {f:?}"
    );
}

// ------------------------------------------------------------------------------------------
// structural rules

#[test]
fn unbalanced_braces() {
    assert_rule("Text \\textbf{bold and more.", rules::UNBALANCED_BRACE, "{");
    assert_rule("Text bold} and more.", rules::UNBALANCED_BRACE, "}");
    assert_no_rule(
        "Text \\{ literal \\} and {group}. % {",
        rules::UNBALANCED_BRACE,
    );
    assert_no_rule(
        "\\verb|{| and \\begin{verbatim}\n}\n\\end{verbatim}",
        rules::UNBALANCED_BRACE,
    );
}

#[test]
fn environment_balance() {
    let text = "\\begin{itemize}\n\\item a\n\\end{enumerate}\n";
    let diags = lint(text, &structure_only());
    let d = find(&diags, rules::ENV_MISMATCH).expect("mismatch");
    assert_eq!(covered(text, d), "\\end{enumerate}");
    assert!(d.message.contains("itemize") && d.message.contains("enumerate"));
    assert_eq!(d.suggestions, vec!["\\end{itemize}"]);
    assert_eq!(d.severity, Severity::Error);

    assert_rule(
        "\\begin{center}\nText.\n",
        rules::ENV_UNCLOSED,
        "\\begin{center}",
    );
    assert_rule(
        "Text.\n\\end{center}\n",
        rules::ENV_UNOPENED,
        "\\end{center}",
    );
    assert_no_rule(
        "\\begin{figure}\\begin{center}x\\end{center}\\end{figure}",
        rules::ENV_UNCLOSED,
    );
}

#[test]
fn unclosed_math() {
    let text = "The cost $a + b is high.\n\nNext paragraph $x$.";
    let diags = lint(text, &structure_only());
    let d = find(&diags, rules::UNCLOSED_MATH).expect("unclosed $");
    assert_eq!(covered(text, d), "$");
    assert_eq!(d.suggestions, vec!["\\$"]);
    assert_eq!(
        diags
            .iter()
            .filter(|d| d.rule == rules::UNCLOSED_MATH)
            .count(),
        1
    );

    assert_rule("See \\( a + b here.", rules::UNCLOSED_MATH, "\\(");
    assert_rule("See \\[ a + b here.\n\nMore.", rules::UNCLOSED_MATH, "\\[");
    assert_rule("Stray \\) here.", rules::UNMATCHED_MATH_CLOSE, "\\)");
    assert_no_rule(
        "Fine $a$, \\(b\\), \\[c\\] and costs \\$5.",
        rules::UNCLOSED_MATH,
    );
    assert_no_rule(
        "Comment $a % $ not a closer\n + b$ ok.",
        rules::UNCLOSED_MATH,
    );
}

#[test]
fn display_dollars() {
    let text = "We have $$a = b$$ here.";
    let diags = lint(text, &structure_only());
    let d = find(&diags, rules::DISPLAY_MATH_DOLLARS).expect("$$");
    assert_eq!(covered(text, d), "$$a = b$$");
    assert_eq!(d.suggestions, vec!["\\[a = b\\]"]);
    assert_eq!(d.severity, Severity::Info);
}

#[test]
fn straight_quotes() {
    let text = "He said \"hello there\" loudly.";
    let diags = lint(text, &structure_only());
    let d = find(&diags, rules::STRAIGHT_QUOTES).expect("quotes");
    assert_eq!(covered(text, d), "\"hello there\"");
    assert_eq!(d.suggestions, vec!["``hello there''"]);
    assert_eq!(
        diags
            .iter()
            .filter(|d| d.rule == rules::STRAIGHT_QUOTES)
            .count(),
        1
    );
    assert_no_rule(
        "He said ``hello'' and \\verb|\"x\"|.",
        rules::STRAIGHT_QUOTES,
    );
}

#[test]
fn ellipsis() {
    let text = "Wait... what?";
    let diags = lint(text, &structure_only());
    let d = find(&diags, rules::ELLIPSIS).expect("ellipsis");
    assert_eq!(covered(text, d), "...");
    assert_eq!(d.suggestions, vec!["\\dots{}"]);
    assert_no_rule("Use \\dots here and $1, \\dots, n$ there.", rules::ELLIPSIS);
}

#[test]
fn nbsp_before_ref() {
    let text = "As shown in Figure \\ref{fig:a} and in prior work \\cite{knuth}.";
    let diags = lint(text, &structure_only());
    let refs: Vec<_> = diags
        .iter()
        .filter(|d| d.rule == rules::NBSP_BEFORE_REF)
        .collect();
    assert_eq!(refs.len(), 2);
    assert_eq!(covered(text, refs[0]), " \\ref");
    assert_eq!(refs[0].suggestions, vec!["~\\ref"]);
    assert_eq!(refs[0].severity, Severity::Hint);
    assert_eq!(refs[1].suggestions, vec!["~\\cite"]);
    assert_no_rule(
        "Figure~\\ref{a}, (\\ref{b}) and \\citet{c}.",
        rules::NBSP_BEFORE_REF,
    );
}

#[test]
fn deprecated_fonts() {
    let text = "Some {\\bf bold} and \\it italic.";
    let diags = lint(text, &structure_only());
    let fonts: Vec<_> = diags
        .iter()
        .filter(|d| d.rule == rules::DEPRECATED_FONT)
        .collect();
    assert_eq!(fonts.len(), 2);
    assert_eq!(covered(text, fonts[0]), "{\\bf bold}");
    assert_eq!(
        fonts[0].suggestions,
        vec!["\\textbf{bold}", "{\\bfseries bold}"]
    );
    assert_eq!(covered(text, fonts[1]), "\\it");
    assert_eq!(fonts[1].suggestions, vec!["\\itshape"]);
    assert_no_rule(
        "\\item \\textbf{x} \\bfseries y \\itshape z",
        rules::DEPRECATED_FONT,
    );
}

#[test]
fn eqnarray() {
    let text = "\\begin{eqnarray*}\na &=& b\n\\end{eqnarray*}";
    let diags = lint(text, &structure_only());
    let d = find(&diags, rules::EQNARRAY).expect("eqnarray");
    assert_eq!(covered(text, d), "eqnarray*");
    assert_eq!(d.suggestions, vec!["align*"]);
    // `&` inside math environments is fine.
    assert_no_rule(text, rules::MISPLACED_ALIGNMENT_TAB);
}

#[test]
fn misplaced_alignment_tab() {
    let text = "Salt & pepper.";
    let diags = lint(text, &structure_only());
    let d = find(&diags, rules::MISPLACED_ALIGNMENT_TAB).expect("&");
    assert_eq!(covered(text, d), "&");
    assert_eq!(d.severity, Severity::Error);
    assert_eq!(d.suggestions, vec!["\\&"]);
    assert_rule(
        "\\begin{itemize}\\item A & B\\end{itemize}",
        rules::MISPLACED_ALIGNMENT_TAB,
        "&",
    );
    for ok in [
        "\\begin{tabular}{ll} a & b \\\\ \\end{tabular}",
        "\\begin{table}\\begin{tabularx}{\\linewidth}{lX} a & {b} \\end{tabularx}\\end{table}",
        "\\begin{align} a &= b \\end{align}",
        "$\\begin{matrix} a & b \\end{matrix}$",
        "Salt \\& pepper.",
        "\\begin{myCustomTable} a & b \\end{myCustomTable}",
        "\\href{http://x.org/?a=1&b=2}{link}",
    ] {
        assert_no_rule(ok, rules::MISPLACED_ALIGNMENT_TAB);
    }
}

#[test]
fn text_mode_scripts() {
    let text = "The variable x_1 and H^{2} are wrong.";
    let diags = lint(text, &structure_only());
    let subs: Vec<_> = diags
        .iter()
        .filter(|d| d.rule == rules::TEXT_MODE_SCRIPT)
        .collect();
    assert_eq!(subs.len(), 2);
    assert_eq!(covered(text, subs[0]), "x_1");
    assert_eq!(subs[0].suggestions, vec!["$x_1$", "x\\_1"]);
    assert_eq!(covered(text, subs[1]), "H^{2}");
    assert_eq!(subs[0].severity, Severity::Error);
    for ok in [
        "Math $x_1^2$ is fine, so is \\(a_b\\) and file\\_name.",
        "\\label{fig_a} \\ref{fig_a} \\cite{key_2020} \\includegraphics{img_1.png}",
        "\\url{http://a.org/x_y} \\input{chap_1} \\texttt{snake_case}",
        "\\begin{lstlisting}\nx_1 = y^2\n\\end{lstlisting}",
    ] {
        assert_no_rule(ok, rules::TEXT_MODE_SCRIPT);
    }
}

#[test]
fn label_before_caption() {
    let text = "\\begin{figure}\n\\centering\n\\label{fig:a}\n\\caption{A figure.}\n\\end{figure}";
    let diags = lint(text, &structure_only());
    let d = find(&diags, rules::LABEL_BEFORE_CAPTION).expect("label before caption");
    assert_eq!(covered(text, d), "\\label{fig:a}");
    assert_eq!(d.severity, Severity::Warning);
    assert_no_rule(
        "\\begin{figure}\\caption{A.}\\label{fig:a}\\end{figure}\\begin{table}\\caption{B.\\label{tab:b}}\\end{table}",
        rules::LABEL_BEFORE_CAPTION,
    );
    // Labels outside floats are fine.
    assert_no_rule(
        "\\section{Intro}\\label{sec:intro}",
        rules::LABEL_BEFORE_CAPTION,
    );
}

#[test]
fn duplicate_labels() {
    let text = "\\section{A}\\label{sec:a}\n\\begin{equation}x\\label{eq:1}\\end{equation}\n\\section{B}\\label{sec:a}\n\\begin{align}y \\label{eq:1}\\end{align}";
    let diags = lint(text, &structure_only());
    let dups: Vec<_> = diags
        .iter()
        .filter(|d| d.rule == rules::DUPLICATE_LABEL)
        .collect();
    assert_eq!(dups.len(), 2, "{dups:?}");
    assert_eq!(covered(text, dups[0]), "sec:a");
    assert!(dups[0].message.contains("line 1"));
    assert_eq!(covered(text, dups[1]), "eq:1");
}

#[test]
fn empty_references() {
    for (text, cover) in [
        ("See \\cite{}.", "\\cite{}"),
        ("See~\\ref{ }.", "\\ref{ }"),
        ("See~\\citep[p.~2]{}.", "\\citep[p.~2]{}"),
        ("A \\label{}.", "\\label{}"),
    ] {
        assert_rule(text, rules::EMPTY_REFERENCE, cover);
    }
    assert_no_rule("See~\\cite{a,b} and~\\ref{x}.", rules::EMPTY_REFERENCE);
}

#[test]
fn linebreak_at_paragraph_end() {
    let text = "Some text here.\\\\\n\nNext paragraph.";
    let diags = lint(text, &structure_only());
    let d = find(&diags, rules::LINEBREAK_END_OF_PARAGRAPH).expect("\\\\");
    assert_eq!(covered(text, d), "\\\\");
    assert_eq!(d.suggestions, vec![""]);
    assert_rule(
        "Text.\\\\ % comment\n\nNext.",
        rules::LINEBREAK_END_OF_PARAGRAPH,
        "\\\\",
    );
    assert_no_rule(
        "Line one\\\\\nline two.\n\nNext.",
        rules::LINEBREAK_END_OF_PARAGRAPH,
    );
    assert_no_rule(
        "\\begin{tabular}{l}\na \\\\\n\nb\n\\end{tabular}",
        rules::LINEBREAK_END_OF_PARAGRAPH,
    );
}

#[test]
fn space_before_footnote() {
    let text = "Some text \\footnote{A note.} here.";
    let diags = lint(text, &structure_only());
    let d = find(&diags, rules::SPACE_BEFORE_FOOTNOTE).expect("space");
    assert_eq!(covered(text, d), " ");
    assert_eq!(d.suggestions, vec![""]);
    assert_no_rule(
        "Some text\\footnote{A note.} here.",
        rules::SPACE_BEFORE_FOOTNOTE,
    );
    assert_no_rule(
        "Some text%\n\\footnote{A note.} here.",
        rules::SPACE_BEFORE_FOOTNOTE,
    );
}

#[test]
fn preamble_is_not_text_checked() {
    let text = "\\documentclass{article}\n\\usepackage{my_package}\n\\newcommand{\\R}{\\mathbb{R}}\n\\def\\x{a & b}\n\\title{The \"Title\"}\n\\begin{document}\nFine.\n\\end{document}\nafter_end & stuff {";
    let f = found(text, &LintOptions::default());
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn errors_fixture_reports_everything() {
    let f = found(ERRORS, &LintOptions::default());
    let rules_found: std::collections::HashSet<&str> = f.iter().map(|(r, _)| r.as_str()).collect();
    for rule in rules::ALL {
        if *rule == rules::ENV_UNCLOSED || *rule == rules::ENV_UNOPENED {
            continue;
        }
        assert!(rules_found.contains(rule), "missing {rule}: {f:?}");
    }
    for rule in ["harper:AnA", "harper:RepeatedWords", "harper:SpellCheck"] {
        assert!(rules_found.contains(rule), "missing {rule}: {f:?}");
    }
}

// ------------------------------------------------------------------------------------------
// prose: spelling and grammar

#[test]
fn clean_academic_text_has_no_diagnostics() {
    let f = found(CLEAN, &LintOptions::default());
    assert!(f.is_empty(), "false positives: {f:#?}");
}

#[test]
fn spelling_errors() {
    let text = "We obtained a signficant improvement.";
    let diags = lint(text, &prose_only());
    let d = find(&diags, "harper:SpellCheck").expect("spelling");
    assert_eq!(covered(text, d), "signficant");
    assert_eq!(d.kind, "spelling");
    assert_eq!(d.severity, Severity::Warning);
    assert!(
        d.suggestions.iter().any(|s| s == "significant"),
        "{:?}",
        d.suggestions
    );
}

#[test]
fn user_words_suppress_spelling() {
    let text = "The VellTeX editor uses frobnicator modules.";
    let diags = lint(text, &prose_only());
    assert!(
        diags.iter().any(|d| covered(text, d) == "frobnicator"),
        "{diags:?}"
    );

    let opts = LintOptions {
        user_words: vec!["Frobnicator".into(), "VellTeX".into()],
        ..prose_only()
    };
    let diags = lint(text, &opts);
    assert!(
        !diags.iter().any(|d| d.kind == "spelling"),
        "user words should suppress: {diags:?}"
    );
}

#[test]
fn grammar_errors() {
    let text = "This is an test.";
    let diags = lint(text, &prose_only());
    let d = find(&diags, "harper:AnA").expect("a/an");
    assert_eq!(covered(text, d), "an");
    assert_eq!(d.kind, "grammar");
    assert_eq!(d.suggestions, vec!["a"]);

    let text = "We saw the the result.";
    let diags = lint(text, &prose_only());
    let d = find(&diags, "harper:RepeatedWords").expect("repeated");
    assert_eq!(covered(text, d), "the the");
    assert_eq!(d.suggestions, vec!["the"]);
}

#[test]
fn repeated_words_across_lines_and_markup() {
    let text = "We saw the\nthe result.";
    assert!(has(text, &prose_only(), "harper:RepeatedWords", "the\nthe"));
    // Markup inside the span: still reported, but no unsafe suggestion.
    let text = "We saw the \\emph{the} result.";
    let diags = lint(text, &prose_only());
    let d = find(&diags, "harper:RepeatedWords").expect("repeated");
    assert_eq!(covered(text, d), "the \\emph{the");
    assert!(d.suggestions.is_empty());
}

#[test]
fn prose_commands_are_checked() {
    for (text, word) in [
        ("A \\textbf{misspeled} word.", "misspeled"),
        ("A \\emph{misspeled} word.", "misspeled"),
        ("\\section*{A misspeled title}", "misspeled"),
        ("Text.\\footnote{A misspeled note.}", "misspeled"),
        (
            "\\begin{figure}\\caption{A misspeled caption.}\\end{figure}",
            "misspeled",
        ),
        (
            "\\begin{itemize}\\item A misspeled item.\\end{itemize}",
            "misspeled",
        ),
        (
            "See \\href{http://example.org}{this misspeled link}.",
            "misspeled",
        ),
        ("\\underline{misspeled}", "misspeled"),
    ] {
        assert!(
            has(text, &prose_only(), "harper:SpellCheck", word),
            "expected spelling error in {text:?}: {:?}",
            found(text, &prose_only())
        );
    }
}

#[test]
fn non_prose_is_skipped() {
    for text in [
        "% a misspeled comment\nFine text.",
        "Fine text $\\misspeled + qwrtz$.",
        "\\begin{equation} qwrtz \\end{equation} Fine text.",
        "\\begin{verbatim}\nqwrtz zxcvb\n\\end{verbatim}",
        "\\begin{lstlisting}[language=Python]\nqwrtz = zxcvb()\n\\end{lstlisting}",
        "Fine~\\cite{qwrtz2020zxcvb} and~\\ref{fig:qwrtz}.\\label{sec:qwrtz}",
        "\\includegraphics[width=\\linewidth]{figs/qwrtz.pdf}",
        "\\usepackage{qwrtz}\\begin{document}Fine text.\\end{document}",
        "Visit \\url{https://qwrtz.org/zxcvb} today.",
        "Fine \\href{https://qwrtz.org}{text}.",
        "\\newcommand{\\qwrtz}{zxcvb} Fine text.",
        "Contact qwrtz@zxcvb.org or see main.tex and NASA, iPhone, abc123, LaTeX.",
        "\\hspace{2cm}\\vspace*{3pt}\\setlength{\\parindent}{0pt}\\textcolor{blue}{Fine text}.",
    ] {
        let f = found(text, &prose_only());
        assert!(
            !f.iter().any(|(r, _)| r == "harper:SpellCheck"),
            "unexpected spelling error in {text:?}: {f:?}"
        );
    }
}

#[test]
fn accents_are_composed() {
    // `na\"ive` must be read as "naïve", `caf\'e` as "café".
    let text = "A na\\\"ive caf\\'e r\\'{e}sum\\'e.";
    let f = found(text, &prose_only());
    assert!(!f.iter().any(|(r, _)| r == "harper:SpellCheck"), "{f:?}");
}

#[test]
fn inline_math_does_not_break_grammar() {
    let text = "Let $f$ be a function and $x \\in X$ a point, so that $f(x)$ is defined for every $n$-dimensional input and the $k$th entry.";
    let f = found(text, &prose_only());
    assert!(f.is_empty(), "{f:?}");

    // Adjacent formulas are not "repeated words"; articles before formulas are not judged.
    for text in [
        "The bound holds for $n < 10^4$.\n\\begin{align}\n a &= b. \\label{eq:x}\n\\end{align}\nThus it holds.",
        "We use a $k$-means step and an $n$-gram model.",
        "We run an \\texttt{rsync} job and a \\cite{x} style method.",
    ] {
        let f = found(text, &prose_only());
        assert!(f.is_empty(), "{text:?}: {f:?}");
    }
    // ... but real errors next to formulas are still found.
    assert!(has(
        "This is an test of $x$.",
        &prose_only(),
        "harper:AnA",
        "an"
    ));
}

#[test]
fn dialects_are_respected() {
    let text = "The colour of the centre.";
    let us = lint(
        text,
        &LintOptions {
            dialect: "en-US".into(),
            ..prose_only()
        },
    );
    assert!(!us.is_empty(), "en-US should flag British spelling");
    let any = lint(text, &prose_only());
    assert!(any.is_empty(), "the default (en: US and UK) should accept British spelling: {any:?}");
    let gb = lint(
        text,
        &LintOptions {
            dialect: "en-GB".into(),
            ..prose_only()
        },
    );
    assert!(
        gb.is_empty(),
        "en-GB should accept British spelling: {gb:?}"
    );
}

// ------------------------------------------------------------------------------------------
// offsets, options, serde, robustness

#[test]
fn utf16_offsets() {
    let text = "naïve café 中文 😀 résumé wrongwurd here. And $x$ \"q\" 😀 x_1.";
    let diags = lint(text, &LintOptions::default());
    let d = find(&diags, "harper:SpellCheck").expect("spelling");
    assert_eq!(covered(text, d), "wrongwurd");
    let byte = text.find("wrongwurd").unwrap();
    assert_eq!(d.from, text[..byte].encode_utf16().count());
    assert_eq!(d.from, 24); // the emoji counts as 2 code units
    assert!(has(
        text,
        &LintOptions::default(),
        rules::STRAIGHT_QUOTES,
        "\"q\""
    ));
    assert!(has(
        text,
        &LintOptions::default(),
        rules::TEXT_MODE_SCRIPT,
        "x_1"
    ));
}

#[test]
fn options_toggle_checks() {
    let text = "This is an test with teh error & stuff.";
    let all = lint(text, &LintOptions::default());
    assert!(all.iter().any(|d| d.kind == "syntax"));
    assert!(all.iter().any(|d| d.kind == "grammar"));

    let none = lint(
        text,
        &LintOptions {
            structure: false,
            spelling: false,
            grammar: false,
            ..LintOptions::default()
        },
    );
    assert!(none.is_empty());

    let no_structure = lint(text, &prose_only());
    assert!(no_structure
        .iter()
        .all(|d| d.kind == "spelling" || d.kind == "grammar"));

    let no_grammar = lint(
        text,
        &LintOptions {
            grammar: false,
            ..LintOptions::default()
        },
    );
    assert!(!no_grammar.iter().any(|d| d.kind == "grammar"));

    let disabled = lint(
        text,
        &LintOptions {
            disabled_rules: vec![
                rules::MISPLACED_ALIGNMENT_TAB.into(),
                "harper:AnA".into(),
                "harper:Typo".into(),
                "harper:SpellCheck".into(),
            ],
            ..LintOptions::default()
        },
    );
    assert!(
        disabled.is_empty(),
        "all rules disabled by id or kind: {disabled:?}"
    );
}

#[test]
fn serde_shape() {
    let d = LintDiagnostic {
        from: 1,
        to: 2,
        severity: Severity::Hint,
        kind: "style".into(),
        rule: "ellipsis".into(),
        message: "m".into(),
        suggestions: vec!["\\dots".into()],
    };
    let json = serde_json::to_string(&d).unwrap();
    assert_eq!(
        json,
        r#"{"from":1,"to":2,"severity":"hint","kind":"style","rule":"ellipsis","message":"m","suggestions":["\\dots"]}"#
    );
    let opts: LintOptions = serde_json::from_str(
        r#"{"structure":true,"spelling":false,"grammar":true,"dialect":"en-GB","userWords":["foo"],"disabledRules":["ellipsis"]}"#,
    )
    .unwrap();
    assert_eq!(opts.user_words, vec!["foo"]);
    assert_eq!(opts.disabled_rules, vec!["ellipsis"]);
    assert!(!opts.spelling);
    // Missing fields fall back to defaults.
    let opts: LintOptions = serde_json::from_str(r#"{"dialect":"en-AU"}"#).unwrap();
    assert!(opts.structure && opts.spelling && opts.grammar);
}

#[test]
fn linter_is_send_sync_and_concurrent() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Linter>();
    let l = linter();
    std::thread::scope(|s| {
        for i in 0..4 {
            s.spawn(move || {
                let text = format!("Thread {i} wrote an test with teh error.\n\n{CLEAN}");
                let diags = l.lint(&text, &LintOptions::default());
                assert!(diags.iter().any(|d| d.rule == "harper:AnA"));
            });
        }
    });
}

/// Deterministic pseudo-random generator for the robustness test.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn never_panics_on_garbage() {
    const PIECES: &[&str] = &[
        "\\",
        "{",
        "}",
        "[",
        "]",
        "$",
        "$$",
        "%",
        "\n",
        "\n\n",
        " ",
        "&",
        "_",
        "^",
        "~",
        "\"",
        "...",
        "--",
        "``",
        "''",
        "\\begin{",
        "\\end{",
        "itemize}",
        "equation}",
        "verbatim}",
        "\\begin{figure}",
        "\\end{figure}",
        "\\label{",
        "\\caption{",
        "\\cite",
        "\\ref{",
        "\\(",
        "\\)",
        "\\[",
        "\\]",
        "\\verb|",
        "\\verb",
        "\\def\\x#1{",
        "\\newcommand{",
        "\\'",
        "\\\"",
        "\\c",
        "{\\bf ",
        "\\footnote{",
        "\\section*",
        "word",
        "teh",
        "an test",
        "é",
        "中文",
        "😀",
        "\\\\",
        "\\iffalse",
        "\\fi",
        "\\begin{document}",
        "\\end{document}",
        "\r\n",
        "\t",
        "\\'{\\i}",
        "\\lstinline",
        "\\href{",
        "\\cmidrule(lr){",
        "#",
        "\\item[",
        "\\multicolumn{2}{c}{",
    ];
    let linter = linter();
    let mut rng = Lcg(42);
    for _ in 0..1500 {
        let n = (rng.next() % 60) as usize;
        let text: String = (0..n)
            .map(|_| PIECES[(rng.next() as usize) % PIECES.len()])
            .collect();
        let _ = lint(&text, &LintOptions::default());
    }
    // Random bytes (lossily decoded).
    for _ in 0..300 {
        let n = (rng.next() % 200) as usize;
        let bytes: Vec<u8> = (0..n).map(|_| (rng.next() % 256) as u8).collect();
        let text = String::from_utf8_lossy(&bytes);
        let _ = linter.lint(&text, &LintOptions::default());
    }
    // Every prefix of the fixtures, as if typed character by character.
    for fixture in [ERRORS, CLEAN] {
        for (i, _) in fixture.char_indices().step_by(7) {
            let _ = lint(&fixture[..i], &structure_only());
        }
    }
}

// ------------------------------------------------------------------------------------------
// performance

/// Builds a realistic chapter of roughly `lines` lines with distinct paragraphs.
fn big_document(lines: usize) -> String {
    const EXTRA: &[&str] = &[
        "This observation is consistent with earlier findings.",
        "We discuss the implications of this result in Section~\\ref{sec:discussion}.",
        "The effect is particularly pronounced for small datasets.",
        "Note that the bound is tight up to constant factors.",
        "A similar argument applies to the directed case.",
        "In practice, the difference is negligible for $n < 10^4$.",
        "These numbers were obtained with the default hyperparameters.",
        "We refer to the appendix for the complete proof.",
        "Interestingly, the variance decreases as the depth increases.",
        "The same trend holds for all three benchmarks.",
        "This is in line with the theoretical analysis of \\citet{xu2019powerful}.",
        "Each experiment was repeated ten times with different random seeds.",
        "The resulting estimator is unbiased and has finite variance.",
        "As expected, the simpler model converges faster.",
        "We report the mean and standard deviation over all runs.",
        "Further details are given in Table~\\ref{tab:results}.",
        "The computational overhead is moderate in all settings.",
        "This assumption is standard in the literature~\\cite{kipf2017semi}.",
        "Our analysis does not rely on the \\emph{homophily} assumption.",
        "The training curves are shown in Figure~\\ref{fig:overview}.",
        "We leave a more detailed study for future work.",
        "The two formulations are equivalent under mild conditions.",
        "Unfortunately, the problem is NP-hard in general.",
        "For completeness, we also report the results of a linear baseline.",
        "The learning rate was tuned on the validation set.",
        "This choice is motivated by the structure of the data.",
        "A careful inspection reveals a subtle difference between the two cases.",
        "The gap closes as more labeled nodes become available.",
        "We observed no significant difference between the two variants.",
        "The proof follows directly from Lemma~\\ref{lem:bound}.",
        "Both methods scale linearly with the number of edges.",
        "These results highlight the importance of the readout function.",
        "We use the official implementation provided by the authors.",
        "The hidden dimension is set to $d = 64$ for all models.",
        "Larger models did not improve the results further.",
        "This phenomenon has been described as over-squashing.",
        "We therefore restrict our attention to sparse graphs.",
        "The details of the preprocessing are summarized below.",
        "Missing features are imputed with the mean value.",
        "All code and data will be released upon publication.",
    ];
    let template: Vec<&str> = CLEAN.lines().collect();
    let mut out = String::new();
    let mut n = 0usize;
    let mut copy = 0usize;
    while n < lines {
        for (j, line) in template.iter().enumerate() {
            out.push_str(&line.replace("\\label{", &format!("\\label{{c{copy}-")));
            let is_prose = line.chars().next().is_some_and(|c| c.is_ascii_uppercase());
            if is_prose {
                out.push(' ');
                out.push_str(EXTRA[(copy * 7 + j * 3) % EXTRA.len()]);
                out.push(' ');
                out.push_str(EXTRA[(copy * 11 + j * 5 + 1) % EXTRA.len()]);
            }
            out.push('\n');
            n += 1;
        }
        copy += 1;
    }
    out
}

#[test]
#[ignore = "benchmark; run with --ignored --nocapture"]
fn perf_bibliography() {
    use std::fmt::Write;

    for (kind, expected) in [("small", 263), ("library", 20023), ("mixed", 20027), ("regular", 20024), ("repeated", 83)] {
        let n = if kind == "small" { 120 } else { 10_000 };
        let mut bib = String::new();
        for i in 0..n {
            let k = if kind == "repeated" { i % 30 } else { i };
            let suffix: String = [26 * 26 * 26, 26 * 26, 26, 1].into_iter()
                .map(|place| (b'a' + (k / place % 26) as u8) as char)
                .collect();
            let publisher = if kind == "regular" {
                format!("Additional Publisher {suffix}")
            } else {
                format!("Publisher {}", i % 14)
            };
            let authors = if kind == "mixed" && i % 2 == 0 {
                r#"Schr{\"o}dinger, Erwin and 林, 云 and Bürki, Zoë"#
            } else {
                "Bell, Emma and Walker, John"
            };
            writeln!(bib, r#"@article{{cite{i}, author={{{authors} and Adams{suffix}, David}},
title={{A theoretical analysis of electromagnetic waves in anisotropic materials {suffix}}},
journal={{Journal of Materials Research and Theory}}, year={{{}}},volume={{{}}},
publisher={{{publisher}}}, issue={{1}}, pages={{2--10}}, keywords={{light, energy, resonance, electromagnetic waves, photonics}},
doi={{10.123/foo-{k}}}}}"#, 2000 + i % 27, i % 20).unwrap();
        }
        let gold = bibliography_words(&bib, BibSource::BibTeX);
        assert_eq!(gold.len(), expected);
        let mut samples = Vec::new();
        for _ in 0..9 {
            let start = Instant::now();
            let words = bibliography_words(&bib, BibSource::BibTeX);
            samples.push(start.elapsed().as_secs_f64() * 1000.);
            assert_eq!(gold, words);
        }
        samples.sort_by(f64::total_cmp);
        eprintln!("bib/{kind} {} bytes {expected} words {samples:?}", bib.len());
    }
}

#[test]
#[ignore = "benchmark; run with --ignored --nocapture"]
fn perf_large_document() {
    let doc = big_document(3000);
    if let Ok(path) = std::env::var("VT_LINT_SAVE_DOC") {
        std::fs::write(path, &doc).expect("write document");
    }
    let lines = doc.lines().count();
    let t = Instant::now();
    let linter = Linter::new();
    let t_new = t.elapsed();
    let opts = LintOptions::default();

    let t = Instant::now();
    let cold = linter.lint(&doc, &opts);
    let t_cold = t.elapsed();

    let t = Instant::now();
    let warm = linter.lint(&doc, &opts);
    let t_warm = t.elapsed();
    assert_eq!(cold, warm);

    // Simulate typing in the middle of the document: one paragraph changes.
    let mid = doc.len() / 2;
    let at = mid + doc[mid..].find(" the ").unwrap_or(0);
    let mut edited = doc.clone();
    edited.insert_str(at, " teh");
    let t = Instant::now();
    let after_edit = linter.lint(&edited, &opts);
    let t_edit = t.elapsed();

    let t = Instant::now();
    let structure = linter.lint(&doc, &structure_only());
    let t_structure = t.elapsed();

    // Several more single-paragraph edits at different places.
    let mut edit_times = Vec::new();
    for k in 1..10 {
        let at = doc.len() * k / 10;
        let at = at + doc[at..].find(" the ").unwrap_or(0);
        let mut e = doc.clone();
        e.insert_str(at, " wrod");
        let t = Instant::now();
        let _ = linter.lint(&e, &opts);
        edit_times.push(t.elapsed());
    }
    println!("more single-paragraph edits: {edit_times:?}");
    let t = Instant::now();
    let ex = prose::extract(&doc, true, true);
    println!(
        "extraction alone: {:?} ({} chunks, {} prose chars)",
        t.elapsed(),
        ex.chunks.len(),
        ex.chunks.iter().map(|c| c.text.len()).sum::<usize>()
    );

    println!(
        "doc: {lines} lines, {} KB; Linter::new {t_new:?}; cold {t_cold:?}; warm {t_warm:?}; \
         one-paragraph edit {t_edit:?}; structure-only {t_structure:?}; diagnostics {} / {} / {}",
        doc.len() / 1024,
        cold.len(),
        after_edit.len(),
        structure.len()
    );
    let mut seen = std::collections::BTreeSet::new();
    for d in &cold {
        seen.insert(format!("{} {:?}: {}", d.rule, covered(&doc, d), d.message));
    }
    for s in seen {
        println!("  {s}");
    }
    assert!(after_edit.len() > warm.len());
}

#[test]
fn warm_lint_is_fast() {
    let doc = big_document(3000);
    let opts = LintOptions::default();
    let l = linter();
    let _ = l.lint(&doc, &opts);
    let t = Instant::now();
    let _ = l.lint(&doc, &opts);
    let warm = t.elapsed();
    // Generous bound for debug/CI machines; release builds take a few ms.
    assert!(warm.as_millis() < 500, "warm lint took {warm:?}");
}

// ------------------------------------------------------------------------------------------
// Academic and scientific writing: vocabulary, names, abbreviations and grammar false positives.

#[test]
fn scientific_prose_is_clean() {
    let text = r"Superconducting transmon qubits, photonic waveguides and metamaterial bandgaps are
compared by Brzeczyszczykiewicz et al.~\cite{a}. Phonon polaritons in metasurfaces show tunable
linewidths, and non-Markovian noise follows from the Liouvillian and the adjoint dissipator. The
wavevectors of the nonradiative microcavities were renormalised and characterised; the colour
filters were modelled at 780~nm. As shown in Eq.~(3), Figs.~2--4 and Ref.~\cite{b}, the QDs and
LEDs are stable. Transitions to excited states are suppressed, coupling to selected modes is
enhanced, the time-resolved signal of the detector is clear, panel (a) shows the spectrum, and no
in-band peak exists. Both excitations were re-examined; their temperature dependences differ.";
    let f = found(text, &prose_only());
    assert!(f.is_empty(), "unexpected findings in scientific prose: {f:?}");
}

#[test]
fn misspellings_are_still_found() {
    for word in ["recieve", "seperate", "untill", "basicly", "truely", "definately", "datas", "misspeled", "photnic", "waveguidse"] {
        let text = format!("We {word} it here.");
        let f = found(&text, &prose_only());
        assert!(
            f.iter().any(|(_, c)| c == word),
            "{word} should be flagged: {f:?}"
        );
    }
    assert!(has("We have alot of time.", &prose_only(), "harper:OpenCompounds", "alot"));
    assert!(has("The informations are new.", &prose_only(), "harper:MassNouns", "informations"));
    assert!(has("There is a apple here.", &prose_only(), "harper:AnA", "a"));
    assert!(has("The the result holds.", &prose_only(), "harper:RepeatedWords", "The the"));
}

#[test]
fn strict_dialect_still_flags_other_spellings() {
    let us = LintOptions { dialect: "en-US".into(), ..prose_only() };
    let text = "The colour centres of the waveguide were characterised.";
    for word in ["colour", "centres", "characterised"] {
        assert!(has(text, &us, "harper:SpellCheck", word), "{word}: {:?}", found(text, &us));
    }
}

#[test]
fn project_and_user_words_are_accepted() {
    let text = "Brzeczykowski showed it, and the inplane mode decays.";
    let f = found(text, &prose_only());
    assert!(f.iter().any(|(_, c)| c == "Brzeczykowski"), "{f:?}");
    assert!(f.iter().any(|(r, c)| r == "harper:SplitWords" && c == "inplane"), "{f:?}");
    let project = WordSet::new(["Brzeczykowski"]);
    let opts = LintOptions { user_words: vec!["inplane".into()], ..prose_only() };
    let d = linter().lint_with_words(text, &opts, &project);
    assert!(d.is_empty(), "{d:?}");
}

#[test]
fn inline_code_macros_with_unbalanced_braces_do_not_trigger_syntax_errors() {
    let text = r#"Use \lstinline|{| and \mintinline{rust}|}| and \Verb!{! safely."#;
    let opts = LintOptions { spelling: false, grammar: false, ..LintOptions::default() };
    let diags = lint(text, &opts);
    assert!(
        !diags.iter().any(|d| d.rule == rules::UNBALANCED_BRACE),
        "unexpected unbalanced-brace error: {diags:?}"
    );
}

#[test]
fn disabling_higher_priority_grammar_rule_reveals_overlapping_cached_diagnostic() {
    let text = "We have alot of time.";
    let full = lint(text, &prose_only());
    assert!(full.iter().any(|d| d.rule == "harper:OpenCompounds"), "{full:?}");
    let disabled = LintOptions {
        disabled_rules: vec!["harper:OpenCompounds".into()],
        ..prose_only()
    };
    let after = lint(text, &disabled);
    assert!(!after.iter().any(|d| d.rule == "harper:OpenCompounds"));
    assert!(
        after.iter().any(|d| d.rule == "harper:SplitWords" && covered(text, d) == "alot"),
        "expected SplitWords fallback after disabling OpenCompounds: {after:?}"
    );
    let spell_only = LintOptions { grammar: false, ..prose_only() };
    let sp = lint(text, &spell_only);
    assert!(
        sp.iter().any(|d| d.rule == "harper:SpellCheck" && covered(text, d) == "alot"),
        "expected SpellCheck fallback when grammar is disabled: {sp:?}"
    );
}
