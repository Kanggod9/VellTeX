//! Static LaTeX knowledge: how commands and environments treat their arguments.

/// One argument slot of a command or environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arg {
    /// Optional `[...]` argument (skipped when present).
    Opt,
    /// Mandatory argument that is not prose (skipped).
    Skip,
    /// Mandatory argument whose content is prose that continues the surrounding text
    /// (e.g. `\textbf{..}`, second argument of `\href`). Must be the last slot.
    Prose,
    /// Mandatory argument whose content is prose checked as its own unit
    /// (e.g. `\section{..}`, `\footnote{..}`, `\caption{..}`). Must be the last slot.
    Separate,
}

use Arg::*;

/// Special handling classes for commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Nothing special.
    Plain,
    /// Starts a new prose unit before the command (sectioning, `\item`, `\par`).
    Break,
    /// Cross reference (`\ref`, `\eqref`, ...): checks for empty argument and `~`.
    Ref,
    /// Citation (`\cite` family).
    Cite,
    /// `\label`.
    Label,
    /// `\caption` family.
    Caption,
    /// `\footnote`.
    Footnote,
    /// Definition commands whose bodies are not prose and not checked
    /// (`\newcommand`, `\newenvironment`, ...).
    Definition,
}

/// How a command treats its arguments.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CmdSpec {
    pub args: &'static [Arg],
    /// Text that stands in for the whole command in the extracted prose.
    pub placeholder: Option<&'static str>,
    pub class: Class,
}

const fn spec(args: &'static [Arg]) -> CmdSpec {
    CmdSpec {
        args,
        placeholder: None,
        class: Class::Plain,
    }
}

const fn ph(args: &'static [Arg], placeholder: &'static str) -> CmdSpec {
    CmdSpec {
        args,
        placeholder: Some(placeholder),
        class: Class::Plain,
    }
}

const fn cls(args: &'static [Arg], class: Class) -> CmdSpec {
    CmdSpec {
        args,
        placeholder: None,
        class,
    }
}

/// Placeholder used for inline math and code in the extracted prose: a neutral one-letter
/// "noun" that keeps sentences grammatical.
pub(crate) const MATH_PLACEHOLDER: &str = "x";

/// Is `name` a citation command (natbib, biblatex and friends)?
pub(crate) fn is_cite(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("cite") && !lower.starts_with("excite")
}

