//! vt-lint: instant LaTeX lint + spelling + grammar.
//!
//! See `docs/ARCHITECTURE.md` ("Crate `vt-lint`") for the public interface contract.
//!
//! The linter runs three kinds of checks over a single LaTeX source file:
//!
//! * **Structure** ([`structure`] and the text-mode checks in [`prose`]): unbalanced braces,
//!   mismatched environments, unclosed math, misplaced `&`, `_` outside math, deprecated font
//!   commands, quoting/ellipsis style, `\label` placement, duplicate labels, ...
//! * **Spelling** and **grammar** via [`harper_core`], run on prose extracted from the LaTeX
//!   source (math, commands, comments, the preamble, verbatim environments etc. are removed and
//!   every prose character is mapped back to its exact source range). harper's curated dictionary
//!   is extended with scientific vocabulary, names and units (`data/`), regular forms of known
//!   words are accepted, and grammar rules that misread technical prose are tuned (see `vocab`
//!   and `spell`). A project's bibliography can be added as known words ([`bibliography_words`],
//!   [`Linter::lint_with_words`]).
//!
//! All results are returned as [`LintDiagnostic`]s whose `from`/`to` are UTF-16 code-unit
//! offsets (CodeMirror positions).
//!
//! ```
//! use vt_lint::{Linter, LintOptions};
//! let linter = Linter::new();
//! let diags = linter.lint(r"\begin{itemize} \item This is an test. \end{enumerate}", &LintOptions::default());
//! assert!(diags.iter().any(|d| d.rule == "env-mismatch"));
//! ```

mod latex;
mod offsets;
mod prose;
pub mod rules;
mod spell;
mod structure;
mod vocab;

pub use vocab::{bibliography_words, BibSource, WordSet};

use serde::{Deserialize, Serialize};

/// Options for a single [`Linter::lint`] call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LintOptions {
    /// LaTeX syntax/style checks.
    pub structure: bool,
    /// Spell checking of the prose.
    pub spelling: bool,
    /// Grammar checking of the prose.
    pub grammar: bool,
    /// English dialect: `"en"` (US and UK spellings alike) | `"en-US"` | `"en-GB"` | `"en-CA"` |
    /// `"en-AU"` (an empty string means `"en"`, anything else en-US).
    pub dialect: String,
    /// User + project dictionary. A word is accepted when it equals an entry exactly or when
    /// their lowercase forms are equal.
    pub user_words: Vec<String>,
    /// Rule ids to suppress (e.g. `"straight-quotes"`, `"harper:SpellCheck"`). For harper rules,
    /// `"harper:<LintKind>"` (e.g. `"harper:Style"`) suppresses a whole category.
    pub disabled_rules: Vec<String>,
}

impl Default for LintOptions {
    fn default() -> Self {
        Self {
            structure: true,
            spelling: true,
            grammar: true,
            dialect: "en".to_string(),
            user_words: Vec::new(),
            disabled_rules: Vec::new(),
        }
    }
}

/// Diagnostic severity (serialized lowercase).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// A real error: the document will (very likely) fail to compile or render incorrectly.
    Error,
    /// Risky constructs, spelling mistakes and likely grammar mistakes.
    Warning,
    /// Style advice.
    Info,
    /// Very minor suggestions.
    Hint,
}

/// A single lint result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LintDiagnostic {
    /// Start, as a UTF-16 code-unit offset into the linted text.
    pub from: usize,
    /// End (exclusive), as a UTF-16 code-unit offset into the linted text.
    pub to: usize,
    /// Severity of the problem.
    pub severity: Severity,
    /// `"syntax"` | `"style"` | `"spelling"` | `"grammar"`.
    pub kind: String,
    /// Stable rule id, e.g. `"unbalanced-brace"` or `"harper:RepeatedWords"`.
    pub rule: String,
    /// Human readable message.
    pub message: String,
    /// Replacement texts for `[from, to)`, best first (at most 6).
    pub suggestions: Vec<String>,
}

