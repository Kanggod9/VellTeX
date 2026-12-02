//! Built-in Word (.docx) <-> LaTeX conversion, with no external tools.
//!
//! VellTeX prefers Pandoc when it is available (see the app's `docx` module); this crate is the
//! fallback and the "Built-in" converter choice. It must never panic on unusual input: return an
//! error for unreadable files, and convert what it can (adding a warning) for unsupported content.
//!
//! * [`docx_to_latex`] — reader: `.docx` -> complete LaTeX document (+ extracted images).
//! * [`latex_to_docx`] — writer: LaTeX document -> `.docx`.
//!
//! Equations are converted natively in both directions (Word OMML <-> LaTeX math), so they stay
//! editable on both sides.

use std::path::{Path, PathBuf};

pub mod omml2tex;
pub mod reader;
pub mod tex2omml;
pub mod writer;

/// Result of converting a `.docx` file to LaTeX.
#[derive(Debug, Clone, Default)]
pub struct ImportResult {
    /// A complete, compilable LaTeX document (preamble + body).
    pub latex: String,
    /// `"pdflatex"`, or `"xelatex"` when the text needs it (e.g. Chinese/Japanese/Korean text).
    pub engine: String,
    /// Paths of the images written to disk, relative to `out_dir` with `/` separators
    /// (e.g. `"figures/image1.png"`), in document order.
    pub images: Vec<String>,
    /// Plain-language notes about content that could not be converted faithfully.
    pub warnings: Vec<String>,
}

/// Convert `docx` to LaTeX. Images are extracted into `out_dir/<media_dir>/` (created if needed) and
/// referenced from the LaTeX as `<media_dir>/<file>`. Nothing else is written to disk.
pub fn docx_to_latex(docx: &Path, out_dir: &Path, media_dir: &str) -> anyhow::Result<ImportResult> {
    reader::convert(docx, out_dir, media_dir)
}

/// Input for [`latex_to_docx`]. The app prepares it before calling the writer.
#[derive(Debug, Clone, Default)]
pub struct ExportInput {
    /// The full document (preamble + body). `\input`/`\include`/`\subfile` are already expanded, and
    /// `\ref`/`\eqref`/`\autoref`/`\cref`/`\pageref` are already replaced by numbers when the project
    /// has been compiled (otherwise they are left as written).
    pub latex: String,
    /// Directories searched, in order, for `\includegraphics` files. Paths in the LaTeX are relative to
    /// these. If the path has no extension, try `.png`, `.jpg`, `.jpeg`, `.gif`, `.bmp`. PDF and EPS
    /// figures have already been rasterized to PNG by the app where possible and the LaTeX rewritten to
    /// point at the `.png`, so the writer only needs to embed raster images.
    pub resource_dirs: Vec<PathBuf>,
    /// BibTeX/BibLaTeX `.bib` files referenced by the document (absolute paths, may be empty).
    pub bib_files: Vec<PathBuf>,
}

/// What [`latex_to_docx`] could not convert faithfully.
#[derive(Debug, Clone, Default)]
pub struct ExportReport {
    pub warnings: Vec<String>,
}

/// Convert a LaTeX document to a Word `.docx` file at `out`.
pub fn latex_to_docx(input: &ExportInput, out: &Path) -> anyhow::Result<ExportReport> {
    writer::convert(input, out)
}

/// Characters that need XeLaTeX (CJK ideographs, kana, hangul). Shared helper for both directions.
pub fn needs_xelatex(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c as u32,
            0x3040..=0x30FF   // hiragana, katakana
            | 0x3400..=0x4DBF // CJK extension A
            | 0x4E00..=0x9FFF // CJK unified ideographs
            | 0xAC00..=0xD7AF // hangul syllables
            | 0xF900..=0xFAFF // CJK compatibility ideographs
            | 0xFF00..=0xFFEF // full-width forms
        )
    })
}