/// Looks up the argument specification of a (letter) command.
pub(crate) fn command_spec(name: &str) -> Option<CmdSpec> {
    let s = match name {
        // --- sectioning / prose units -------------------------------------------------------
        "part" | "chapter" | "section" | "subsection" | "subsubsection" | "paragraph"
        | "subparagraph" | "addchap" | "addsec" | "addpart" => cls(&[Opt, Separate], Class::Break),
        "minisec" | "subtitle" | "framesubtitle" => cls(&[Separate], Class::Break),
        "frametitle" | "title" => cls(&[Opt, Separate], Class::Break),
        "caption" | "subcaption" => cls(&[Opt, Separate], Class::Caption),
        "captionof" => cls(&[Skip, Opt, Separate], Class::Caption),
        "footnote" | "footnotetext" => cls(&[Opt, Separate], Class::Footnote),
        "marginpar" | "marginnote" | "todo" => cls(&[Opt, Separate], Class::Plain),
        "thanks" => cls(&[Separate], Class::Plain),
        "item" | "bibitem" => cls(&[Opt], Class::Break),
        "par" | "newline" | "linebreak" | "pagebreak" | "newpage" | "clearpage"
        | "cleardoublepage" | "bigskip" | "medskip" | "smallskip" | "maketitle"
        | "tableofcontents" | "listoffigures" | "listoftables" | "printbibliography"
        | "appendix" | "frontmatter" | "mainmatter" | "backmatter" | "hline" | "toprule"
        | "midrule" | "bottomrule" | "centering" | "raggedright" | "raggedleft" => {
            cls(&[], Class::Break)
        }
        "label" => cls(&[Skip], Class::Label),

        // --- references and citations -------------------------------------------------------
        "ref" | "pageref" | "vref" | "cref" | "Cref" | "autoref" | "Autoref" | "labelcref"
        | "cpageref" | "Cpageref" | "subref" => CmdSpec {
            args: &[Skip],
            placeholder: Some("1"),
            class: Class::Ref,
        },
        "eqref" => CmdSpec {
            args: &[Skip],
            placeholder: Some("(1)"),
            class: Class::Ref,
        },
        "nameref" | "Nameref" => CmdSpec {
            args: &[Skip],
            placeholder: Some("Introduction"),
            class: Class::Ref,
        },
        "crefrange" | "Crefrange" => CmdSpec {
            args: &[Skip, Skip],
            placeholder: Some("1"),
            class: Class::Ref,
        },

        // --- files, packages, preamble-ish ----------------------------------------------------
        "usepackage" | "RequirePackage" | "documentclass" | "LoadClass" => spec(&[Opt, Skip, Opt]),
        "input"
        | "include"
        | "includeonly"
        | "subfile"
        | "bibliography"
        | "bibliographystyle"
        | "graphicspath"
        | "usetikzlibrary"
        | "usepgfplotslibrary"
        | "pagestyle"
        | "thispagestyle"
        | "pagenumbering"
        | "hypersetup"
        | "geometry"
        | "lstset"
        | "sisetup"
        | "tikzset"
        | "pgfplotsset"
        | "theoremstyle"
        | "newlength"
        | "stepcounter"
        | "refstepcounter"
        | "enlargethispage"
        | "linespread"
        | "index"
        | "glossary"
        | "hyphenation"
        | "nocite"
        | "includeonlyframes"
        | "setcopyright"
        | "acmConference"
        | "acmDOI"
        | "acmISBN"
        | "keywords"
        | "ccsdesc"
        | "date"
        | "email"
        | "affiliation"
        | "institute"
        | "address"
        | "orcid"
        | "IEEEoverridecommandlockouts" => spec(&[Skip]),
        "author" | "addbibresource" | "includegraphics" | "includesvg" | "includepdf"
        | "includestandalone" | "captionsetup" | "setmainfont" | "setsansfont" | "setmonofont"
        | "setmathfont" | "setminted" | "color" | "pagecolor" | "newcounter" => spec(&[Opt, Skip]),
        "import"
        | "subimport"
        | "inputfrom"
        | "subinputfrom"
        | "setlength"
        | "addtolength"
        | "settowidth"
        | "settoheight"
        | "settodepth"
        | "setcounter"
        | "addtocounter"
        | "colorlet"
        | "fontsize"
        | "DeclareMathOperator"
        | "newfontfamily"
        | "newglossaryentry"
        | "setlist"
        | "numberwithin" => spec(&[Skip, Opt, Skip]),
        "definecolor" | "crefname" | "Crefname" | "newacronym" => spec(&[Opt, Skip, Skip, Skip]),
        "newtheorem" => spec(&[Skip, Opt, Skip, Opt]),
        "hspace" | "vspace" | "vphantom" | "hphantom" | "phantom" | "cline" | "addlinespace"
        | "vskip" | "hskip" => spec(&[Skip]),
        "rule" => spec(&[Opt, Skip, Skip]),

        // --- definitions ---------------------------------------------------------------------
        "newcommand"
        | "renewcommand"
        | "providecommand"
        | "DeclareRobustCommand"
        | "DeclareTextFontCommand" => cls(&[Skip, Opt, Opt, Skip], Class::Definition),
        "newenvironment" | "renewenvironment" => {
            cls(&[Skip, Opt, Opt, Skip, Skip], Class::Definition)
        }
        "NewDocumentCommand"
        | "RenewDocumentCommand"
        | "ProvideDocumentCommand"
        | "DeclareDocumentCommand"
        | "NewExpandableDocumentCommand" => cls(&[Skip, Skip, Skip], Class::Definition),
        "NewDocumentEnvironment" | "RenewDocumentEnvironment" => {
            cls(&[Skip, Skip, Skip, Skip], Class::Definition)
        }
        "newif" | "let" => cls(&[Skip], Class::Definition),

        // --- code, urls, units (placeholders) --------------------------------------------------
        "url" | "nolinkurl" | "path" | "texttt" | "code" | "file" => ph(&[Skip], MATH_PLACEHOLDER),
        "mintinline" => ph(&[Opt, Skip, Skip], MATH_PLACEHOLDER),
        "ensuremath" => ph(&[Skip], MATH_PLACEHOLDER),
        "si" | "unit" => ph(&[Opt, Skip], "m"),
        "SI" | "qty" => ph(&[Opt, Skip, Opt, Skip], "1 m"),
        "num" | "ang" => ph(&[Opt, Skip], "1"),
        "SIrange" | "qtyrange" => ph(&[Opt, Skip, Skip, Skip], "1 m"),
        "numrange" => ph(&[Opt, Skip, Skip], "1"),
        "gls" | "glspl" | "Gls" | "Glspl" | "GLS" | "ac" | "acp" | "acs" | "acl" | "acf" | "Ac"
        | "Acp" | "Acl" | "Acf" | "acrshort" | "acrlong" | "acrfull" => {
            ph(&[Opt, Skip], MATH_PLACEHOLDER)
        }
        "today" => ph(&[], "today"),

        // --- prose-carrying commands with leading non-prose args ------------------------------
        "href" => spec(&[Opt, Skip, Prose]),
        "hyperlink" | "hypertarget" => spec(&[Skip, Prose]),
        "hyperref" => spec(&[Opt, Prose]),
        "textcolor" | "colorbox" => spec(&[Opt, Skip, Prose]),
        "fcolorbox" => spec(&[Opt, Skip, Skip, Prose]),
        "parbox" => spec(&[Opt, Opt, Opt, Skip, Prose]),
        "makebox" | "framebox" => spec(&[Opt, Opt, Prose]),
        "raisebox" => spec(&[Skip, Opt, Opt, Prose]),
        "resizebox" => spec(&[Skip, Skip, Prose]),
        "scalebox" => spec(&[Skip, Opt, Prose]),
        "rotatebox" => spec(&[Opt, Skip, Prose]),
        "adjustbox" => spec(&[Skip, Prose]),
        "multicolumn" => cls(&[Skip, Skip, Separate], Class::Plain),
        "multirow" => cls(&[Opt, Skip, Opt, Skip, Opt, Separate], Class::Plain),
        "foreignlanguage" => spec(&[Opt, Skip, Skip]),
        _ => return None,
    };
    Some(s)
}

