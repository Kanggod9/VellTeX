//! Integration tests for the built-in LaTeX -> DOCX writer: package validity and Pandoc read-back.

use vt_docx::{latex_to_docx, ExportInput};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/writer");

fn pandoc() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tools/pandoc/pandoc.exe");
    p.is_file().then_some(p)
}

fn tmp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vt-docx-writer-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

// ---- a tiny valid PNG (stored deflate) -------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, ty: &[u8], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let mut c = ty.to_vec();
    c.extend(data);
    out.extend(&c);
    out.extend(crc32(&c).to_be_bytes());
}

/// RGB PNG of the given size with a pHYs chunk (dpi).
pub fn png(w: u32, h: u32, dpi: u32) -> Vec<u8> {
    let mut raw = Vec::new();
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            raw.extend([(x * 40) as u8, (y * 60) as u8, 128]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (k, b) in blocks.iter().enumerate() {
        z.push(if k + 1 == blocks.len() { 1 } else { 0 });
        let len = b.len() as u16;
        z.extend(len.to_le_bytes());
        z.extend((!len).to_le_bytes());
        z.extend(*b);
    }
    z.extend(adler32(&raw).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    let ppm = (dpi as f64 / 0.0254).round() as u32;
    let mut phys = Vec::new();
    phys.extend(ppm.to_be_bytes());
    phys.extend(ppm.to_be_bytes());
    phys.push(1);
    chunk(&mut out, b"pHYs", &phys);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

// ---- package inspection --------------------------------------------------------------------

struct Pkg {
    files: HashMap<String, Vec<u8>>,
}

impl Pkg {
    fn open(p: &Path) -> Pkg {
        let f = std::fs::File::open(p).unwrap();
        let mut z = zip::ZipArchive::new(f).unwrap();
        let mut files = HashMap::new();
        for k in 0..z.len() {
            let mut e = z.by_index(k).unwrap();
            let mut v = Vec::new();
            e.read_to_end(&mut v).unwrap();
            files.insert(e.name().unwrap().to_string(), v);
        }
        Pkg { files }
    }

    fn text(&self, name: &str) -> String {
        String::from_utf8(self.files.get(name).unwrap_or_else(|| panic!("missing part {name}")).clone()).unwrap()
    }

    /// Validate: required parts, well-formed XML, content types, relationship targets and r:ids.
    fn validate(&self) {
        for req in [
            "[Content_Types].xml",
            "_rels/.rels",
            "word/document.xml",
            "word/_rels/document.xml.rels",
            "word/styles.xml",
            "word/numbering.xml",
            "word/footnotes.xml",
            "word/settings.xml",
            "docProps/core.xml",
        ] {
            assert!(self.files.contains_key(req), "missing {req}");
        }
        for (name, data) in &self.files {
            if name.ends_with(".xml") || name.ends_with(".rels") {
                let s = std::str::from_utf8(data).unwrap_or_else(|_| panic!("{name} is not UTF-8"));
                if let Err(e) = roxmltree::Document::parse(s) {
                    panic!("{name} is not well-formed: {e}");
                }
            }
        }
        // content types: every part has a Default (by extension) or an Override
        let ct = self.text("[Content_Types].xml");
        let ctd = roxmltree::Document::parse(&ct).unwrap();
        let mut defaults = HashSet::new();
        let mut overrides = HashSet::new();
        for n in ctd.descendants() {
            match n.tag_name().name() {
                "Default" => {
                    defaults.insert(n.attribute("Extension").unwrap().to_lowercase());
                }
                "Override" => {
                    let p = n.attribute("PartName").unwrap().trim_start_matches('/').to_string();
                    assert!(self.files.contains_key(&p), "override for missing part {p}");
                    overrides.insert(p);
                }
                _ => {}
            }
        }
        for name in self.files.keys() {
            let ext = name.rsplit('.').next().unwrap().to_lowercase();
            assert!(overrides.contains(name) || defaults.contains(&ext), "no content type for {name}");
        }
        // relationships: targets exist, and every r:id used in a part is declared in its rels
        for (part, rels) in [
            ("word/document.xml", "word/_rels/document.xml.rels"),
            ("word/footnotes.xml", "word/_rels/footnotes.xml.rels"),
        ] {
            let mut ids = HashSet::new();
            if let Some(r) = self.files.get(rels) {
                let r = std::str::from_utf8(r).unwrap();
                let d = roxmltree::Document::parse(r).unwrap();
                for n in d.descendants().filter(|n| n.has_tag_name("Relationship")) {
                    let id = n.attribute("Id").unwrap().to_string();
                    assert!(ids.insert(id.clone()), "duplicate rel id {id} in {rels}");
                    if n.attribute("TargetMode") != Some("External") {
                        let t = format!("word/{}", n.attribute("Target").unwrap());
                        assert!(self.files.contains_key(&t), "rel target {t} missing");
                    }
                }
            }
            let x = self.text(part);
            let d = roxmltree::Document::parse(&x).unwrap();
            let rns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
            for n in d.descendants() {
                for a in n.attributes() {
                    if a.namespace() == Some(rns) {
                        assert!(ids.contains(a.value()), "{part}: r:{} = {} not in {rels}", a.name(), a.value());
                    }
                }
            }
        }
        // root rels
        let root = self.text("_rels/.rels");
        let d = roxmltree::Document::parse(&root).unwrap();
        for n in d.descendants().filter(|n| n.has_tag_name("Relationship")) {
            assert!(self.files.contains_key(n.attribute("Target").unwrap()));
        }
        // unique docPr ids
        let doc = self.text("word/document.xml");
        let d = roxmltree::Document::parse(&doc).unwrap();
        let mut seen = HashSet::new();
        for n in d.descendants().filter(|n| n.has_tag_name("docPr")) {
            assert!(seen.insert(n.attribute("id").unwrap().to_string()), "duplicate docPr id");
        }
        // every numId used exists in numbering.xml; every pStyle exists in styles.xml
        let num = self.text("word/numbering.xml");
        let nd = roxmltree::Document::parse(&num).unwrap();
        let wns = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        let nums: HashSet<String> = nd
            .descendants()
            .filter(|n| n.has_tag_name("num"))
            .map(|n| n.attribute((wns, "numId")).unwrap().to_string())
            .collect();
        let styles = self.text("word/styles.xml");
        let sd = roxmltree::Document::parse(&styles).unwrap();
        let sids: HashSet<String> = sd
            .descendants()
            .filter(|n| n.has_tag_name("style"))
            .map(|n| n.attribute((wns, "styleId")).unwrap().to_string())
            .collect();
        for part in ["word/document.xml", "word/footnotes.xml"] {
            let x = self.text(part);
            let d = roxmltree::Document::parse(&x).unwrap();
            for n in d.descendants() {
                if n.has_tag_name("numId") {
                    assert!(nums.contains(n.attribute((wns, "val")).unwrap()), "unknown numId");
                }
                if n.has_tag_name("pStyle") || n.has_tag_name("rStyle") || n.has_tag_name("tblStyle") {
                    let v = n.attribute((wns, "val")).unwrap();
                    assert!(sids.contains(v), "{part}: style {v} not defined");
                }
            }
        }
    }
}

fn run_pandoc(docx: &Path, to: &str) -> Option<String> {
    let exe = pandoc()?;
    let out = Command::new(exe).arg(docx).arg("-s").arg("-t").arg(to).arg("--wrap=none").output().ok()?;
    assert!(out.status.success(), "pandoc failed: {}", String::from_utf8_lossy(&out.stderr));
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

fn convert(name: &str, tex: &str, bib: bool) -> (PathBuf, Vec<String>) {
    let dir = tmp_dir(name);
    std::fs::create_dir_all(dir.join("figs")).unwrap();
    std::fs::write(dir.join("figs/plot.png"), png(40, 30, 96)).unwrap();
    let out = dir.join(format!("{name}.docx"));
    let input = ExportInput {
        latex: tex.to_string(),
        resource_dirs: vec![dir.clone()],
        bib_files: if bib { vec![Path::new(FIX).join("refs.bib")] } else { Vec::new() },
    };
    let t = std::time::Instant::now();
    let report = latex_to_docx(&input, &out).expect("conversion failed");
    eprintln!("{name}: converted in {:?}", t.elapsed());
    (out, report.warnings)
}

#[test]
fn article_package_is_valid() {
    let tex = std::fs::read_to_string(Path::new(FIX).join("article.tex")).unwrap();
    let (out, warnings) = convert("article", &tex, true);
    let pkg = Pkg::open(&out);
    pkg.validate();
    let doc = pkg.text("word/document.xml");
    eprintln!("warnings: {warnings:#?}");
    // structure
    assert!(doc.contains("<w:pStyle w:val=\"Title\"/>"));
    assert!(doc.contains("<w:pStyle w:val=\"Heading1\"/>"));
    assert!(doc.contains("<m:oMathPara>"));
    assert!(doc.contains("<w:gridSpan w:val=\"2\"/>"));
    assert!(doc.contains("<w:vMerge w:val=\"restart\"/>") && doc.contains("<w:vMerge/>"));
    assert!(doc.contains("<w:drawing>") && doc.contains("r:embed="));
    assert!(doc.contains("<w:footnoteReference w:id=\"1\"/>"));
    assert!(doc.contains("<w:br w:type=\"page\"/>"));
    assert!(doc.contains("(1)</w:t>"), "equation number");
    assert!(!doc.contains("A comment that must disappear"));
    assert!(!doc.contains("Fake"));
    assert!(pkg.files.keys().any(|k| k.starts_with("word/media/image1.png")));
    // the 0.5\linewidth image is 3 inches wide
    assert!(doc.contains("cx=\"2743200\""), "image width");
    let notes = pkg.text("word/footnotes.xml");
    assert!(notes.contains("w:id=\"-1\"") && notes.contains("w:id=\"0\""));
    assert!(notes.contains("<w:hyperlink"), "link in footnote");
    assert!(pkg.files.contains_key("word/_rels/footnotes.xml.rels"));
    // warnings
    assert!(warnings.iter().any(|w| w.contains("nokey")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.contains("missing.png")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.contains("\\foobar")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.contains("??")), "{warnings:?}");
    let a4 = pkg.text("word/document.xml");
    assert!(a4.contains("w:w=\"11906\""), "a4paper page size");
}

#[test]
fn article_reads_back_with_pandoc() {
    let tex = std::fs::read_to_string(Path::new(FIX).join("article.tex")).unwrap();
    let (out, _) = convert("article-pandoc", &tex, true);
    let Some(md) = run_pandoc(&out, "markdown-smart") else {
        eprintln!("pandoc not found; skipping");
        return;
    };
    let md = md.replace('\u{a0}', " ");
    eprintln!("{md}");
    let has = |s: &str| assert!(md.contains(s), "missing {s:?} in pandoc output");
    has("A Study of VellTeX Conversion");
    has("# 1 Introduction");
    has("## 1.1 Lists");
    has("**bold**");
    has("*italic*");
    has("[underlined]{.underline}");
    has("`monospace`");
    has("“double”");
    has("—really");
    has("Café, naïve, ça, Erdős, Schrödinger");
    has("& % \\$ \\# \\_ { }");
    has("[^1]");
    has("[link](https://example.org)");
    has("<https://www.example.com/a_b>");
    has("kept text");
    has("100% stays");
    // lists
    has("- First bullet");
    has("1.  Nested one"); // enumerate inside itemize is a first-level enumerate in LaTeX
    has("1.  Alpha");
    has("Custom label");
    has("**Term** Its definition.");
    // citations and references
    has("As shown in \\[1\\] and \\[2, 1, p. 5\\], and by Lamport et al. \\[2\\]. Missing \\[?\\].");
    has("# References");
    has("\\[1\\] D. E. Knuth, *The TeXbook*. Addison-Wesley, 1984.");
    has("L. Lamport, F. Mittelbach et al., “LaTeX: A Document Preparation System,” *TeX Users Group Journal*, vol. 12, no. 3, pp. 100–120, 1994.");
    // tables and figures
    has("Table 1: Measured values");
    has("Figure 1: A plot of the data.");
    has("Values");
    has("3 & 4");
    has("](media/image1.png)");
    has("\\[Missing figure: figs/missing.png\\]");
    // math survives as math
    has("$E = mc^{2}$");
    has("$\\alpha + \\beta$");
    has("\\int_{0}^{1}");
    has("$$");
    has("\\lim_{x \\rightarrow 0}");
    has("(1)");
    has("(2)");
    assert!(!md.contains("$ (3)"), "\\nonumber row must not be numbered");
    has("Section ??");
    // code and quotes
    has("print(\"%d\" % i)  # not a comment");
    has("> A quoted passage.");
    has("Centered line");
    has("# Unnumbered");
}

#[test]
fn book_with_chapters_and_theorems() {
    let tex = std::fs::read_to_string(Path::new(FIX).join("book.tex")).unwrap();
    let (out, warnings) = convert("book", &tex, false);
    let pkg = Pkg::open(&out);
    pkg.validate();
    let doc = pkg.text("word/document.xml");
    assert!(doc.contains("<w:pageBreakBefore/>"), "chapters start on new pages");
    assert!(doc.contains("TOC \\o"), "table of contents field");
    assert!(warnings.iter().any(|w| w.contains("TikZ")), "{warnings:?}");
    let Some(md) = run_pandoc(&out, "markdown-smart") else {
        eprintln!("pandoc not found; skipping");
        return;
    };
    let md = md.replace('\u{a0}', " ");
    eprintln!("{md}");
    let has = |s: &str| assert!(md.contains(s), "missing {s:?} in pandoc output");
    has("# 1 Foundations");
    has("## 1.1 Basics");
    has("### 1.1.1 Details");
    has("#### Unnumbered in book");
    has("**Theorem 1.1 (Pythagoras).** *For a right triangle,* $a^{2} + b^{2} = c^{2}$");
    has("*Proof.* Obvious. ∎");
    has("**Lemma 1.2.**");
    has("**Definition 1.**");
    has("*widget*");
    has("**Remark.**");
    has("(1.1)");
    has("# 2 Applications");
    has("**Theorem 2.1.**");
    has("Algorithm 1: Simple loop");
    has("**Require:**");
    has("**for**");
    has("**end for**");
    has("\\[TikZ figure\\]");
    has("# A Extra Material");
    has("## A.1 Proofs");
}

#[test]
fn equations_read_back_as_math() {
    let tex = r"\documentclass{article}\begin{document}
Inline $\frac{a}{b} + \sqrt{x}$ text.
\begin{equation*}
\sum_{k=1}^{n} k = \frac{n(n+1)}{2}
\end{equation*}
\begin{gather}
A = \begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix} \\
f(x) = \begin{cases} 1 & x > 0 \\ 0 & \text{otherwise} \end{cases}
\end{gather}
\end{document}";
    let (out, warnings) = convert("eqs", tex, false);
    Pkg::open(&out).validate();
    assert!(warnings.is_empty(), "{warnings:?}");
    let Some(md) = run_pandoc(&out, "markdown-smart") else { return };
    eprintln!("{md}");
    assert!(md.contains("$\\frac{a}{b} + \\sqrt{x}$"), "{md}");
    assert!(md.contains("$$\\sum_{k = 1}^{n}"), "{md}");
    assert!(md.contains("\\begin{pmatrix}"), "{md}");
    assert!(md.contains("\\begin{cases}") || md.contains("\\left\\{ \\begin{matrix}"), "{md}");
    assert!(md.contains("(1)") && md.contains("(2)"), "{md}");
}

#[test]
fn fragment_without_preamble_and_garbage_input() {
    for (k, tex) in [
        "Just text with no preamble and a $math$ bit.",
        "",
        "\\begin{itemize}\\item unclosed",
        "{{{{ unbalanced",
        "}}}} closing",
        "\\begin{tabular}{cc} a & b \\\\ c",
        "$ unmatched math",
        "\\newcommand{\\rec}{\\rec x}\\rec",
        "\\def\\a#1{#1#1}\\a{\\a{\\a{\\a{\\a{\\a{\\a{\\a{x}}}}}}}}",
        "\\section{",
        "\\footnote{\\footnote{nested}}",
        "\\includegraphics[width=]{}",
        "\\cite{}",
        "\\begin{document}\\end{document}",
        "\\verb|unclosed",
        "\\begin{verbatim}never closed",
        "% only a comment",
        "\\\\\\\\",
        "\\item outside a list",
        "\\multicolumn{2}{c}{x} & \\\\",
    ]
    .iter()
    .enumerate()
    {
        let (out, _) = convert(&format!("garbage{k}"), tex, false);
        Pkg::open(&out).validate();
    }
}

#[test]
fn large_document_is_fast() {
    let mut tex = String::from("\\documentclass{report}\\usepackage{amsmath}\\begin{document}\n");
    for c in 0..20 {
        tex.push_str(&format!("\\chapter{{Chapter {c}}}\n"));
        for s in 0..10 {
            tex.push_str(&format!("\\section{{Section {s}}}\n"));
            for p in 0..12 {
                tex.push_str(&format!(
                    "Paragraph {p} with \\textbf{{bold}}, \\emph{{emph}}, a footnote\\footnote{{Note {p}.}} and math $x_{{{p}}}^2 + \\alpha$.\n\n"
                ));
            }
            tex.push_str("\\begin{equation} \\int_0^\\infty e^{-x^2} dx = \\frac{\\sqrt{\\pi}}{2} \\end{equation}\n");
            tex.push_str("\\begin{itemize}\\item one \\item two\\end{itemize}\n");
            tex.push_str("\\begin{tabular}{ll} a & b \\\\ c & d \\end{tabular}\n");
        }
    }
    tex.push_str("\\end{document}\n");
    let t = std::time::Instant::now();
    let (out, _) = convert("large", &tex, false);
    let el = t.elapsed();
    Pkg::open(&out).validate();
    // generous bound for debug builds; release is far faster
    assert!(el.as_secs_f64() < 15.0, "took {el:?}");
}
