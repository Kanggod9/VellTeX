//! Stable rule ids of the built-in structural checks.
//!
//! Spelling and grammar diagnostics use `harper:<RuleName>` ids, e.g. `harper:SpellCheck`,
//! `harper:RepeatedWords`, `harper:AnA`.

/// Unmatched `}` or unclosed `{` (error).
pub const UNBALANCED_BRACE: &str = "unbalanced-brace";
/// `\begin{x}` closed by `\end{y}` (error).
pub const ENV_MISMATCH: &str = "env-mismatch";
/// `\begin{x}` without `\end{x}` (error).
pub const ENV_UNCLOSED: &str = "env-unclosed";
/// `\end{x}` without `\begin{x}` (error).
pub const ENV_UNOPENED: &str = "env-unopened";
/// `$`, `$$`, `\(` or `\[` that is never closed (error).
pub const UNCLOSED_MATH: &str = "unclosed-math";
/// `\)` or `\]` without an opener (error).
pub const UNMATCHED_MATH_CLOSE: &str = "unmatched-math-close";
/// `&` outside an alignment environment (error).
pub const MISPLACED_ALIGNMENT_TAB: &str = "misplaced-alignment-tab";
/// `_` or `^` in text mode (error).
pub const TEXT_MODE_SCRIPT: &str = "text-mode-script";
/// `\label` key defined twice in the file (warning).
pub const DUPLICATE_LABEL: &str = "duplicate-label";
/// `\cite{}`, `\ref{}` or `\label{}` with an empty key (warning).
pub const EMPTY_REFERENCE: &str = "empty-reference";
/// `\label` before `\caption` in a float (warning).
pub const LABEL_BEFORE_CAPTION: &str = "label-before-caption";
/// `\` right before a paragraph break (warning).
pub const LINEBREAK_END_OF_PARAGRAPH: &str = "linebreak-end-of-paragraph";
/// `eqnarray` environment (warning, use `align`).
pub const EQNARRAY: &str = "eqnarray";
/// `$$...$$` display math (info, use `\[...\]`).
pub const DISPLAY_MATH_DOLLARS: &str = "display-math-dollars";
/// Straight double quotes in prose (info).
pub const STRAIGHT_QUOTES: &str = "straight-quotes";
/// `...` instead of `\dots` (info).
pub const ELLIPSIS: &str = "ellipsis";
/// `\bf`, `\it`, `\rm`, `\sc`, `\tt`, `\sf`, `\sl` (info).
pub const DEPRECATED_FONT: &str = "deprecated-font-command";
/// Whitespace before `\footnote` (info).
pub const SPACE_BEFORE_FOOTNOTE: &str = "space-before-footnote";
/// Normal space instead of `~` before `\ref`/`\cite` (hint).
pub const NBSP_BEFORE_REF: &str = "nbsp-before-ref";

/// All structural rule ids.
pub const ALL: &[&str] = &[
    UNBALANCED_BRACE,
    ENV_MISMATCH,
    ENV_UNCLOSED,
    ENV_UNOPENED,
    UNCLOSED_MATH,
    UNMATCHED_MATH_CLOSE,
    MISPLACED_ALIGNMENT_TAB,
    TEXT_MODE_SCRIPT,
    DUPLICATE_LABEL,
    EMPTY_REFERENCE,
    LABEL_BEFORE_CAPTION,
    LINEBREAK_END_OF_PARAGRAPH,
    EQNARRAY,
    DISPLAY_MATH_DOLLARS,
    STRAIGHT_QUOTES,
    ELLIPSIS,
    DEPRECATED_FONT,
    SPACE_BEFORE_FOOTNOTE,
    NBSP_BEFORE_REF,
];