/// Commands that produce a fixed text (ligatures, symbols, logos).
pub(crate) fn command_text(name: &str) -> Option<&'static str> {
    Some(match name {
        "ss" => "ß",
        "o" => "ø",
        "O" => "Ø",
        "ae" => "æ",
        "AE" => "Æ",
        "oe" => "œ",
        "OE" => "Œ",
        "aa" => "å",
        "AA" => "Å",
        "l" => "ł",
        "L" => "Ł",
        "i" => "ı",
        "j" => "ȷ",
        "dh" => "ð",
        "DH" => "Ð",
        "th" => "þ",
        "TH" => "Þ",
        "dots" | "ldots" | "textellipsis" => "…",
        "textendash" => "–",
        "textemdash" => "—",
        "textquoteleft" | "textquoteright" => "'",
        "textquotedblleft" | "textquotedblright" => "\"",
        "S" => "§",
        "P" => "¶",
        "copyright" | "textcopyright" => "©",
        "textregistered" => "®",
        "texttrademark" => "™",
        "pounds" | "textsterling" => "£",
        "euro" | "texteuro" => "€",
        "textdegree" => "°",
        "textasciitilde" => "~",
        "textbackslash" => "\\",
        "textunderscore" => "_",
        "textbar" => "|",
        "textless" => "<",
        "textgreater" => ">",
        "slash" => "/",
        "LaTeX" => "LaTeX",
        "LaTeXe" => "LaTeX2e",
        "TeX" => "TeX",
        "BibTeX" => "BibTeX",
        "XeLaTeX" => "XeLaTeX",
        "LuaLaTeX" => "LuaLaTeX",
        "pdfLaTeX" => "pdfLaTeX",
        "ie" => "i.e.",
        "eg" => "e.g.",
        "etal" => "et al.",
        "etc" => "etc.",
        "cf" => "cf.",
        "vs" => "vs.",
        _ => return None,
    })
}

/// Commands that produce horizontal space.
pub(crate) fn is_space_command(name: &str) -> bool {
    matches!(
        name,
        "quad"
            | "qquad"
            | "enspace"
            | "space"
            | "nobreakspace"
            | "thinspace"
            | "hfill"
            | "hfil"
            | "enskip"
            | "medskip"
            | "smallskip"
            | "nobreak"
            | "allowbreak"
    )
}

