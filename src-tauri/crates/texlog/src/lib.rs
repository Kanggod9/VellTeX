//! vt-texlog: TeX log parsing, error hints, SyncTeX, word counting.
//!
//! See `docs/ARCHITECTURE.md` (section "Crate `vt-texlog`") for the public interface contract.
//!
//! * [`logparse`] — parse pdfTeX/XeTeX/LuaTeX `.log` files and BibTeX/biber `.blg` files into
//!   structured [`LogEntry`] values (with file-stack tracking, rerun/bibliography detection).
//! * [`hints`] — a rule-based knowledge base that turns log entries into actionable [`Hint`]s.
//! * [`synctex`] — a SyncTeX (`.synctex` / `.synctex.gz`) parser with forward and inverse search.
//! * [`wordcount`] — a texcount-like word counter that follows `\input`/`\include`/`\subfile`/`\import`.

pub mod hints;
pub mod logparse;
pub mod synctex;
pub mod wordcount;

mod pathutil;

pub use hints::hint_for;
pub use logparse::{parse_bibtex_log, parse_latex_log, Hint, LogEntry, LogLevel, LogSummary};
pub use synctex::{PdfRect, SourceLocation, SyncTex};
pub use wordcount::{count_project, count_text, SectionCount, WordCount};
