//! OMML (Word equations) -> LaTeX: one expected string per construct, and a compile check of all
//! of them together.

mod reader_common;
use vt_docx::omml2tex::convert_str;
use reader_common::*;

fn r(t: &str) -> String {
    format!("<m:r><m:t>{t}</m:t></m:r>")
}

/// A run with math run properties (`<m:sty m:val="p"/>` etc.).
fn rs(props: &str, t: &str) -> String {
    format!("<m:r><m:rPr>{props}</m:rPr><m:t>{t}</m:t></m:r>")
}

fn rp(t: &str) -> String {
    rs("<m:sty m:val=\"p\"/>", t)
}

fn e(inner: &str) -> String {
    format!("<m:e>{inner}</m:e>")
}

fn frac(props: &str, num: &str, den: &str) -> String {
    format!("<m:f><m:fPr>{props}</m:fPr><m:num>{num}</m:num><m:den>{den}</m:den></m:f>")
}

fn d(props: &str, es: &[&str]) -> String {
    let inner: String = es.iter().map(|x| e(x)).collect();
    format!("<m:d><m:dPr>{props}</m:dPr>{inner}</m:d>")
}

fn nary(props: &str, sub: &str, sup: &str, body: &str) -> String {
    format!("<m:nary><m:naryPr>{props}</m:naryPr><m:sub>{sub}</m:sub><m:sup>{sup}</m:sup>{}</m:nary>", e(body))
}

fn matrix(rows: &[&[&str]]) -> String {
    let mut s = String::from("<m:m>");
    for row in rows {
        s.push_str("<m:mr>");
        for c in *row {
            s.push_str(&e(&r(c)));
        }
        s.push_str("</m:mr>");
    }
    s.push_str("</m:m>");
    s
}

fn acc(chr: &str, base: &str) -> String {
    let pr = if chr.is_empty() { String::new() } else { format!("<m:accPr><m:chr m:val=\"{chr}\"/></m:accPr>") };
    format!("<m:acc>{pr}{}</m:acc>", e(&r(base)))
}