/// Deprecated two-letter font switches → (`\textXX` command, `\XXshape`-style declaration).
pub(crate) fn deprecated_font(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "bf" => ("\\textbf", "\\bfseries"),
        "it" => ("\\textit", "\\itshape"),
        "rm" => ("\\textrm", "\\rmfamily"),
        "sc" => ("\\textsc", "\\scshape"),
        "tt" => ("\\texttt", "\\ttfamily"),
        "sf" => ("\\textsf", "\\sffamily"),
        "sl" => ("\\textsl", "\\slshape"),
        _ => return None,
    })
}

/// Composes an accent macro (`\'`, `\"`, `\c`, ...) with a base letter.
pub(crate) fn compose_accent(accent: &str, base: char) -> Option<char> {
    let (bases, composed): (&str, &str) = match accent {
        "'" => ("aeiouyAEIOUYcnszCNSZ", "áéíóúýÁÉÍÓÚÝćńśźĆŃŚŹ"),
        "`" => ("aeiouAEIOU", "àèìòùÀÈÌÒÙ"),
        "^" => ("aeiouAEIOUcgshjwyCGSHJWY", "âêîôûÂÊÎÔÛĉĝŝĥĵŵŷĈĜŜĤĴŴŶ"),
        "\"" => ("aeiouyAEIOUY", "äëïöüÿÄËÏÖÜŸ"),
        "~" => ("anoANOiuIU", "ãñõÃÑÕĩũĨŨ"),
        "=" => ("aeiouAEIOU", "āēīōūĀĒĪŌŪ"),
        "." => ("zeZEcgCGI", "żėŻĖċġĊĠİ"),
        "c" => ("csCStT", "çşÇŞţŢ"),
        "v" => ("cszrenCSZRENdtDT", "čšžřěňČŠŽŘĚŇďťĎŤ"),
        "u" => ("agAGuU", "ăğĂĞŭŬ"),
        "H" => ("ouOU", "őűŐŰ"),
        "r" => ("auAU", "åůÅŮ"),
        "k" => ("aeAE", "ąęĄĘ"),
        _ => return None,
    };
    // The dotless i/j produced by `\i` / `\j` behave like plain i/j under an accent.
    let base = match base {
        'ı' => 'i',
        'ȷ' => 'j',
        c => c,
    };
    bases
        .chars()
        .position(|c| c == base)
        .and_then(|i| composed.chars().nth(i))
}

/// Is `name` a single-character accent command?
pub(crate) fn is_symbol_accent(c: u8) -> bool {
    matches!(c, b'\'' | b'`' | b'^' | b'"' | b'~' | b'=' | b'.')
}

/// Is `name` a letter accent command (`\c{c}`, `\v{s}`, ...)?
pub(crate) fn is_letter_accent(name: &str) -> bool {
    matches!(name, "c" | "v" | "u" | "H" | "r" | "k")
}

/// Classification of an environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnvKind {
    /// Math environment: content is skipped, a placeholder is emitted.
    Math,
    /// Verbatim-like: content is skipped entirely.
    Verbatim,
    /// Ordinary environment; content is prose.
    Text,
}

/// Classifies an environment by name.
pub(crate) fn env_kind(name: &str) -> EnvKind {
    match name {
        "equation" | "equation*" | "align" | "align*" | "alignat" | "alignat*" | "flalign"
        | "flalign*" | "gather" | "gather*" | "multline" | "multline*" | "eqnarray"
        | "eqnarray*" | "math" | "displaymath" | "split" | "aligned" | "gathered" | "dmath"
        | "dmath*" | "dgroup" | "dgroup*" | "darray" | "darray*" | "IEEEeqnarray"
        | "IEEEeqnarray*" | "xalignat" | "xxalignat" | "empheq" => EnvKind::Math,
        "verbatim" | "verbatim*" | "Verbatim" | "Verbatim*" | "BVerbatim" | "LVerbatim"
        | "lstlisting" | "minted" | "comment" | "tikzpicture" | "filecontents"
        | "filecontents*" | "alltt" | "pgfpicture" | "forest" | "thebibliography" | "tikzcd"
        | "circuitikz" | "algorithmic" | "algorithm" | "algorithm2e" | "pycode" | "luacode"
        | "luacode*" | "sagesilent" | "sageblock" | "asy" | "gnuplot" | "dot2tex" | "Sinput"
        | "Soutput" | "Scode" | "tcblisting" | "axis" | "semilogxaxis" | "semilogyaxis"
        | "loglogaxis" | "polaraxis" => EnvKind::Verbatim,
        _ => {
            let lower = name.to_ascii_lowercase();
            if lower.contains("verbatim")
                || lower.contains("listing")
                || lower.contains("code")
                || lower.contains("minted")
            {
                EnvKind::Verbatim
            } else {
                EnvKind::Text
            }
        }
    }
}

