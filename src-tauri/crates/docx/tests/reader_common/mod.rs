//! Shared helpers for the reader integration tests: building .docx files by hand, locating the
//! bundled TeX Live / Pandoc, and compiling generated LaTeX.
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const M_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";

/// A valid 1x1 PNG.
pub const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01,
    0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41,
    0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
    0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

fn repo_root() -> PathBuf {
    // crates/docx -> src-tauri -> repo
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("..")
}

fn existing(p: PathBuf) -> Option<PathBuf> {
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}

pub fn tex_bin(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    existing(repo_root().join("texlive").join("bin").join("windows").join(&exe))
        .or_else(|| existing(repo_root().join("texlive").join("bin").join("x86_64-linux").join(&exe)))
}

pub fn pandoc() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "pandoc.exe" } else { "pandoc" };
    existing(repo_root().join("tools").join("pandoc").join(exe))
}

/// A fresh, empty directory under the system temp dir.
pub fn temp_dir(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "vt-docx-reader-{}-{}-{}",
        name,
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Compile `latex` in `dir` with the given engine. `Ok(None)` when the engine is not installed.
pub fn compile(dir: &Path, latex: &str, engine: &str) -> Result<Option<()>, String> {
    let Some(bin) = tex_bin(engine) else {
        eprintln!("note: {engine} not found; skipping the compile check");
        return Ok(None);
    };
    std::fs::write(dir.join("main.tex"), latex).unwrap();
    let out = Command::new(&bin)
        .current_dir(dir)
        .args(["-interaction=nonstopmode", "-halt-on-error", "-no-shell-escape", "main.tex"])
        .output()
        .map_err(|e| format!("cannot run {}: {e}", bin.display()))?;
    if out.status.success() && dir.join("main.pdf").is_file() {
        Ok(Some(()))
    } else {
        let log = std::fs::read_to_string(dir.join("main.log")).unwrap_or_default();
        let tail: String = log.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        Err(format!("{engine} failed:\n{tail}\n--- LaTeX ---\n{latex}"))
    }
}

pub fn assert_compiles(dir: &Path, latex: &str, engine: &str) {
    if let Err(e) = compile(dir, latex, engine) {
        panic!("{e}");
    }
}

/// Builder for hand-written .docx packages.
pub struct Docx {
    pub body: String,
    pub styles: Option<String>,
    pub numbering: Option<String>,
    pub footnotes: Option<String>,
    pub endnotes: Option<String>,
    pub core: Option<String>,
    /// (id, type suffix, target, external)
    pub rels: Vec<(String, String, String, bool)>,
    pub media: Vec<(String, Vec<u8>)>,
}

impl Docx {
    pub fn new(body: &str) -> Self {
        Docx {
            body: body.to_string(),
            styles: None,
            numbering: None,
            footnotes: None,
            endnotes: None,
            core: None,
            rels: vec![],
            media: vec![],
        }
    }

    pub fn styles(mut self, inner: &str) -> Self {
        self.styles = Some(format!("<w:styles xmlns:w=\"{W_NS}\">{inner}</w:styles>"));
        self
    }

    pub fn numbering(mut self, inner: &str) -> Self {
        self.numbering = Some(format!("<w:numbering xmlns:w=\"{W_NS}\">{inner}</w:numbering>"));
        self
    }

    pub fn footnotes(mut self, inner: &str) -> Self {
        self.footnotes = Some(format!(
            "<w:footnotes xmlns:w=\"{W_NS}\" xmlns:r=\"{R_NS}\"><w:footnote w:type=\"separator\" w:id=\"-1\"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>{inner}</w:footnotes>"
        ));
        self
    }

    pub fn endnotes(mut self, inner: &str) -> Self {
        self.endnotes = Some(format!("<w:endnotes xmlns:w=\"{W_NS}\" xmlns:r=\"{R_NS}\">{inner}</w:endnotes>"));
        self
    }

    pub fn creator(mut self, name: &str) -> Self {
        self.core = Some(format!(
            "<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:creator>{name}</dc:creator></cp:coreProperties>"
        ));
        self
    }

    pub fn link(mut self, id: &str, url: &str) -> Self {
        self.rels.push((id.into(), "hyperlink".into(), url.into(), true));
        self
    }

    pub fn image(mut self, id: &str, name: &str, bytes: &[u8]) -> Self {
        self.rels.push((id.into(), "image".into(), format!("media/{name}"), false));
        self.media.push((name.into(), bytes.to_vec()));
        self
    }

    pub fn write(&self, path: &Path) {
        let f = std::fs::File::create(path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut put = |name: &str, data: &[u8]| {
            z.start_file(name, opt).unwrap();
            z.write_all(data).unwrap();
        };
        put(
            "[Content_Types].xml",
            br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        );
        put(
            "_rels/.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        );
        let doc = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:document xmlns:w=\"{W_NS}\" xmlns:r=\"{R_NS}\" xmlns:m=\"{M_NS}\" \
xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" \
xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\" \
xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" \
xmlns:wps=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\" \
xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\">\
<w:body>{}<w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\"/></w:sectPr></w:body></w:document>",
            self.body
        );
        put("word/document.xml", doc.as_bytes());
        let mut rels = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        );
        let base = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
        let mut n = 100;
        let mut part = |rels: &mut String, kind: &str, target: &str| {
            n += 1;
            rels.push_str(&format!(r#"<Relationship Id="rId{n}" Type="{base}{kind}" Target="{target}"/>"#));
        };
        if self.styles.is_some() {
            part(&mut rels, "styles", "styles.xml");
        }
        if self.numbering.is_some() {
            part(&mut rels, "numbering", "numbering.xml");
        }
        if self.footnotes.is_some() {
            part(&mut rels, "footnotes", "footnotes.xml");
        }
        if self.endnotes.is_some() {
            part(&mut rels, "endnotes", "endnotes.xml");
        }
        for (id, kind, target, external) in &self.rels {
            let mode = if *external { r#" TargetMode="External""# } else { "" };
            rels.push_str(&format!(r#"<Relationship Id="{id}" Type="{base}{kind}" Target="{}"{mode}/>"#, target.replace('&', "&amp;")));
        }
        rels.push_str("</Relationships>");
        put("word/_rels/document.xml.rels", rels.as_bytes());
        if let Some(s) = &self.styles {
            put("word/styles.xml", s.as_bytes());
        }
        if let Some(s) = &self.numbering {
            put("word/numbering.xml", s.as_bytes());
        }
        if let Some(s) = &self.footnotes {
            put("word/footnotes.xml", s.as_bytes());
        }
        if let Some(s) = &self.endnotes {
            put("word/endnotes.xml", s.as_bytes());
        }
        if let Some(s) = &self.core {
            put("docProps/core.xml", s.as_bytes());
        }
        for (name, bytes) in &self.media {
            put(&format!("word/media/{name}"), bytes);
        }
        z.finish().unwrap();
    }

    /// Write the package to a temp dir, convert it, and return (dir, result).
    pub fn convert(&self, name: &str) -> (PathBuf, vt_docx::ImportResult) {
        let dir = temp_dir(name);
        let path = dir.join("input.docx");
        self.write(&path);
        let res = vt_docx::docx_to_latex(&path, &dir, "figures").expect("conversion failed");
        (dir, res)
    }
}

/// `<w:p>` with plain text runs.
pub fn p(text: &str) -> String {
    format!("<w:p><w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>")
}

/// `<w:p>` with a paragraph style.
pub fn ps(style: &str, text: &str) -> String {
    format!("<w:p><w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr><w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>")
}

/// A list paragraph.
pub fn li(num: u32, ilvl: u32, text: &str) -> String {
    format!(
        "<w:p><w:pPr><w:pStyle w:val=\"ListParagraph\"/><w:numPr><w:ilvl w:val=\"{ilvl}\"/><w:numId w:val=\"{num}\"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"
    )
}

/// A run with run properties.
pub fn r(rpr: &str, text: &str) -> String {
    format!("<w:r><w:rPr>{rpr}</w:rPr><w:t xml:space=\"preserve\">{text}</w:t></w:r>")
}

/// An inline picture referencing relationship `rid`, `cx` EMU wide.
pub fn inline_image(rid: &str, cx: u64, cy: u64) -> String {
    format!(
        "<w:r><w:drawing><wp:inline><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"1\" name=\"Picture 1\"/>\
<a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"0\" name=\"img\"/><pic:cNvPicPr/></pic:nvPicPr>\
<pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"/></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"
    )
}

pub const STANDARD_STYLES: &str = r#"
<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/></w:rPr></w:rPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:default="1" w:styleId="Standard"><w:name w:val="Normal"/></w:style>
<w:style w:type="paragraph" w:styleId="berschrift1"><w:name w:val="heading 1"/><w:basedOn w:val="Standard"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="berschrift2"><w:name w:val="heading 2"/><w:basedOn w:val="Standard"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="MyChapter"><w:name w:val="My Chapter Heading"/><w:basedOn w:val="berschrift1"/></w:style>
<w:style w:type="paragraph" w:styleId="Titel"><w:name w:val="Title"/><w:basedOn w:val="Standard"/></w:style>
<w:style w:type="paragraph" w:styleId="Untertitel"><w:name w:val="Subtitle"/><w:basedOn w:val="Standard"/></w:style>
<w:style w:type="paragraph" w:styleId="Zitat"><w:name w:val="Quote"/><w:basedOn w:val="Standard"/><w:rPr><w:i/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Beschriftung"><w:name w:val="caption"/><w:basedOn w:val="Standard"/><w:rPr><w:i/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Standard"/><w:pPr><w:ind w:left="720"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="Code"><w:name w:val="HTML Preformatted"/><w:basedOn w:val="Standard"/></w:style>
<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>
<w:style w:type="character" w:styleId="Funotenzeichen"><w:name w:val="footnote reference"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>
<w:style w:type="character" w:styleId="Strong"><w:name w:val="Strong"/><w:rPr><w:b/></w:rPr></w:style>
"#;

pub const STANDARD_NUMBERING: &str = r#"
<w:abstractNum w:abstractNumId="0">
  <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val=""/></w:lvl>
  <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="o"/></w:lvl>
</w:abstractNum>
<w:abstractNum w:abstractNumId="1">
  <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
  <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/></w:lvl>
  <w:lvl w:ilvl="2"><w:start w:val="1"/><w:numFmt w:val="lowerRoman"/><w:lvlText w:val="%3."/></w:lvl>
  <w:lvl w:ilvl="3"><w:start w:val="1"/><w:numFmt w:val="upperLetter"/><w:lvlText w:val="%4."/></w:lvl>
</w:abstractNum>
<w:abstractNum w:abstractNumId="2">
  <w:lvl w:ilvl="0"><w:start w:val="5"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="%1."/></w:lvl>
</w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
<w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
<w:num w:numId="3"><w:abstractNumId w:val="2"/></w:num>
<w:num w:numId="4"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="1"/></w:lvlOverride></w:num>
"#;