/// (OMML snippet, expected LaTeX)
fn cases() -> Vec<(String, &'static str)> {
    vec![
        // text and symbols
        (r("α+β≤γ"), "\\alpha+\\beta\\leq\\gamma"),
        (r("x≠y"), "x\\neq y"),
        (r("±×÷≈∞∂∇∈∉⊂⊆∪∩∀∃→⇒⇔"), "\\pm\\times\\div\\approx\\infty\\partial\\nabla\\in\\notin\\subset\\subseteq\\cup\\cap\\forall\\exists\\rightarrow\\Rightarrow\\Leftrightarrow"),
        (r("ΑΓΔΩϕφε"), "A\\Gamma\\Delta\\Omega\\phi\\varphi\\varepsilon"),
        (r("{a}%#&amp;_"), "\\{a\\}\\%\\#\\&\\_"),
        (r("𝑥+ℝ+𝐯"), "x+\\mathbb{R}+\\mathbf{v}"),
        (r("a−b⋅c"), "a-b\\cdot c"),
        (r("f′(x)"), "f'(x)"),
        // run styles
        (rp("sin"), "\\sin"),
        (rp("max"), "\\max"),
        (rp("d"), "\\mathrm{d}"),
        (rp("kg"), "\\mathrm{kg}"),
        (rs("<m:sty m:val=\"b\"/>", "x"), "\\mathbf{x}"),
        (rs("<m:sty m:val=\"bi\"/>", "x"), "\\boldsymbol{x}"),
        (rs("<m:sty m:val=\"b\"/>", "α"), "\\boldsymbol{\\alpha}"),
        (rs("<m:scr m:val=\"double-struck\"/>", "R"), "\\mathbb{R}"),
        (rs("<m:scr m:val=\"script\"/>", "L"), "\\mathcal{L}"),
        (rs("<m:scr m:val=\"fraktur\"/>", "g"), "\\mathfrak{g}"),
        (rs("<m:nor/>", "if x &gt; 0"), "\\text{if x > 0}"),
        // fractions
        (frac("", &r("a"), &r("b")), "\\frac{a}{b}"),
        (frac("<m:type m:val=\"lin\"/>", &r("a+b"), &r("c")), "{a+b}/c"),
        (frac("<m:type m:val=\"skw\"/>", &r("a"), &r("b")), "{}^{a}\\!/_{b}"),
        (frac("<m:type m:val=\"noBar\"/>", &r("a"), &r("b")), "\\genfrac{}{}{0pt}{}{a}{b}"),
        // scripts
        (format!("<m:sSup>{}<m:sup>{}</m:sup></m:sSup>", e(&r("x")), r("2")), "x^{2}"),
        (format!("<m:sSub>{}<m:sub>{}</m:sub></m:sSub>", e(&r("x")), r("i")), "x_{i}"),
        (format!("<m:sSubSup>{}<m:sub>{}</m:sub><m:sup>{}</m:sup></m:sSubSup>", e(&r("x")), r("i"), r("2")), "x_{i}^{2}"),
        (format!("<m:sSup>{}<m:sup>{}</m:sup></m:sSup>", e(&r("ab")), r("n+1")), "{ab}^{n+1}"),
        (format!("<m:sSup>{}<m:sup>{}</m:sup></m:sSup>", e(&r("α")), r("2")), "\\alpha^{2}"),
        (format!("<m:sPre><m:sub>{}</m:sub><m:sup>{}</m:sup>{}</m:sPre>", r("1"), r("2"), e(&r("X"))), "{}_{1}^{2}X"),
        // radicals
        (format!("<m:rad><m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/>{}</m:rad>", e(&r("x"))), "\\sqrt{x}"),
        (format!("<m:rad><m:deg>{}</m:deg>{}</m:rad>", r("3"), e(&r("x"))), "\\sqrt[3]{x}"),
        // n-ary
        (nary("<m:chr m:val=\"∑\"/><m:limLoc m:val=\"undOvr\"/>", &r("i=1"), &r("n"), &r("i")), "\\sum_{i=1}^{n} i"),
        (nary("<m:chr m:val=\"∏\"/>", &r("k"), "", &r("a")), "\\prod_{k} a"),
        (nary("", &r("0"), &r("1"), &r("f(x)dx")), "\\int_{0}^{1} f(x)dx"),
        (nary("<m:limLoc m:val=\"undOvr\"/>", &r("0"), &r("1"), &r("x")), "\\int\\limits_{0}^{1} x"),
        (nary("<m:chr m:val=\"∮\"/><m:subHide m:val=\"1\"/><m:supHide m:val=\"1\"/>", "", "", &r("F")), "\\oint F"),
        (nary("<m:chr m:val=\"∬\"/>", &r("D"), "", &r("f")), "\\iint_{D} f"),
        (nary("<m:chr m:val=\"⋃\"/>", &r("i"), "", &r("A")), "\\bigcup_{i} A"),
        // delimiters
        (d("", &[&r("x+1")]), "\\left(x+1\\right)"),
        (d("<m:begChr m:val=\"[\"/><m:endChr m:val=\"]\"/>", &[&r("x")]), "\\left[x\\right]"),
        (d("<m:begChr m:val=\"{\"/><m:endChr m:val=\"}\"/>", &[&r("x")]), "\\left\\{x\\right\\}"),
        (d("<m:begChr m:val=\"|\"/><m:endChr m:val=\"|\"/>", &[&r("x")]), "\\left|x\\right|"),
        (d("<m:begChr m:val=\"⟨\"/><m:endChr m:val=\"⟩\"/>", &[&r("a"), &r("b")]), "\\left\\langle a\\middle|b\\right\\rangle"),
        (d("<m:begChr m:val=\"{\"/><m:endChr m:val=\"\"/>", &[&r("x")]), "\\left\\{x\\right."),
        (d("<m:begChr m:val=\"⌊\"/><m:endChr m:val=\"⌋\"/>", &[&r("x")]), "\\left\\lfloor x\\right\\rfloor"),
        // functions and limits
        (format!("<m:func><m:fName>{}</m:fName>{}</m:func>", rp("sin"), e(&r("x"))), "\\sin x"),
        (format!("<m:func><m:fName>{}</m:fName>{}</m:func>", rp("cos"), e(&d("", &[&r("2θ")]))), "\\cos\\left(2\\theta\\right)"),
        (format!("<m:func><m:fName>{}</m:fName>{}</m:func>", rp("sgn"), e(&r("x"))), "\\operatorname{sgn} x"),
        (
            format!(
                "<m:func><m:fName><m:limLow><m:e>{}</m:e><m:lim>{}</m:lim></m:limLow></m:fName>{}</m:func>",
                rp("lim"),
                r("n→∞"),
                e(&r("a"))
            ),
            "\\lim_{n\\rightarrow\\infty} a",
        ),
        (format!("<m:limLow><m:e>{}</m:e><m:lim>{}</m:lim></m:limLow>", rp("max"), r("i")), "\\max_{i}"),
        (format!("<m:limUpp><m:e>{}</m:e><m:lim>{}</m:lim></m:limUpp>", r("="), r("def")), "\\overset{def}{=}"),
        (format!("<m:limLow><m:e>{}</m:e><m:lim>{}</m:lim></m:limLow>", r("→"), r("n")), "\\underset{n}{\\rightarrow}"),
        // accents
        (acc("", "x"), "\\hat{x}"),
        (acc("\u{0303}", "ab"), "\\widetilde{ab}"),
        (acc("\u{0303}", "n"), "\\tilde{n}"),
        (acc("\u{0304}", "x"), "\\bar{x}"),
        (acc("\u{0307}", "x"), "\\dot{x}"),
        (acc("\u{0308}", "x"), "\\ddot{x}"),
        (acc("\u{20D7}", "v"), "\\vec{v}"),
        (acc("\u{20D7}", "AB"), "\\overrightarrow{AB}"),
        // bars and group characters
        (format!("<m:bar><m:barPr><m:pos m:val=\"top\"/></m:barPr>{}</m:bar>", e(&r("AB"))), "\\overline{AB}"),
        (format!("<m:bar>{}</m:bar>", e(&r("x"))), "\\overline{x}"),
        (format!("<m:bar><m:barPr><m:pos m:val=\"bot\"/></m:barPr>{}</m:bar>", e(&r("x"))), "\\underline{x}"),
        (format!("<m:groupChr>{}</m:groupChr>", e(&r("a+b"))), "\\underbrace{a+b}"),
        (
            format!("<m:groupChr><m:groupChrPr><m:chr m:val=\"\u{23DE}\"/><m:pos m:val=\"top\"/></m:groupChrPr>{}</m:groupChr>", e(&r("a+b"))),
            "\\overbrace{a+b}",
        ),
        (
            format!("<m:limLow><m:e><m:groupChr>{}</m:groupChr></m:e><m:lim>{}</m:lim></m:limLow>", e(&r("a+b")), r("n")),
            "\\underbrace{a+b}_{n}",
        ),
        (
            format!("<m:groupChr><m:groupChrPr><m:chr m:val=\"→\"/></m:groupChrPr>{}</m:groupChr>", e(&r("f"))),
            "\\xrightarrow{f}",
        ),
        // matrices
        (matrix(&[&["1", "2"], &["3", "4"]]), "\\begin{matrix}\n1 & 2 \\\\\n3 & 4\n\\end{matrix}"),
        (d("", &[&matrix(&[&["a", "b"], &["c", "d"]])]), "\\begin{pmatrix}\na & b \\\\\nc & d\n\\end{pmatrix}"),
        (d("<m:begChr m:val=\"[\"/><m:endChr m:val=\"]\"/>", &[&matrix(&[&["1", "0"]])]), "\\begin{bmatrix}\n1 & 0\n\\end{bmatrix}"),
        (d("<m:begChr m:val=\"|\"/><m:endChr m:val=\"|\"/>", &[&matrix(&[&["a"]])]), "\\begin{vmatrix}\na\n\\end{vmatrix}"),
        (d("", &[&frac("<m:type m:val=\"noBar\"/>", &r("n"), &r("k"))]), "\\binom{n}{k}"),
        // equation arrays and cases
        (format!("<m:eqArr>{}{}</m:eqArr>", e(&r("x&amp;=1")), e(&r("y&amp;=2"))), "\\begin{aligned}\nx&=1 \\\\\ny&=2\n\\end{aligned}"),
        (format!("<m:eqArr>{}{}</m:eqArr>", e(&r("a")), e(&r("b"))), "\\begin{gathered}\na \\\\\nb\n\\end{gathered}"),
        (
            d("<m:begChr m:val=\"{\"/><m:endChr m:val=\"\"/>", &[&format!("<m:eqArr>{}{}</m:eqArr>", e(&r("x,&amp;x&gt;0")), e(&r("-x,&amp;x≤0")))]),
            "\\begin{cases}\nx,&x>0 \\\\\n-x,&x\\leq0\n\\end{cases}",
        ),
        // boxes and phantoms
        (format!("<m:box>{}</m:box>", e(&r("x"))), "x"),
        (
            format!("<m:borderBox>{}</m:borderBox>", e(&format!("{}<m:sSup>{}<m:sup>{}</m:sup></m:sSup>", r("E=m"), e(&r("c")), r("2")))),
            "\\boxed{E=mc^{2}}",
        ),
        (format!("<m:phant><m:phantPr><m:show m:val=\"0\"/></m:phantPr>{}</m:phant>", e(&r("x"))), "\\phantom{x}"),
        // tracked changes inside equations
        (format!("<w:ins>{}</w:ins><w:del>{}</w:del>{}", r("a"), r("b"), r("c")), "ac"),
        // delimiters: comma separator and double brackets
        (d("<m:sepChr m:val=\",\"/>", &[&r("a"), &r("b")]), "\\left(a, b\\right)"),
        (d("<m:begChr m:val=\"⟦\"/><m:endChr m:val=\"⟧\"/>", &[&r("x")]), "\\left[\\!\\left[x\\right]\\!\\right]"),
        // 3-column cases falls back to array
        (
            d("<m:begChr m:val=\"{\"/><m:endChr m:val=\"\"/>", &[&format!("<m:eqArr>{}{}</m:eqArr>", e(&r("a&amp;b&amp;c")), e(&r("d&amp;e&amp;f")))]),
            "\\left\\{\\begin{array}{lll}\na&b&c \\\\\nd&e&f\n\\end{array}\\right.",
        ),
        // degree after superscript, bracketed radical degree, row starting with [
        (format!("<m:sSup>{}<m:sup>{}</m:sup></m:sSup>{}", e(&r("x")), r("2"), r("°")), "x^{2}{}^{\\circ}"),
        (format!("<m:rad><m:deg>{}</m:deg>{}</m:rad>", r("[n]"), e(&r("x"))), "\\sqrt[{[n]}]{x}"),
        (matrix(&[&["a"], &["[1]"], &["*b"]]), "\\begin{matrix}\na \\\\\n{}[1] \\\\\n{}*b\n\\end{matrix}"),
        // a realistic formula
        (
            format!(
                "{}{}",
                r("x="),
                frac(
                    "",
                    &format!("{}<m:rad><m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/>{}</m:rad>", r("-b±"), e(&format!("<m:sSup>{}<m:sup>{}</m:sup></m:sSup>{}", e(&r("b")), r("2"), r("-4ac")))),
                    &r("2a")
                )
            ),
            "x=\\frac{-b\\pm\\sqrt{b^{2}-4ac}}{2a}",
        ),
    ]
}