/// Maximum number of suggestions per diagnostic.
pub(crate) const MAX_SUGGESTIONS: usize = 6;

/// A diagnostic with **byte** offsets into the source, produced by the internal passes.
#[derive(Debug, Clone)]
pub(crate) struct RawDiag {
    pub from: usize,
    pub to: usize,
    pub severity: Severity,
    pub kind: &'static str,
    pub rule: String,
    pub message: String,
    pub suggestions: Vec<String>,
}

impl RawDiag {
    pub(crate) fn new(
        from: usize,
        to: usize,
        severity: Severity,
        kind: &'static str,
        rule: &str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            from,
            to,
            severity,
            kind,
            rule: rule.to_string(),
            message: message.into(),
            suggestions: Vec::new(),
        }
    }

    pub(crate) fn with_suggestions<I, S>(mut self, suggestions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.suggestions = suggestions
            .into_iter()
            .map(Into::into)
            .take(MAX_SUGGESTIONS)
            .collect();
        self
    }
}

/// The linter. Holds the loaded dictionaries, grammar rule sets and a per-paragraph result
/// cache. It is `Send + Sync`; [`Linter::lint`] may be called concurrently from several threads.
pub struct Linter {
    harper: spell::Harper,
}

impl Default for Linter {
    fn default() -> Self {
        Self::new()
    }
}

impl Linter {
    /// Loads the curated English dictionary and grammar rules (a few hundred milliseconds,
    /// do it once and keep the `Linter` around).
    pub fn new() -> Linter {
        Linter {
            harper: spell::Harper::new(),
        }
    }

    /// Lints `text` (a complete LaTeX file) and returns the diagnostics sorted by position.
    /// Offsets are UTF-16 code units. Never panics on arbitrary input.
    pub fn lint(&self, text: &str, opts: &LintOptions) -> Vec<LintDiagnostic> {
        static NONE: std::sync::OnceLock<WordSet> = std::sync::OnceLock::new();
        self.lint_with_words(text, opts, NONE.get_or_init(WordSet::default))
    }

    /// Like [`Linter::lint`], also accepting `project_words` (e.g. the names and title words of
    /// the project's bibliography, see [`bibliography_words`]) as correctly spelled.
    pub fn lint_with_words(&self, text: &str, opts: &LintOptions, project_words: &WordSet) -> Vec<LintDiagnostic> {
        let want_prose = opts.spelling || opts.grammar;
        if !opts.structure && !want_prose {
            return Vec::new();
        }

        let mut raw: Vec<RawDiag> = Vec::new();
        let extraction = prose::extract(text, want_prose, opts.structure);

        if opts.structure {
            structure::check(text, &mut raw);
            raw.extend(extraction.diags);
        }

        if want_prose && !extraction.chunks.is_empty() {
            let dialect = spell::dialect_from_str(&opts.dialect);
            self.harper
                .lint_chunks(&extraction.chunks, dialect, opts, project_words, text, &mut raw);
        }

        let disabled = &opts.disabled_rules;
        if !disabled.is_empty() {
            raw.retain(|d| !disabled.iter().any(|r| r == &d.rule));
        }

        raw.sort_by(|a, b| (a.from, a.to, &a.rule).cmp(&(b.from, b.to, &b.rule)));
        raw.dedup_by(|b, a| a.from == b.from && a.to == b.to && a.rule == b.rule);

        let index = offsets::Utf16Index::new(text);
        raw.into_iter()
            .map(|d| {
                let from = index.to_utf16(d.from);
                let to = index.to_utf16(d.to.max(d.from));
                LintDiagnostic {
                    from,
                    to,
                    severity: d.severity,
                    kind: d.kind.to_string(),
                    rule: d.rule,
                    message: d.message,
                    suggestions: d.suggestions,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