/// Environments in which `&` is an alignment tab (text-mode ones; math ones are skipped
/// before this matters, but are included for completeness).
pub(crate) fn is_alignment_env(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("tabular")
        || lower.contains("tabu")
        || lower.contains("tblr")
        || lower.contains("longtable")
        || lower.contains("array")
        || lower.contains("matrix")
        || lower.contains("align")
        || lower.contains("eqnarray")
        || lower.contains("cases")
        || lower.contains("split")
        || lower == "halign"
}

/// Well-known environments whose content is plain text mode (no alignment).
pub(crate) fn is_known_text_env(name: &str) -> bool {
    matches!(
        name.trim_end_matches('*'),
        "document"
            | "itemize"
            | "enumerate"
            | "description"
            | "compactitem"
            | "compactenum"
            | "figure"
            | "table"
            | "center"
            | "flushleft"
            | "flushright"
            | "quote"
            | "quotation"
            | "verse"
            | "abstract"
            | "minipage"
            | "frame"
            | "block"
            | "alertblock"
            | "exampleblock"
            | "theorem"
            | "lemma"
            | "proof"
            | "definition"
            | "corollary"
            | "proposition"
            | "remark"
            | "example"
            | "note"
            | "titlepage"
            | "multicols"
            | "subfigure"
            | "subtable"
            | "wrapfigure"
            | "wraptable"
            | "sidewaysfigure"
            | "sidewaystable"
            | "landscape"
            | "tiny"
            | "scriptsize"
            | "footnotesize"
            | "small"
            | "normalsize"
            | "large"
            | "Large"
            | "LARGE"
            | "huge"
            | "Huge"
            | "columns"
            | "column"
            | "appendices"
            | "refsection"
            | "spacing"
            | "singlespace"
            | "doublespace"
            | "onehalfspace"
            | "subequations"
    )
}

/// Float environments (for the `\label`-before-`\caption` check).
pub(crate) fn is_float_env(name: &str) -> bool {
    matches!(
        name.trim_end_matches('*'),
        "figure"
            | "table"
            | "wrapfigure"
            | "wraptable"
            | "subfigure"
            | "subtable"
            | "sidewaysfigure"
            | "sidewaystable"
            | "SCfigure"
            | "SCtable"
            | "listing"
    )
}

/// Arguments that follow `\begin{name}`.
pub(crate) fn env_args(name: &str) -> &'static [Arg] {
    match name {
        "tabular" | "longtable" | "array" | "supertabular" | "supertabular*" | "xtabular"
        | "NiceTabular" | "tblr" | "longtblr" | "talltblr" => &[Opt, Skip, Opt],
        "tabular*" | "tabularx" | "tabulary" | "xltabular" | "NiceTabular*" | "NiceTabularX" => {
            &[Skip, Opt, Skip]
        }
        "minipage" => &[Opt, Opt, Opt, Skip],
        "wrapfigure" | "wraptable" => &[Opt, Skip, Opt, Skip],
        "subfigure" | "subtable" | "column" => &[Opt, Skip],
        "multicols" | "multicols*" => &[Skip, Opt, Opt],
        "list" => &[Skip, Skip],
        "adjustbox" => &[Skip],
        "spacing" => &[Skip],
        _ => &[Opt],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents() {
        assert_eq!(compose_accent("'", 'e'), Some('é'));
        assert_eq!(compose_accent("\"", 'o'), Some('ö'));
        assert_eq!(compose_accent("c", 'c'), Some('ç'));
        assert_eq!(compose_accent("'", 'ı'), Some('í'));
        assert_eq!(compose_accent("'", 'q'), None);
    }

    #[test]
    fn env_classes() {
        assert_eq!(env_kind("align*"), EnvKind::Math);
        assert_eq!(env_kind("lstlisting"), EnvKind::Verbatim);
        assert_eq!(env_kind("pythoncode"), EnvKind::Verbatim);
        assert_eq!(env_kind("itemize"), EnvKind::Text);
        assert!(is_alignment_env("tabularx"));
        assert!(!is_alignment_env("table"));
        assert!(is_cite("citep"));
        assert!(is_cite("Parencite"));
        assert!(!is_cite("section"));
    }
}