#[test]
fn omml_constructs() {
    let mut failures = vec![];
    for (xml, expected) in cases() {
        let got = convert_str(&xml).unwrap_or_else(|e| format!("ERROR: {e}"));
        if got != expected {
            failures.push(format!("  input:    {xml}\n  expected: {expected}\n  got:      {got}"));
        }
    }
    assert!(failures.is_empty(), "{} OMML case(s) failed:\n{}", failures.len(), failures.join("\n\n"));
}

#[test]
fn omml_display_blocks() {
    let para = |inner: &str| format!("<m:oMathPara xmlns:m=\"{M_NS}\">{inner}</m:oMathPara>");
    assert_eq!(convert_str(&para(&format!("<m:oMath>{}</m:oMath>", r("x")))).unwrap(), "\\[\nx\n\\]");
    assert_eq!(
        convert_str(&para(&format!("<m:oMath>{}</m:oMath><m:oMath>{}</m:oMath>", r("a=1"), r("b=2")))).unwrap(),
        "\\begin{gather*}\na=1 \\\\\nb=2\n\\end{gather*}"
    );
    assert_eq!(
        convert_str(&para(&format!("<m:oMath><m:eqArr>{}{}</m:eqArr></m:oMath>", e(&r("f&amp;=g")), e(&r("&amp;=h"))))).unwrap(),
        "\\begin{align*}\nf&=g \\\\\n&=h\n\\end{align*}"
    );
}

#[test]
fn unknown_elements_warn_and_keep_text() {
    let xml = format!("<m:oMath xmlns:m=\"{M_NS}\"><m:mystery><m:r><m:t>q</m:t></m:r></m:mystery></m:oMath>");
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let mut warnings = vec![];
    let out = vt_docx::omml2tex::omath_to_latex(doc.root_element(), &mut warnings);
    assert_eq!(out, "q");
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("m:mystery"));
}

#[test]
fn omml_outputs_compile() {
    let mut body = String::new();
    for (xml, _) in cases() {
        let got = convert_str(&xml).unwrap();
        body.push_str(&format!("\\[\n{got}\n\\]\n"));
    }
    let latex = format!(
        "\\documentclass{{article}}\n\\usepackage[T1]{{fontenc}}\n\\usepackage{{amsmath}}\n\\usepackage{{amssymb}}\n\\begin{{document}}\n{body}\\end{{document}}\n"
    );
    let dir = temp_dir("omml");
    assert_compiles(&dir, &latex, "pdflatex");
}
