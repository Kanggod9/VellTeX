//! Reader tests with hand-written Word XML (constructs Pandoc does not produce): localized/custom
//! style ids, numbering.xml lists, merged table cells, footnotes, hyperlinks, page breaks, images,
//! fields, tracked changes, text boxes... Every generated document is also compiled.

mod reader_common;
use reader_common::*;

fn has(latex: &str, needle: &str) {
    assert!(latex.contains(needle), "expected to find:\n{needle}\n--- in ---\n{latex}");
}

fn lacks(latex: &str, needle: &str) {
    assert!(!latex.contains(needle), "did not expect:\n{needle}\n--- in ---\n{latex}");
}

#[test]
fn headings_title_and_custom_style_ids() {
    let body = [
        ps("Titel", "My Report"),
        ps("Untertitel", "A subtitle"),
        ps("berschrift1", "Introduction"),
        p("Body text."),
        ps("MyChapter", "Custom Chapter"),
        format!("<w:p><w:pPr><w:pStyle w:val=\"berschrift2\"/></w:pPr>{}</w:p>", r("<w:b/>", "Bold Sub")),
        "<w:p><w:pPr><w:outlineLvl w:val=\"2\"/></w:pPr><w:r><w:t>Outline three</w:t></w:r></w:p>".to_string(),
        ps("Zitat", "To be or not to be."),
        ps("Zitat", "Second quote paragraph."),
    ]
    .concat();
    let (dir, res) = Docx::new(&body).styles(STANDARD_STYLES).creator("Jane Doe").convert("headings");
    let l = &res.latex;
    has(l, "\\title{My Report \\\\ \\large A subtitle}");
    has(l, "\\author{Jane Doe}");
    has(l, "\\date{}");
    has(l, "\\maketitle");
    has(l, "\\section{Introduction}");
    has(l, "\\section{Custom Chapter}");
    has(l, "\\subsection{Bold Sub}");
    has(l, "\\subsubsection{Outline three}");
    has(l, "\\setcounter{secnumdepth}{0}");
    has(l, "\\begin{quote}\nTo be or not to be.\n\nSecond quote paragraph.\n\\end{quote}");
    lacks(l, "\\textbf");
    lacks(l, "\\textit");
    assert_eq!(res.engine, "pdflatex");
    has(l, "\\usepackage[T1]{fontenc}");
    lacks(l, "graphicx");
    lacks(l, "hyperref");
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn bullet_and_numbered_nested_lists() {
    let body = [
        li(1, 0, "Apple"),
        li(1, 1, "Green"),
        li(1, 0, "Banana"),
        p("Interlude"),
        li(2, 0, "First"),
        li(2, 1, "Sub a"),
        li(2, 1, "Sub b"),
        li(2, 2, "Deep"),
        li(2, 0, "Second"),
        ps("ListParagraph", "Continuation of second."),
        p("A normal paragraph interrupts."),
        li(2, 0, "Third"),
        li(3, 0, "Roman five"),
        li(4, 0, "Restart"),
        li(2, 3, "Jump to level four"),
    ]
    .concat();
    let (dir, res) = Docx::new(&body)
        .styles(STANDARD_STYLES)
        .numbering(STANDARD_NUMBERING)
        .convert("lists");
    let l = &res.latex;
    has(l, "\\begin{itemize}\n\\item Apple\n\\begin{itemize}\n\\item Green\n\\end{itemize}\n\\item Banana\n\\end{itemize}");
    has(l, "\\begin{enumerate}\n\\item First\n\\begin{enumerate}[label=\\alph*)]\n\\item Sub a\n\\item Sub b\n\\begin{enumerate}\n\\item Deep\n\\end{enumerate}\n\\end{enumerate}\n\\item Second\n\nContinuation of second.\n\\end{enumerate}");
    has(l, "\\begin{enumerate}[start=3]\n\\item Third\n\\end{enumerate}");
    has(l, "\\begin{enumerate}[label=\\Roman*., start=5]\n\\item Roman five\n\\end{enumerate}");
    has(l, "\\usepackage{enumitem}");
    // restarted numbering, then a jump from level 1 to level 4: the intermediate levels get empty
    // items so LaTeX does not complain
    has(l, "\\begin{enumerate}\n\\item Restart\n\\begin{enumerate}[label=\\alph*)]\n\\item[]\n\\begin{enumerate}\n\\item[]\n\\begin{enumerate}\n\\item Jump to level four\n\\end{enumerate}");
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn merged_table_cells_and_caption() {
    let cell = |props: &str, text: &str| format!("<w:tc><w:tcPr>{props}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>");
    let table = format!(
        "<w:tbl><w:tblPr><w:tblLook w:firstRow=\"1\"/></w:tblPr><w:tblGrid><w:gridCol w:w=\"2000\"/><w:gridCol w:w=\"2000\"/><w:gridCol w:w=\"2000\"/></w:tblGrid>\
<w:tr><w:trPr><w:tblHeader/></w:trPr>{}{}</w:tr>\
<w:tr>{}{}{}</w:tr>\
<w:tr>{}{}{}</w:tr>\
<w:tr><w:trPr><w:gridBefore w:val=\"1\"/></w:trPr>{}{}</w:tr></w:tbl>",
        cell("<w:gridSpan w:val=\"2\"/>", "Header AB"),
        cell("", "C"),
        cell("<w:vMerge w:val=\"restart\"/>", "Tall"),
        cell("", "x"),
        cell("", "y"),
        cell("<w:vMerge/>", ""),
        cell("", "z"),
        cell("", "w &amp; v"),
        cell("", "after gap"),
        cell("", "end"),
    );
    let body = [ps("Beschriftung", "Table 1: Merged cells"), table, p("After the table.")].concat();
    let (dir, res) = Docx::new(&body).styles(STANDARD_STYLES).convert("tables");
    let l = &res.latex;
    has(l, "\\begin{table}[htbp]\n\\centering\n\\caption{Merged cells}\n\\begin{tabular}{lll}\n\\toprule\n\\multicolumn{2}{c}{Header AB} & C \\\\\n\\midrule\n\\multirow{2}{*}{Tall} & x & y \\\\\n & z & w \\& v \\\\\n & after gap & end \\\\\n\\bottomrule\n\\end{tabular}\n\\end{table}");
    has(l, "\\usepackage{booktabs}");
    has(l, "\\usepackage{multirow}");
    lacks(l, "Table 1:");
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn long_cell_text_uses_paragraph_columns() {
    let long = "This cell contains quite a lot of text so that it would not fit in a narrow column at all.";
    let table = format!(
        "<w:tbl><w:tblGrid><w:gridCol w:w=\"3000\"/><w:gridCol w:w=\"6000\"/></w:tblGrid>\
<w:tr><w:tc><w:p><w:r><w:t>Key</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>{long}</w:t></w:r></w:p><w:p><w:r><w:t>Second para</w:t></w:r><w:r><w:br/><w:t>after break</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"
    );
    let (dir, res) = Docx::new(&table).convert("ptable");
    let l = &res.latex;
    has(l, "\\begin{tabular}{p{0.3\\linewidth}p{0.6\\linewidth}}");
    has(l, "\\par Second para\\newline after break");
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn footnotes_links_breaks_and_run_formatting() {
    let body = [
        format!(
            "<w:p>{}<w:r><w:rPr><w:rStyle w:val=\"Funotenzeichen\"/></w:rPr><w:footnoteReference w:id=\"1\"/></w:r>{}\
<w:hyperlink r:id=\"rIdL\"><w:r><w:rPr><w:rStyle w:val=\"Hyperlink\"/></w:rPr><w:t>our site</w:t></w:r></w:hyperlink>{}{}{}{}{}{}{}{}{}</w:p>",
            r("", "See"),
            r("", " and visit "),
            r("", ". Mixed: "),
            r("<w:b/><w:i/>", "bold italic"),
            r("<w:b/>", " ab"),
            r("<w:b/>", "cd "),
            r("<w:strike/>", "gone"),
            r("<w:vertAlign w:val=\"superscript\"/>", "2"),
            r("<w:smallCaps/>", "Small"),
            r("<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\"/>", "code_x"),
            r("<w:u w:val=\"single\"/>", "under"),
        ),
        "<w:p><w:r><w:t>Line one</w:t></w:r><w:r><w:br/></w:r><w:r><w:t>Line two</w:t></w:r></w:p>".to_string(),
        "<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>".to_string(),
        "<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> HYPERLINK \"https://field.example/x\" </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:rPr><w:rStyle w:val=\"Hyperlink\"/></w:rPr><w:t>field link</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r><w:r><w:t xml:space=\"preserve\"> and an </w:t></w:r><w:hyperlink w:anchor=\"_Toc1\"><w:r><w:t>internal link</w:t></w:r></w:hyperlink><w:r><w:t>.</w:t></w:r></w:p>".to_string(),
        "<w:p><w:r><w:t>Endnote here</w:t></w:r><w:r><w:endnoteReference w:id=\"2\"/></w:r></w:p>".to_string(),
    ]
    .concat();
    let notes = "<w:footnote w:id=\"1\"><w:p><w:r><w:rPr><w:rStyle w:val=\"Funotenzeichen\"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space=\"preserve\"> A note with 50% &amp; more.</w:t></w:r></w:p></w:footnote>";
    let endnotes = "<w:endnote w:id=\"2\"><w:p><w:r><w:endnoteRef/></w:r><w:r><w:t xml:space=\"preserve\"> The end.</w:t></w:r></w:p></w:endnote>";
    let (dir, res) = Docx::new(&body)
        .styles(STANDARD_STYLES)
        .footnotes(notes)
        .endnotes(endnotes)
        .link("rIdL", "https://example.com/a?b=1&c=2#frag")
        .convert("inline");
    let l = &res.latex;
    has(l, "See\\footnote{A note with 50\\% \\& more.} and visit \\href{https://example.com/a?b=1\\&c=2\\#frag}{our site}.");
    has(l, "\\textbf{\\textit{bold italic}} \\textbf{abcd} \\sout{gone}\\textsuperscript{2}\\textsc{Small}\\texttt{code\\_x}\\uline{under}");
    has(l, "Line one\\\\\nLine two");
    has(l, "\\newpage");
    has(l, "\\href{https://field.example/x}{field link} and an internal link.");
    has(l, "Endnote here\\footnote{The end.}");
    has(l, "\\usepackage[normalem]{ulem}");
    has(l, "hyperref");
    assert!(res.warnings.iter().any(|w| w.contains("Endnotes")));
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn images_with_extent_caption_and_unsupported_format() {
    let body = [
        format!("<w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr>{}</w:p>", inline_image("rIdImg", 2743200, 2743200)),
        ps("Beschriftung", "Figure 1: A single pixel"),
        format!("<w:p>{}</w:p>", inline_image("rIdImg", 9144000, 914400)),
        format!("<w:p><w:r><w:t>Inline </w:t></w:r>{}<w:r><w:t> metafile.</w:t></w:r></w:p>", inline_image("rIdEmf", 914400, 914400)),
    ]
    .concat();
    let (dir, res) = Docx::new(&body)
        .styles(STANDARD_STYLES)
        .image("rIdImg", "image1.png", PNG_1X1)
        .image("rIdEmf", "image2.emf", b"not really an emf")
        .convert("images");
    let l = &res.latex;
    has(l, "\\begin{figure}[htbp]\n\\centering\n\\includegraphics[width=0.46\\linewidth]{figures/image1.png}\n\\caption{A single pixel}\n\\end{figure}");
    has(l, "\\includegraphics[width=\\linewidth]{figures/image1.png}");
    has(l, "\\fbox{\\texttt{figures/image2.emf}}");
    has(l, "\\usepackage{graphicx}");
    assert_eq!(res.images, vec!["figures/image1.png".to_string(), "figures/image2.emf".to_string()]);
    assert!(dir.join("figures").join("image1.png").is_file());
    assert!(dir.join("figures").join("image2.emf").is_file());
    assert!(res.warnings.iter().any(|w| w.contains("EMF")));
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn legacy_vml_images_and_ole_objects() {
    let body = [
        "<w:p><w:r><w:pict><v:shape style=\"width:117pt;height:50pt\"><v:imagedata r:id=\"rIdV\" o:title=\"\"/></v:shape></w:pict></w:r></w:p>",
        "<w:p><w:r><w:t xml:space=\"preserve\">Old equation: </w:t></w:r><w:r><w:object><v:shape style=\"width:36pt;height:18pt\"><v:imagedata r:id=\"rIdV\"/></v:shape><o:OLEObject Type=\"Embed\" ProgID=\"Equation.3\" r:id=\"rIdOle\"/></w:object></w:r></w:p>",
    ]
    .concat();
    let (dir, res) = Docx::new(&body).image("rIdV", "image9.png", PNG_1X1).convert("vml");
    let l = &res.latex;
    // 117pt = 1.625in of a 6.5in text width
    has(l, "\\includegraphics[width=0.25\\linewidth]{figures/image9.png}");
    has(l, "Old equation: \\includegraphics[width=0.08\\linewidth]{figures/image9.png}");
    assert_eq!(res.images, vec!["figures/image9.png".to_string()]);
    assert!(res.warnings.iter().any(|w| w.contains("Equation Editor")));
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn deeply_nested_equation_does_not_crash() {
    let mut inner = "<m:r><m:t>x</m:t></m:r>".to_string();
    for _ in 0..300 {
        inner = format!("<m:sSup><m:e>{inner}</m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup>");
    }
    let body = format!("<w:p><m:oMath>{inner}</m:oMath></w:p>");
    let (_, res) = Docx::new(&body).convert("deepmath");
    assert!(res.warnings.iter().any(|w| w.contains("nested too deeply")));
}

#[test]
fn fields_tracked_changes_hidden_text_and_toc() {
    let body = [
        "<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val=\"Table of Contents\"/></w:docPartObj></w:sdtPr><w:sdtContent>\
<w:p><w:r><w:t>Contents</w:t></w:r></w:p><w:p><w:r><w:t>Introduction ..... 1</w:t></w:r></w:p></w:sdtContent></w:sdt>"
            .to_string(),
        "<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText> TOC \\o \"1-3\" </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>Old entry 1</w:t></w:r></w:p>\
<w:p><w:r><w:t>Old entry 2</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>"
            .to_string(),
        "<w:p><w:r><w:t xml:space=\"preserve\">Kept </w:t></w:r><w:ins w:id=\"1\" w:author=\"A\"><w:r><w:t xml:space=\"preserve\">inserted </w:t></w:r></w:ins><w:del w:id=\"2\" w:author=\"A\"><w:r><w:delText>deleted </w:delText></w:r></w:del><w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden </w:t></w:r><w:r><w:t>text.</w:t></w:r></w:p>".to_string(),
        "<w:p><w:r><w:t xml:space=\"preserve\">See page </w:t></w:r><w:fldSimple w:instr=\" PAGEREF _Ref1 \\h \"><w:r><w:t>7</w:t></w:r></w:fldSimple><w:r><w:t xml:space=\"preserve\"> and section </w:t></w:r><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText> REF _Ref2 \\r </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>2.1</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r><w:r><w:t>.</w:t></w:r><w:commentRangeStart w:id=\"0\"/><w:bookmarkStart w:id=\"5\" w:name=\"x\"/><w:bookmarkEnd w:id=\"5\"/></w:p>".to_string(),
    ]
    .concat();
    let (dir, res) = Docx::new(&body).convert("fields");
    let l = &res.latex;
    has(l, "\\tableofcontents");
    assert_eq!(l.matches("\\tableofcontents").count(), 1);
    lacks(l, "Old entry");
    lacks(l, "Introduction ..... 1");
    has(l, "Kept inserted text.");
    lacks(l, "deleted");
    lacks(l, "hidden");
    has(l, "See page 7 and section 2.1.");
    assert!(res.warnings.iter().any(|w| w.contains("tracked changes")));
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn equations_in_body() {
    let body = format!(
        "<w:p><w:r><w:t xml:space=\"preserve\">Inline </w:t></w:r><m:oMath><m:sSup><m:e><m:r><m:t>x</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup></m:oMath><w:r><w:t xml:space=\"preserve\"> and display:</w:t></w:r></w:p>\
<w:p><m:oMathPara><m:oMath><m:f><m:num><m:r><m:t>a</m:t></m:r></m:num><m:den><m:r><m:t>b</m:t></m:r></m:den></m:f><m:r><m:t>≤∞</m:t></m:r></m:oMath></m:oMathPara></w:p>\
<w:p><m:oMathPara><m:oMath><m:eqArr><m:e><m:r><m:t>x&amp;=1</m:t></m:r></m:e><m:e><m:r><m:t>y&amp;=2</m:t></m:r></m:e></m:eqArr></m:oMath></m:oMathPara></w:p>"
    );
    let (dir, res) = Docx::new(&body).convert("math");
    let l = &res.latex;
    has(l, "Inline $x^{2}$ and display:");
    has(l, "\\[\n\\frac{a}{b}\\leq\\infty\n\\]");
    has(l, "\\begin{align*}\nx&=1 \\\\\ny&=2\n\\end{align*}");
    has(l, "\\usepackage{amsmath}");
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn text_boxes_code_specials_and_alignment() {
    let body = [
        "<w:p><w:r><w:t>Anchor paragraph.</w:t></w:r><w:r><mc:AlternateContent><mc:Choice Requires=\"wps\"><w:drawing><wp:anchor><wp:extent cx=\"914400\" cy=\"914400\"/><a:graphic><a:graphicData uri=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\"><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>Inside the box</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Inside the box</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>".to_string(),
        ps("Code", "fn main() { let x = 1 % 2; }"),
        "<w:p><w:pPr><w:pStyle w:val=\"Code\"/></w:pPr><w:r><w:t>second</w:t></w:r><w:r><w:tab/><w:t>line</w:t></w:r></w:p>".to_string(),
        p("Specials: # $ % &amp; _ { } ~ ^ \\ “smart” ‘quotes’ – — … café ½ Ωmega αβγ ≤ → x² naïve"),
        "<w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr><w:r><w:t>Centered</w:t></w:r></w:p>".to_string(),
        "<w:p><w:pPr><w:jc w:val=\"right\"/></w:pPr><w:r><w:t>[Right]</w:t></w:r></w:p>".to_string(),
        "<w:p><w:r><w:sym w:font=\"Symbol\" w:char=\"F061\"/><w:t xml:space=\"preserve\"> symbol</w:t></w:r></w:p>".to_string(),
        "<w:p></w:p><w:p><w:r><w:t xml:space=\"preserve\">   </w:t></w:r></w:p>".to_string(),
    ]
    .concat();
    let (dir, res) = Docx::new(&body).styles(STANDARD_STYLES).convert("misc");
    let l = &res.latex;
    has(l, "Anchor paragraph.\n\nInside the box");
    assert_eq!(l.matches("Inside the box").count(), 1);
    assert!(res.warnings.iter().any(|w| w.contains("Text boxes")));
    has(l, "\\begin{verbatim}\nfn main() { let x = 1 % 2; }\nsecond\tline\n\\end{verbatim}");
    has(l, "Specials: \\# \\$ \\% \\& \\_ \\{ \\} \\textasciitilde{} \\textasciicircum{} \\textbackslash{} ``smart'' `quotes' -- --- \\ldots{} café ½ $\\Omega$mega $\\alpha\\beta\\gamma$ $\\leq$ → x² naïve");
    has(l, "\\begin{center}\nCentered\n\\end{center}");
    has(l, "\\begin{flushright}\n[Right]\n\\end{flushright}");
    has(l, "$\\alpha$ symbol");
    assert_eq!(res.engine, "pdflatex");
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn non_latin_scripts_switch_to_xelatex() {
    let (dir, res) = Docx::new(&p("Привет, мир — Grüße")).convert("cyrillic");
    assert_eq!(res.engine, "xelatex");
    has(&res.latex, "\\usepackage{fontspec}");
    assert_compiles(&dir, &res.latex, &res.engine);

    let (dir, res) = Docx::new(&[p("中文段落，包含标点。"), ps("berschrift1", "第一章")].concat())
        .styles(STANDARD_STYLES)
        .convert("cjk-hand");
    assert_eq!(res.engine, "xelatex");
    has(&res.latex, "ctex");
    has(&res.latex, "\\section{第一章}");
    assert_compiles(&dir, &res.latex, &res.engine);
}

#[test]
fn corrupt_inputs_are_errors_not_panics() {
    let dir = temp_dir("corrupt");
    let not_zip = dir.join("bad.docx");
    std::fs::write(&not_zip, b"this is not a zip file").unwrap();
    assert!(vt_docx::docx_to_latex(&not_zip, &dir, "figures").is_err());

    // a zip without word/document.xml
    let empty = dir.join("empty.docx");
    {
        use std::io::Write;
        let f = std::fs::File::create(&empty).unwrap();
        let mut z = zip::ZipWriter::new(f);
        z.start_file("hello.txt", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"hi").unwrap();
        z.finish().unwrap();
    }
    assert!(vt_docx::docx_to_latex(&empty, &dir, "figures").is_err());

    // malformed XML in document.xml
    let mut d = Docx::new("<w:p><w:r><w:t>unclosed");
    d.body.push_str("</w:p>");
    let bad_xml = dir.join("badxml.docx");
    d.write(&bad_xml);
    assert!(vt_docx::docx_to_latex(&bad_xml, &dir, "figures").is_err());

    // missing styles/numbering/footnotes and dangling references are tolerated
    let body = format!("{}{}<w:p><w:r><w:footnoteReference w:id=\"9\"/></w:r></w:p>", li(7, 0, "No numbering part"), format!("<w:p>{}</w:p>", inline_image("rIdNope", 1, 1)));
    let (_, res) = Docx::new(&body).convert("dangling");
    assert!(res.latex.contains("No numbering part"));
    assert!(res.warnings.iter().any(|w| w.contains("missing footnote")));
}

#[test]
fn large_document_converts_quickly() {
    let mut body = String::new();
    for i in 0..1500 {
        body.push_str(&ps("berschrift2", &format!("Section {i}")));
        body.push_str(&format!(
            "<w:p>{}{}{}</w:p>",
            r("", "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore "),
            r("<w:b/>", "et dolore magna"),
            r("", " aliqua. Ut enim ad minim veniam &amp; quis nostrud exercitation ullamco laboris.")
        ));
        body.push_str(&li(2, 0, "item"));
    }
    let t = std::time::Instant::now();
    let (_, res) = Docx::new(&body).styles(STANDARD_STYLES).numbering(STANDARD_NUMBERING).convert("large");
    let el = t.elapsed();
    eprintln!("converted {} bytes of LaTeX in {el:?}", res.latex.len());
    assert!(res.latex.contains("Section 1499"));
    // generous bound: debug builds are much slower than release
    assert!(el.as_secs_f64() < 10.0, "took {el:?}");
}

#[test]
fn security_media_dir_traversal_and_non_image_drop() {
    let dir = temp_dir("sec-media");
    let docx_path = dir.join("sec.docx");
    let mut d = Docx::new(&format!(
        "<w:p>{}{}{}{}{}</w:p>",
        inline_image("rIdBadExt", 914400, 914400),
        inline_image("rIdBadType", 914400, 914400),
        inline_image("rIdCon", 914400, 914400),
        inline_image("rIdDot", 914400, 914400),
        inline_image("rIdOk", 914400, 914400),
    ));
    // Non-image extension with image reltype -> MUST NOT be written
    d.rels.push(("rIdBadExt".into(), "image".into(), "media/evil.exe".into(), false));
    d.media.push(("evil.exe".into(), b"MZevil".to_vec()));
    // Non-image reltype with .png extension -> MUST NOT be written
    d.rels.push(("rIdBadType".into(), "customXml".into(), "media/fake.png".into(), false));
    d.media.push(("fake.png".into(), PNG_1X1.to_vec()));
    // Windows reserved device stem -> prefixed safely
    d = d.image("rIdCon", "CON.png", PNG_1X1);
    // Leading-dot filename -> keeps .png extension
    d = d.image("rIdDot", ".png", PNG_1X1);
    d = d.image("rIdOk", "ok.png", PNG_1X1);
    d.write(&docx_path);

    // Path traversal / drive prefix in media_dir rejected
    assert!(vt_docx::docx_to_latex(&docx_path, &dir, "../escape").is_err());
    assert!(vt_docx::docx_to_latex(&docx_path, &dir, "C:/evil").is_err());
    assert!(vt_docx::docx_to_latex(&docx_path, &dir, ".").is_err());

    // Dot in media_dir works cleanly with extension extraction
    let res = vt_docx::docx_to_latex(&docx_path, &dir, "my.figs").unwrap();
    let figs = dir.join("my.figs");
    assert!(!figs.join("evil.exe").exists(), "evil.exe must never be written");
    assert!(!figs.join("fake.png").exists(), "non-image reltype must never be written");
    assert!(figs.join("img_CON.png").is_file(), "CON.png should be prefixed to img_CON.png");
    assert!(figs.join("image2.png").is_file(), ".png should become image2.png");
    assert!(figs.join("ok.png").is_file());
    has(&res.latex, "\\includegraphics[");
    has(&res.latex, "{my.figs/img_CON.png}");
    has(&res.latex, "{my.figs/image2.png}");
    assert_compiles(&dir, &res.latex, &res.engine);
}

#[test]
fn crash_guards_deep_nesting_huge_grid_and_numbering() {
    // 1. Deeply nested inline wrappers (>200 levels) must not stack overflow
    let mut nested = "<w:r><w:t>deep</w:t></w:r>".to_string();
    for _ in 0..220 {
        nested = format!("<w:ins w:id=\"1\"><w:smartTag>{nested}</w:smartTag></w:ins>");
    }
    // 2. Huge gridSpan / gridBefore / gridAfter must not OOM or overflow
    let huge_tbl = "<w:tbl><w:tr><w:trPr><w:gridBefore w:val=\"999999999\"/><w:gridAfter w:val=\"999999999\"/></w:trPr>\
        <w:tc><w:tcPr><w:gridSpan w:val=\"1000000000\"/></w:tcPr><w:p><w:r><w:t>ok</w:t></w:r></w:p></w:tc></w:tr></w:tbl>";
    // 3. Untrusted huge numbering start and ilvl must not OOM/overflow
    let huge_num = r#"
        <w:abstractNum w:abstractNumId="9">
          <w:lvl w:ilvl="0"><w:start w:val="4294967294"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="%1."/></w:lvl>
          <w:lvl w:ilvl="1"><w:start w:val="4294967294"/><w:numFmt w:val="upperLetter"/><w:lvlText w:val="%2."/></w:lvl>
        </w:abstractNum>
        <w:num w:numId="9"><w:abstractNumId w:val="9"/></w:num>
    "#;
    let body = format!(
        "<w:p>{nested}</w:p>{huge_tbl}{}{}",
        li(9, 0, "huge roman"),
        li(9, 999999, "huge ilvl"),
    );
    let (_, res) = Docx::new(&body).styles(STANDARD_STYLES).numbering(huge_num).convert("guards");
    assert!(res.latex.contains("huge roman"));
    assert!(res.warnings.iter().any(|w| w.contains("nesting is too deep")));
    assert!(res.warnings.iter().any(|w| w.contains("columns were truncated")));
}

#[test]
fn footnotes_rels_nested_toc_skip_fields_and_minor_fixes() {
    use std::io::Write;
    let dir = temp_dir("fn-rels");
    let docx_path = dir.join("fn.docx");
    let f = std::fs::File::create(&docx_path).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut put = |name: &str, data: &[u8]| {
        z.start_file(name, opt).unwrap();
        z.write_all(data).unwrap();
    };
    put(
        "_rels/.rels",
        br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
    );
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="{W_NS}" xmlns:r="{R_NS}"><w:body>
        <w:p><w:r><w:t>Doc link: </w:t></w:r><w:hyperlink r:id="rId1"><w:r><w:t>main</w:t></w:r></w:hyperlink><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
        <w:sdt><w:sdtPr/><w:sdtContent>
          <w:p><w:r><w:t>Outer SDT kept</w:t></w:r></w:p>
          <w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr><w:sdtContent><w:p><w:r><w:t>TOC inner</w:t></w:r></w:p></w:sdtContent></w:sdt>
        </w:sdtContent></w:sdt>
        <w:p><w:pPr><w:pStyle w:val="TOCHeading"/></w:pPr><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> REF _x </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Heading</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
        <w:p><w:r><w:t>After skipped heading.</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Code"/></w:pPr><w:r><w:t>\maketitle in verbatim</w:t></w:r></w:p>
        <w:p><w:r><w:rPr><w:vanish/></w:rPr><w:noBreakHyphen/><w:sym w:font="Symbol" w:char="F061"/><w:footnoteReference w:id="1"/></w:r><w:r><w:t>Visible</w:t></w:r></w:p>
        <w:p><w:pPr><w:numPr><w:ilvl w:val="2"/><w:numId w:val="5"/></w:numPr></w:pPr><w:r><w:t>Override without base</w:t></w:r></w:p>
        </w:body></w:document>"#
    );
    put("word/document.xml", doc.as_bytes());
    put(
        "word/_rels/document.xml.rels",
        br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
        <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://doc.example/" TargetMode="External"/>
        <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>
        <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
        <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>
        </Relationships>"#,
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{W_NS}">
        <w:style w:type="paragraph" w:styleId="TOCHeading"><w:name w:val="TOC Heading"/></w:style>
        <w:style w:type="paragraph" w:styleId="Code"><w:name w:val="Code"/></w:style>
        </w:styles>"#
    );
    put("word/styles.xml", styles.as_bytes());
    let num = format!(
        r#"<w:numbering xmlns:w="{W_NS}">
        <w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
        <w:num w:numId="5"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="2"><w:lvl w:ilvl="2"><w:start w:val="3"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%3)"/></w:lvl></w:lvlOverride></w:num>
        </w:numbering>"#
    );
    put("word/numbering.xml", num.as_bytes());
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{W_NS}" xmlns:r="{R_NS}"><w:footnote w:id="1"><w:p><w:hyperlink r:id="rId1"><w:r><w:t>fnlink</w:t></w:r></w:hyperlink></w:p></w:footnote></w:footnotes>"#
    );
    put("word/footnotes.xml", footnotes.as_bytes());
    // Same rId1 in footnotes.xml.rels points to a DIFFERENT URL!
    put(
        "word/_rels/footnotes.xml.rels",
        br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
        <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://footnote.example/" TargetMode="External"/>
        </Relationships>"#,
    );
    z.finish().unwrap();

    let res = vt_docx::docx_to_latex(&docx_path, &dir, "figures").unwrap();
    let l = &res.latex;
    has(l, "\\href{https://doc.example/}{main}");
    has(l, "\\footnote{\\href{https://footnote.example/}{fnlink}}");
    has(l, "Outer SDT kept");
    has(l, "\\tableofcontents");
    lacks(l, "TOC inner");
    has(l, "After skipped heading.");
    lacks(l, "\\title{");
    // Hidden vanish elements did not leak alpha or extra footnote
    assert_eq!(l.matches("\\footnote{").count(), 1);
    lacks(l, "\\alpha");
    has(l, "Visible");
    // lvlOverride without base worked
    has(l, "start=3");
    has(l, "Override without base");
    assert_compiles(&dir, l, &res.engine);
}

#[test]
fn latex_correctness_rows_brackets_links_alt_longtable_captions() {
    // 1. Multi-line title starting with [2] and cross-run quote
    let title_p = [
        ps("Titel", "Line one"),
        ps("Titel", "[Line two]"),
        format!("<w:p>{}{}{}</w:p>", r("<w:i/>", "hello"), r("", "\""), r("<w:u w:val=\"single\"/><w:strike/>", " both")),
    ]
    .concat();
    // 2. Heading with ']' and footnote -> short title wrapped in {...}
    let heading_p = "<w:p><w:pPr><w:pStyle w:val=\"berschrift1\"/></w:pPr><w:r><w:t>Section [A]</w:t></w:r><w:r><w:footnoteReference w:id=\"1\"/></w:r></w:p>";
    // 3. Formatted caption + table with row starting with [1] and *note + URL with &_~$ in cell
    let cap_p = "<w:p><w:pPr><w:pStyle w:val=\"Beschriftung\"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Table 1:</w:t></w:r><w:r><w:t xml:space=\"preserve\"> Formatted cap</w:t></w:r></w:p>";
    let small_tbl = "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>[1]</w:t></w:r></w:p></w:tc><w:tc><w:p><w:hyperlink r:id=\"rIdU\"><w:r><w:t>u</w:t></w:r></w:hyperlink></w:p></w:tc></w:tr>\
        <w:tr><w:tc><w:p><w:r><w:t>*star</w:t></w:r></w:p></w:tc><w:tc><w:p><w:hyperlink r:id=\"rIdUnsafe\"><w:r><w:t>nohref</w:t></w:r></w:hyperlink></w:p></w:tc></w:tr></w:tbl>";
    // 4. Table with vMerge spanning row 0..1 must not be split by \midrule
    let vmerge_tbl = "<w:tbl><w:tr><w:tc><w:tcPr><w:vMerge w:val=\"restart\"/></w:tcPr><w:p><w:r><w:t>Span</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>r1</w:t></w:r></w:p></w:tc></w:tr>\
        <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>r2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>";
    // 5. Drawing with inner mc:AlternateContent Choice + Fallback blips must not duplicate
    let alt_draw = "<w:p><w:r><w:drawing><wp:inline><wp:extent cx=\"914400\" cy=\"914400\"/>\
        <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:blipFill>\
        <mc:AlternateContent><mc:Choice Requires=\"a14\"><a:blip r:embed=\"rIdImg\"/></mc:Choice><mc:Fallback><a:blip r:embed=\"rIdImg\"/></mc:Fallback></mc:AlternateContent>\
        </pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>";
    // 6. 32-row longtable with caption + header -> emits \endfirsthead and \endhead
    let mut lt_rows = String::from("<w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:p><w:r><w:t>Col</w:t></w:r></w:p></w:tc></w:tr>");
    for k in 1..=31 {
        lt_rows.push_str(&format!("<w:tr><w:tc><w:p><w:r><w:t>Row {k}</w:t></w:r></w:p></w:tc></w:tr>"));
    }
    let long_cap = ps("Beschriftung", "Table 2: Long table");
    let long_tbl = format!("<w:tbl>{lt_rows}</w:tbl>");
    // 7. List with bracket label [%1]
    let bracket_num = r#"
        <w:abstractNum w:abstractNumId="7"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="[%1]"/></w:lvl></w:abstractNum>
        <w:num w:numId="7"><w:abstractNumId w:val="7"/></w:num>
    "#;
    let body = format!("{title_p}{heading_p}{cap_p}{small_tbl}{vmerge_tbl}{alt_draw}{long_cap}{long_tbl}{}", li(7, 0, "Bracketed"));
    let notes = "<w:footnote w:id=\"1\"><w:p><w:r><w:t>fn</w:t></w:r></w:p></w:footnote>";
    let (dir, res) = Docx::new(&body)
        .styles(STANDARD_STYLES)
        .numbering(bracket_num)
        .footnotes(notes)
        .link("rIdU", "https://example.com/a_b?x=1&y=2$z~w")
        .link("rIdUnsafe", "run:calc.exe")
        .image("rIdImg", "once.png", PNG_1X1)
        .convert("correctness");
    let l = &res.latex;
    has(l, "\\title{Line one \\\\ {}[Line two]}");
    has(l, "\\textit{hello}''");
    has(l, "\\uline{\\mbox{\\sout{both}}}");
    has(l, "\\section[{Section [A]}]{Section [A]\\footnote{fn}}");
    has(l, "\\caption{Formatted cap}");
    lacks(l, "Table 1:");
    has(l, "{}[1] & \\href{https://example.com/a\\_b?x=1\\&y=2\\%24z\\~w}{u} \\\\");
    has(l, "{}*star & nohref \\\\");
    lacks(l, "run:calc.exe");
    has(l, "\\multirow{2}{*}{Span}");
    assert_eq!(l.matches("figures/once.png").count(), 1, "AlternateContent must not duplicate image");
    has(l, "\\endfirsthead\n\\toprule\nCol \\\\\n\\midrule\n\\endhead");
    assert_eq!(l.matches("\\caption{Long table}").count(), 1);
    has(l, "\\begin{enumerate}[label={[\\arabic*]}]");
    assert_compiles(&dir, l, &res.engine);
}
