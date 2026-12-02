//! Rule-based knowledge base that explains TeX/LaTeX/BibTeX/biber messages.
//!
//! [`hint_for`] matches an entry's message against an ordered list of rules (first match wins). Rules
//! use the concrete details of the entry: the undefined command extracted from TeX's context lines
//! (with the package that defines it, or the closest known command for typos), the missing file and
//! its type, the unknown Unicode character, the overfull amount, the undefined key, and so on.

use crate::logparse::{Hint, LogEntry, LogLevel};
use once_cell::sync::Lazy;
use regex::{Captures, Regex};
use std::collections::HashMap;

// ---------------------------------------------------------------------------------------------
// Documentation links (only well-established pages)
// ---------------------------------------------------------------------------------------------

const WB_ERRORS: &str = "https://en.wikibooks.org/wiki/LaTeX/Errors_and_Warnings";
const WB_MATH: &str = "https://en.wikibooks.org/wiki/LaTeX/Mathematics";
const WB_ADVMATH: &str = "https://en.wikibooks.org/wiki/LaTeX/Advanced_Mathematics";
const WB_TABLES: &str = "https://en.wikibooks.org/wiki/LaTeX/Tables";
const WB_FLOATS: &str = "https://en.wikibooks.org/wiki/LaTeX/Floats,_Figures_and_Captions";
const WB_GRAPHICS: &str = "https://en.wikibooks.org/wiki/LaTeX/Importing_Graphics";
const WB_BIB: &str = "https://en.wikibooks.org/wiki/LaTeX/Bibliography_Management";
const WB_REFS: &str = "https://en.wikibooks.org/wiki/LaTeX/Labels_and_Cross-referencing";
const WB_FONTS: &str = "https://en.wikibooks.org/wiki/LaTeX/Fonts";
const WB_SPECIAL: &str = "https://en.wikibooks.org/wiki/LaTeX/Special_Characters";
const WB_LISTS: &str = "https://en.wikibooks.org/wiki/LaTeX/List_Structures";
const WB_MACROS: &str = "https://en.wikibooks.org/wiki/LaTeX/Macros";
const WB_HYPERLINKS: &str = "https://en.wikibooks.org/wiki/LaTeX/Hyperlinks";
const WB_COLORS: &str = "https://en.wikibooks.org/wiki/LaTeX/Colors";
const WB_MODULAR: &str = "https://en.wikibooks.org/wiki/LaTeX/Modular_Documents";
const WB_TEXTFMT: &str = "https://en.wikibooks.org/wiki/LaTeX/Text_Formatting";
const WB_INTL: &str = "https://en.wikibooks.org/wiki/LaTeX/Internationalization";
const WB_PKGS: &str = "https://en.wikibooks.org/wiki/LaTeX/Installing_Extra_Packages";
const WB_TIKZ: &str = "https://en.wikibooks.org/wiki/LaTeX/PGF/TikZ";
const WB_PAGELAYOUT: &str = "https://en.wikibooks.org/wiki/LaTeX/Page_Layout";
const WB_DOCSTRUCT: &str = "https://en.wikibooks.org/wiki/LaTeX/Document_Structure";
const WB_COUNTERS: &str = "https://en.wikibooks.org/wiki/LaTeX/Counters";
const WB_LENGTHS: &str = "https://en.wikibooks.org/wiki/LaTeX/Lengths";
const WB_SOURCE: &str = "https://en.wikibooks.org/wiki/LaTeX/Source_Code_Listings";
const OL_BIBTEX: &str = "https://www.overleaf.com/learn/latex/Bibliography_management_with_bibtex";
const OL_BIBLATEX: &str =
    "https://www.overleaf.com/learn/latex/Bibliography_management_with_biblatex";
const OL_NATBIB: &str = "https://www.overleaf.com/learn/latex/Bibliography_management_with_natbib";
const OL_XELATEX: &str = "https://www.overleaf.com/learn/latex/XeLaTeX";
const OL_IMAGES: &str = "https://www.overleaf.com/learn/latex/Inserting_Images";
const OL_TABLES: &str = "https://www.overleaf.com/learn/latex/Tables";
const OL_XREF: &str =
    "https://www.overleaf.com/learn/latex/Cross_referencing_sections,_equations_and_floats";
const OL_POSITION: &str = "https://www.overleaf.com/learn/latex/Positioning_images_and_tables";
const OL_LISTS: &str = "https://www.overleaf.com/learn/latex/Lists";
const OL_MATH: &str = "https://www.overleaf.com/learn/latex/Mathematical_expressions";
const OL_ALIGN: &str = "https://www.overleaf.com/learn/latex/Aligning_equations_with_amsmath";
const OL_HYPERLINKS: &str = "https://www.overleaf.com/learn/latex/Hyperlinks";
const OL_MINTED: &str = "https://www.overleaf.com/learn/latex/Code_Highlighting_with_minted";
const OL_LINEBREAKS: &str = "https://www.overleaf.com/learn/latex/Line_breaks_and_blank_spaces";
const OL_LARGE: &str = "https://www.overleaf.com/learn/latex/Management_in_a_large_project";
const OL_PAGESIZE: &str = "https://www.overleaf.com/learn/latex/Page_size_and_margins";
const OL_HEADERS: &str = "https://www.overleaf.com/learn/latex/Headers_and_footers";
const OL_INTL: &str = "https://www.overleaf.com/learn/latex/International_language_support";
const OL_TIKZ: &str = "https://www.overleaf.com/learn/latex/TikZ_package";
const OL_COMMANDS: &str = "https://www.overleaf.com/learn/latex/Commands";
const OL_ENVS: &str = "https://www.overleaf.com/learn/latex/Environments";

// ---------------------------------------------------------------------------------------------
// Command / environment / package knowledge
// ---------------------------------------------------------------------------------------------

/// Well-known commands and where they come from. The value is a package name (optionally with an
/// option in brackets, `xcolor[table]`), or `class:<name>` for class-specific commands, or
/// `define:<code>` for common commands that are not standard and must be defined by the user.
#[rustfmt::skip]
const CMD_PACKAGES: &[(&str, &str)] = &[
    // graphicx
    ("includegraphics", "graphicx"), ("graphicspath", "graphicx"), ("rotatebox", "graphicx"),
    ("scalebox", "graphicx"), ("resizebox", "graphicx"), ("reflectbox", "graphicx"),
    ("DeclareGraphicsExtensions", "graphicx"),
    // xcolor
    ("textcolor", "xcolor"), ("color", "xcolor"), ("colorbox", "xcolor"), ("fcolorbox", "xcolor"),
    ("definecolor", "xcolor"), ("pagecolor", "xcolor"), ("colorlet", "xcolor"),
    ("rowcolor", "xcolor[table]"), ("cellcolor", "xcolor[table]"), ("rowcolors", "xcolor[table]"),
    // hyperref / url
    ("href", "hyperref"), ("autoref", "hyperref"), ("hypersetup", "hyperref"), ("hyperref", "hyperref"),
    ("hypertarget", "hyperref"), ("hyperlink", "hyperref"), ("nameref", "hyperref"),
    ("phantomsection", "hyperref"), ("texorpdfstring", "hyperref"), ("pdfbookmark", "hyperref"),
    ("url", "url"), ("urlstyle", "url"),
    // amsmath
    ("text", "amsmath"), ("eqref", "amsmath"), ("DeclareMathOperator", "amsmath"),
    ("operatorname", "amsmath"), ("boxed", "amsmath"), ("numberwithin", "amsmath"), ("tag", "amsmath"),
    ("intertext", "amsmath"), ("dfrac", "amsmath"), ("tfrac", "amsmath"), ("binom", "amsmath"),
    ("dbinom", "amsmath"), ("tbinom", "amsmath"), ("cfrac", "amsmath"), ("overset", "amsmath"),
    ("underset", "amsmath"), ("xrightarrow", "amsmath"), ("xleftarrow", "amsmath"),
    ("substack", "amsmath"), ("iint", "amsmath"), ("iiint", "amsmath"), ("allowdisplaybreaks", "amsmath"),
    ("genfrac", "amsmath"), ("boldsymbol", "amsmath"), ("lVert", "amsmath"), ("rVert", "amsmath"),
    ("lvert", "amsmath"), ("rvert", "amsmath"), ("sideset", "amsmath"), ("nobreakdash", "amsmath"),
    // amssymb
    ("mathbb", "amssymb"), ("mathfrak", "amssymb"), ("varnothing", "amssymb"), ("leqslant", "amssymb"),
    ("geqslant", "amssymb"), ("therefore", "amssymb"), ("because", "amssymb"), ("square", "amssymb"),
    ("blacksquare", "amssymb"), ("lesssim", "amssymb"), ("gtrsim", "amssymb"), ("nexists", "amssymb"),
    ("checkmark", "amssymb"), ("complement", "amssymb"), ("triangleq", "amssymb"),
    ("curvearrowright", "amssymb"), ("nmid", "amssymb"), ("nleq", "amssymb"), ("ngeq", "amssymb"),
    ("lll", "amssymb"), ("ggg", "amssymb"), ("Box", "amssymb"), ("Diamond", "amssymb"),
    // amsthm
    ("theoremstyle", "amsthm"), ("qedhere", "amsthm"), ("qedsymbol", "amsthm"), ("qed", "amsthm"),
    ("newtheoremstyle", "amsthm"),
    // mathtools
    ("coloneqq", "mathtools"), ("Coloneqq", "mathtools"), ("eqqcolon", "mathtools"),
    ("mathclap", "mathtools"), ("mathllap", "mathtools"), ("mathrlap", "mathtools"),
    ("DeclarePairedDelimiter", "mathtools"), ("shortintertext", "mathtools"), ("prescript", "mathtools"),
    ("vcentcolon", "mathtools"), ("xmapsto", "mathtools"), ("underbracket", "mathtools"),
    ("bm", "bm"),
    // tables
    ("toprule", "booktabs"), ("midrule", "booktabs"), ("bottomrule", "booktabs"), ("cmidrule", "booktabs"),
    ("addlinespace", "booktabs"), ("specialrule", "booktabs"), ("multirow", "multirow"),
    ("newcolumntype", "array"), ("arraybackslash", "array"), ("makecell", "makecell"), ("thead", "makecell"),
    // siunitx
    ("SI", "siunitx"), ("si", "siunitx"), ("num", "siunitx"), ("ang", "siunitx"), ("qty", "siunitx"),
    ("unit", "siunitx"), ("sisetup", "siunitx"), ("qtyrange", "siunitx"), ("numrange", "siunitx"),
    ("SIrange", "siunitx"), ("tablenum", "siunitx"), ("qtylist", "siunitx"),
    // natbib
    ("citep", "natbib"), ("citet", "natbib"), ("citealt", "natbib"), ("citealp", "natbib"),
    ("citeyearpar", "natbib"), ("Citet", "natbib"), ("Citep", "natbib"), ("bibpunct", "natbib"),
    ("setcitestyle", "natbib"), ("citeauthor", "natbib"), ("citeyear", "natbib"),
    // biblatex
    ("printbibliography", "biblatex"), ("addbibresource", "biblatex"), ("autocite", "biblatex"),
    ("parencite", "biblatex"), ("textcite", "biblatex"), ("footcite", "biblatex"),
    ("Textcite", "biblatex"), ("Parencite", "biblatex"), ("Autocite", "biblatex"),
    ("fullcite", "biblatex"), ("smartcite", "biblatex"), ("supercite", "biblatex"),
    ("citetitle", "biblatex"), ("ExecuteBibliographyOptions", "biblatex"),
    ("DeclareFieldFormat", "biblatex"), ("defbibheading", "biblatex"), ("printbibheading", "biblatex"),
    ("cites", "biblatex"),
    // cross references
    ("cref", "cleveref"), ("Cref", "cleveref"), ("crefrange", "cleveref"), ("Crefrange", "cleveref"),
    ("cpageref", "cleveref"), ("crefname", "cleveref"), ("Crefname", "cleveref"),
    ("labelcref", "cleveref"), ("namecref", "cleveref"), ("vref", "varioref"), ("vpageref", "varioref"),
    // layout
    ("geometry", "geometry"), ("newgeometry", "geometry"), ("restoregeometry", "geometry"),
    ("fancyhf", "fancyhdr"), ("fancyhead", "fancyhdr"), ("fancyfoot", "fancyhdr"),
    ("fancypagestyle", "fancyhdr"), ("lhead", "fancyhdr"), ("chead", "fancyhdr"), ("rhead", "fancyhdr"),
    ("lfoot", "fancyhdr"), ("cfoot", "fancyhdr"), ("rfoot", "fancyhdr"),
    ("onehalfspacing", "setspace"), ("doublespacing", "setspace"), ("singlespacing", "setspace"),
    ("setstretch", "setspace"), ("setlist", "enumitem"), ("newlist", "enumitem"),
    ("setlistdepth", "enumitem"), ("titleformat", "titlesec"), ("titlespacing", "titlesec"),
    ("titlelabel", "titlesec"), ("columnbreak", "multicol"),
    // floats & captions
    ("captionsetup", "caption"), ("captionof", "caption"), ("DeclareCaptionFormat", "caption"),
    ("DeclareCaptionLabelFormat", "caption"), ("subcaptionbox", "subcaption"), ("subref", "subcaption"),
    ("subcaption", "subcaption"), ("subfloat", "subfig"), ("restylefloat", "float"),
    ("floatstyle", "float"), ("newfloat", "float"), ("FloatBarrier", "placeins"),
    ("afterpage", "afterpage"), ("needspace", "needspace"),
    // TikZ / pgfplots
    ("tikz", "tikz"), ("usetikzlibrary", "tikz"), ("tikzset", "tikz"), ("draw", "tikz"), ("node", "tikz"),
    ("filldraw", "tikz"), ("foreach", "tikz"), ("pgfmathsetmacro", "tikz"), ("tikzstyle", "tikz"),
    ("pgfmathparse", "tikz"), ("shade", "tikz"), ("coordinate", "tikz"),
    ("pgfplotsset", "pgfplots"), ("addplot", "pgfplots"), ("addlegendentry", "pgfplots"),
    ("pgfplotstableread", "pgfplotstable"), ("pgfplotstabletypeset", "pgfplotstable"),
    // code
    ("lstinputlisting", "listings"), ("lstset", "listings"), ("lstinline", "listings"),
    ("lstdefinestyle", "listings"), ("lstdefinelanguage", "listings"), ("lstnewenvironment", "listings"),
    ("lstlistoflistings", "listings"), ("mintinline", "minted"), ("inputminted", "minted"),
    ("setminted", "minted"), ("usemintedstyle", "minted"), ("newminted", "minted"),
    ("verbatiminput", "verbatim"), ("VerbatimInput", "fancyvrb"), ("fvset", "fancyvrb"),
    // algorithms
    ("State", "algpseudocode"), ("If", "algpseudocode"), ("ElsIf", "algpseudocode"),
    ("EndIf", "algpseudocode"), ("For", "algpseudocode"), ("ForAll", "algpseudocode"),
    ("EndFor", "algpseudocode"), ("While", "algpseudocode"), ("EndWhile", "algpseudocode"),
    ("Require", "algpseudocode"), ("Ensure", "algpseudocode"), ("Return", "algpseudocode"),
    ("Function", "algpseudocode"), ("EndFunction", "algpseudocode"), ("Procedure", "algpseudocode"),
    ("EndProcedure", "algpseudocode"), ("Call", "algpseudocode"), ("Comment", "algpseudocode"),
    ("Statex", "algpseudocode"), ("Repeat", "algpseudocode"), ("Until", "algpseudocode"),
    ("STATE", "algorithmic"), ("IF", "algorithmic"), ("ENDIF", "algorithmic"), ("FOR", "algorithmic"),
    ("ENDFOR", "algorithmic"), ("REQUIRE", "algorithmic"), ("ENSURE", "algorithmic"),
    ("RETURN", "algorithmic"), ("WHILE", "algorithmic"), ("ENDWHILE", "algorithmic"),
    ("KwIn", "algorithm2e"), ("KwOut", "algorithm2e"), ("KwData", "algorithm2e"),
    ("KwResult", "algorithm2e"), ("KwRet", "algorithm2e"), ("SetAlgoLined", "algorithm2e"),
    ("SetKwInOut", "algorithm2e"), ("DontPrintSemicolon", "algorithm2e"),
    ("SetKwFunction", "algorithm2e"), ("eIf", "algorithm2e"), ("uIf", "algorithm2e"),
    ("SetKw", "algorithm2e"), ("listofalgorithms", "algorithm"),
    // text tools
    ("todo", "todonotes"), ("missingfigure", "todonotes"), ("listoftodos", "todonotes"),
    ("xspace", "xspace"), ("uline", "ulem"), ("uuline", "ulem"), ("sout", "ulem"), ("xout", "ulem"),
    ("uwave", "ulem"), ("hl", "soul"), ("st", "soul"), ("sethlcolor", "soul"), ("so", "soul"),
    ("lipsum", "lipsum"), ("blindtext", "blindtext"), ("Blindtext", "blindtext"),
    ("enquote", "csquotes"), ("textquote", "csquotes"), ("blockquote", "csquotes"),
    ("MakeOuterQuote", "csquotes"), ("justifying", "ragged2e"), ("RaggedRight", "ragged2e"),
    ("RaggedLeft", "ragged2e"), ("Centering", "ragged2e"), ("hyp", "hyphenat"),
    ("lettrine", "lettrine"), ("epigraph", "epigraph"), ("affil", "authblk"), ("Tree", "qtree"),
    ("adjustbox", "adjustbox"), ("DTMnow", "datetime2"), ("regtotcounter", "totcount"),
    ("mathlarger", "relsize"), ("widthof", "calc"), ("heightof", "calc"), ("tabto", "tabto"),
    ("includepdf", "pdfpages"), ("includesvg", "svg"), ("subfile", "subfiles"), ("import", "import"),
    ("subimport", "import"), ("inputfrom", "import"), ("subinputfrom", "import"),
    // languages and fonts
    ("selectlanguage", "babel"), ("foreignlanguage", "babel"), ("setmainlanguage", "polyglossia"),
    ("setotherlanguage", "polyglossia"), ("setmainfont", "fontspec"), ("setsansfont", "fontspec"),
    ("setmonofont", "fontspec"), ("fontspec", "fontspec"), ("newfontfamily", "fontspec"),
    ("defaultfontfeatures", "fontspec"), ("addfontfeatures", "fontspec"), ("setCJKmainfont", "xeCJK"),
    ("setmathfont", "unicode-math"), ("microtypesetup", "microtype"), ("textls", "microtype"),
    // symbols
    ("celsius", "gensymb"), ("degree", "gensymb"), ("ohm", "gensymb"), ("micro", "gensymb"),
    ("perthousand", "gensymb"), ("upalpha", "upgreek"), ("upmu", "upgreek"), ("uppi", "upgreek"),
    ("upbeta", "upgreek"), ("dv", "physics"), ("pdv", "physics"), ("expval", "physics"),
    ("mqty", "physics"), ("vb", "physics"), ("dd", "physics"), ("bra", "braket"), ("ket", "braket"),
    ("braket", "braket"), ("Braket", "braket"), ("oiint", "esint"), ("cancel", "cancel"),
    ("bcancel", "cancel"), ("xcancel", "cancel"), ("cancelto", "cancel"), ("sfrac", "xfrac"),
    ("nicefrac", "nicefrac"), ("mathscr", "mathrsfs"), ("mathds", "dsfont"), ("mathbbm", "bbm"),
    ("llbracket", "stmaryrd"), ("rrbracket", "stmaryrd"), ("ce", "mhchem"), ("pu", "mhchem"),
    ("chemfig", "chemfig"), ("ding", "pifont"), ("euro", "eurosym"), ("faGithub", "fontawesome5"),
    ("faEnvelope", "fontawesome5"), ("faPhone", "fontawesome5"), ("faLinkedin", "fontawesome5"),
    ("faIcon", "fontawesome5"), ("orcidlink", "orcidlink"), ("qrcode", "qrcode"),
    // boxes
    ("tcbset", "tcolorbox"), ("newtcolorbox", "tcolorbox"), ("tcbuselibrary", "tcolorbox"),
    ("tcbox", "tcolorbox"),
    // glossaries, acronyms, indexes
    ("newglossaryentry", "glossaries"), ("gls", "glossaries"), ("Gls", "glossaries"),
    ("glspl", "glossaries"), ("Glspl", "glossaries"), ("printglossary", "glossaries"),
    ("printglossaries", "glossaries"), ("makeglossaries", "glossaries"), ("newacronym", "glossaries"),
    ("acrshort", "glossaries"), ("acrlong", "glossaries"), ("acrfull", "glossaries"),
    ("ac", "acronym"), ("acs", "acronym"), ("acl", "acronym"), ("acf", "acronym"), ("acro", "acronym"),
    ("acp", "acronym"), ("nomenclature", "nomencl"), ("printnomenclature", "nomencl"),
    ("makenomenclature", "nomencl"), ("printindex", "imakeidx"),
    // programming
    ("AtBeginEnvironment", "etoolbox"), ("AtEndEnvironment", "etoolbox"), ("appto", "etoolbox"),
    ("preto", "etoolbox"), ("newtoggle", "etoolbox"), ("toggletrue", "etoolbox"),
    ("togglefalse", "etoolbox"), ("iftoggle", "etoolbox"), ("patchcmd", "etoolbox"),
    ("apptocmd", "etoolbox"), ("pretocmd", "etoolbox"), ("ifstrequal", "etoolbox"),
    ("ifdefempty", "etoolbox"), ("AtEndPreamble", "etoolbox"), ("newbool", "etoolbox"),
    ("setbool", "etoolbox"), ("ifbool", "etoolbox"), ("ifthenelse", "ifthen"), ("whiledo", "ifthen"),
    ("newboolean", "ifthen"), ("setboolean", "ifthen"), ("IfSubStr", "xstring"), ("StrLen", "xstring"),
    ("StrSubstitute", "xstring"), ("IfStrEq", "xstring"),
    // classes
    ("pause", "class:beamer"), ("frametitle", "class:beamer"), ("framesubtitle", "class:beamer"),
    ("onslide", "class:beamer"), ("only", "class:beamer"), ("uncover", "class:beamer"),
    ("usetheme", "class:beamer"), ("usecolortheme", "class:beamer"), ("usefonttheme", "class:beamer"),
    ("setbeamertemplate", "class:beamer"), ("setbeamercolor", "class:beamer"), ("alert", "class:beamer"),
    ("visible", "class:beamer"), ("invisible", "class:beamer"), ("chapter", "class:report"),
    ("IEEEPARstart", "class:IEEEtran"), ("IEEEoverridecommandlockouts", "class:IEEEtran"),
    // common user-defined shorthands
    ("R", "define:\\newcommand{\\R}{\\mathbb{R}} (needs amssymb)"),
    ("N", "define:\\newcommand{\\N}{\\mathbb{N}} (needs amssymb)"),
    ("Z", "define:\\newcommand{\\Z}{\\mathbb{Z}} (needs amssymb)"),
    ("Q", "define:\\newcommand{\\Q}{\\mathbb{Q}} (needs amssymb)"),
    ("E", "define:\\newcommand{\\E}{\\mathbb{E}} (needs amssymb)"),
    ("argmax", "define:\\DeclareMathOperator*{\\argmax}{arg\\,max} (needs amsmath)"),
    ("argmin", "define:\\DeclareMathOperator*{\\argmin}{arg\\,min} (needs amsmath)"),
    ("abs", "define:\\DeclarePairedDelimiter{\\abs}{\\lvert}{\\rvert} (needs mathtools)"),
    ("norm", "define:\\DeclarePairedDelimiter{\\norm}{\\lVert}{\\rVert} (needs mathtools)"),
    ("diff", "define:\\newcommand{\\diff}{\\mathop{}\\!\\mathrm{d}}"),
    ("keywords", "class:a journal class (e.g. elsarticle uses \\begin{keyword}, IEEEtran uses \\begin{IEEEkeywords})"),
];

/// Environments and the package that provides them.
#[rustfmt::skip]
const ENV_PACKAGES: &[(&str, &str)] = &[
    ("align", "amsmath"), ("align*", "amsmath"), ("equation*", "amsmath"), ("gather", "amsmath"),
    ("gather*", "amsmath"), ("multline", "amsmath"), ("multline*", "amsmath"), ("flalign", "amsmath"),
    ("flalign*", "amsmath"), ("alignat", "amsmath"), ("alignat*", "amsmath"), ("split", "amsmath"),
    ("aligned", "amsmath"), ("gathered", "amsmath"), ("pmatrix", "amsmath"), ("bmatrix", "amsmath"),
    ("vmatrix", "amsmath"), ("Vmatrix", "amsmath"), ("Bmatrix", "amsmath"), ("matrix", "amsmath"),
    ("smallmatrix", "amsmath"), ("cases", "amsmath"), ("subequations", "amsmath"),
    ("dcases", "mathtools"), ("psmallmatrix", "mathtools"), ("proof", "amsthm"),
    ("tikzpicture", "tikz"), ("scope", "tikz"), ("axis", "pgfplots"), ("lstlisting", "listings"),
    ("minted", "minted"), ("algorithm", "algorithm"), ("algorithmic", "algpseudocode"),
    ("subfigure", "subcaption"), ("subtable", "subcaption"), ("wrapfigure", "wrapfig"),
    ("wraptable", "wrapfig"), ("multicols", "multicol"), ("multicols*", "multicol"),
    ("longtable", "longtable"), ("tabularx", "tabularx"), ("tabulary", "tabulary"), ("tblr", "tabularray"),
    ("landscape", "pdflscape"), ("sidewaysfigure", "rotating"), ("sidewaystable", "rotating"),
    ("comment", "comment"), ("tcolorbox", "tcolorbox"), ("mdframed", "mdframed"), ("framed", "framed"),
    ("adjustwidth", "changepage"), ("doublespace", "setspace"), ("onehalfspace", "setspace"),
    ("singlespace", "setspace"), ("spacing", "setspace"), ("tikzcd", "tikz-cd"),
    ("circuitikz", "circuitikz"), ("forest", "forest"), ("ganttchart", "pgfgantt"),
    ("Verbatim", "fancyvrb"), ("appendices", "appendix"), ("CJK", "CJK"), ("otherlanguage", "babel"),
    ("refsection", "biblatex"), ("threeparttable", "threeparttable"), ("tablenotes", "threeparttable"),
    ("empheq", "empheq"), ("dmath", "breqn"), ("mathpar", "mathpartir"), ("prooftree", "bussproofs"),
    ("enumerate*", "enumitem[inline]"), ("itemize*", "enumitem[inline]"),
    ("frame", "class:beamer"), ("columns", "class:beamer"), ("column", "class:beamer"),
    ("block", "class:beamer"), ("IEEEkeywords", "class:IEEEtran"),
    ("theorem", "define:\\newtheorem{theorem}{Theorem}"), ("lemma", "define:\\newtheorem{lemma}{Lemma}"),
    ("definition", "define:\\newtheorem{definition}{Definition}"),
    ("corollary", "define:\\newtheorem{corollary}{Corollary}"),
    ("proposition", "define:\\newtheorem{proposition}{Proposition}"),
    ("remark", "define:\\newtheorem{remark}{Remark}"), ("example", "define:\\newtheorem{example}{Example}"),
];

/// Kernel/standard-class commands used for typo detection.
#[rustfmt::skip]
const KERNEL_COMMANDS: &[&str] = &[
    "section", "subsection", "subsubsection", "paragraph", "subparagraph", "part", "textbf", "textit",
    "emph", "underline", "texttt", "textsc", "textrm", "textsf", "textsl", "textup", "textnormal",
    "mathrm", "mathbf", "mathit", "mathsf", "mathtt", "mathcal", "begin", "end", "label", "ref",
    "pageref", "cite", "nocite", "bibliography", "bibliographystyle", "caption", "centering", "item",
    "footnote", "footnotemark", "footnotetext", "frac", "sqrt", "sum", "prod", "int", "oint", "lim",
    "infty", "partial", "nabla", "alpha", "beta", "gamma", "delta", "epsilon", "varepsilon", "zeta",
    "eta", "theta", "vartheta", "iota", "kappa", "lambda", "mu", "nu", "xi", "pi", "rho", "sigma",
    "tau", "upsilon", "phi", "varphi", "chi", "psi", "omega", "Gamma", "Delta", "Theta", "Lambda",
    "Xi", "Pi", "Sigma", "Phi", "Psi", "Omega", "left", "right", "big", "Big", "bigg", "Bigg", "cdot",
    "cdots", "ldots", "dots", "vdots", "ddots", "times", "div", "pm", "mp", "leq", "geq", "neq",
    "approx", "equiv", "sim", "simeq", "propto", "in", "notin", "subset", "subseteq", "supset",
    "supseteq", "cup", "cap", "setminus", "emptyset", "forall", "exists", "neg", "land", "lor",
    "rightarrow", "leftarrow", "Rightarrow", "Leftarrow", "leftrightarrow", "Leftrightarrow",
    "mapsto", "to", "hat", "bar", "vec", "dot", "ddot", "tilde", "widehat", "widetilde", "overline",
    "underbrace", "overbrace", "newcommand", "renewcommand", "providecommand", "newenvironment",
    "renewenvironment", "def", "let", "usepackage", "documentclass", "input", "include",
    "includeonly", "maketitle", "title", "author", "date", "thanks", "tableofcontents",
    "listoffigures", "listoftables", "appendix", "newpage", "clearpage", "cleardoublepage",
    "pagebreak", "linebreak", "newline", "noindent", "indent", "vspace", "hspace", "vfill", "hfill",
    "smallskip", "medskip", "bigskip", "quad", "qquad", "hline", "cline", "multicolumn",
    "tabularnewline", "small", "footnotesize", "scriptsize", "tiny", "large", "Large", "LARGE",
    "huge", "Huge", "normalsize", "setlength", "addtolength", "setcounter", "addtocounter",
    "stepcounter", "refstepcounter", "newcounter", "value", "arabic", "roman", "Roman", "alph",
    "Alph", "thepage", "pagestyle", "thispagestyle", "pagenumbering", "markboth", "markright",
    "raggedright", "raggedleft", "mbox", "makebox", "fbox", "framebox", "parbox", "raisebox", "rule",
    "textwidth", "linewidth", "textheight", "columnwidth", "baselineskip", "parindent", "parskip",
    "today", "LaTeX", "TeX", "textbackslash", "textasciitilde", "newtheorem", "protect", "verb",
    "hbox", "vbox", "relax", "expandafter", "csname", "endcsname", "MakeUppercase", "MakeLowercase",
    "textsuperscript", "textsubscript", "sffamily", "rmfamily", "ttfamily", "bfseries", "mdseries",
    "itshape", "scshape", "upshape", "normalfont", "selectfont", "fontsize", "displaystyle",
    "textstyle", "scriptstyle", "limits", "nolimits", "ell", "Re", "Im", "hbar", "prime", "langle",
    "rangle", "lfloor", "rfloor", "lceil", "rceil", "lbrace", "rbrace", "vert", "Vert", "uparrow",
    "downarrow", "ast", "star", "circ", "bullet", "oplus", "otimes", "odot", "wedge", "vee", "bigcup",
    "bigcap", "bigoplus", "bigotimes", "log", "ln", "exp", "sin", "cos", "tan", "arcsin", "arccos",
    "arctan", "sinh", "cosh", "tanh", "max", "min", "sup", "inf", "det", "dim", "ker", "gcd", "arg",
    "deg", "Pr", "bmod", "pmod", "phantom", "hphantom", "vphantom", "addcontentsline",
    "addtocontents", "nonumber", "index", "makeindex", "sloppy", "hyphenation", "par", "endinput",
    "nobreak", "allowbreak", "AtBeginDocument", "AtEndDocument", "NewDocumentCommand",
    "RenewDocumentCommand", "typeout", "ensuremath", "bibitem", "settowidth", "newlength",
    "newsavebox", "savebox", "usebox", "stackrel", "not", "mathop", "leavevmode", "textcopyright",
    "textregistered", "texttrademark", "textendash", "textemdash", "textquotedblleft",
    "textquotedblright", "textdegree", "lq", "rq", "S", "P", "dag", "ddag", "copyright", "pounds",
];

static CMD_MAP: Lazy<HashMap<&'static str, &'static str>> =
    Lazy::new(|| CMD_PACKAGES.iter().copied().collect());
static ENV_MAP: Lazy<HashMap<&'static str, &'static str>> =
    Lazy::new(|| ENV_PACKAGES.iter().copied().collect());

/// Standard environments for typo detection.
#[rustfmt::skip]
const KERNEL_ENVS: &[&str] = &[
    "document", "itemize", "enumerate", "description", "figure", "figure*", "table", "table*",
    "tabular", "tabular*", "array", "equation", "eqnarray", "center", "flushleft", "flushright",
    "minipage", "quote", "quotation", "verse", "verbatim", "abstract", "titlepage",
    "thebibliography", "list", "picture", "math", "displaymath", "trivlist", "filecontents",
];

/// Popular packages, used to suggest the intended name for a misspelled `.sty`.
#[rustfmt::skip]
const POPULAR_PACKAGES: &[&str] = &[
    "amsmath", "amssymb", "amsthm", "amsfonts", "graphicx", "xcolor", "hyperref", "geometry",
    "booktabs", "multirow", "tabularx", "longtable", "array", "caption", "subcaption", "float",
    "wrapfig", "tikz", "pgfplots", "listings", "minted", "algorithm", "algpseudocode", "algorithm2e",
    "natbib", "biblatex", "cleveref", "varioref", "siunitx", "fontenc", "inputenc", "lmodern",
    "babel", "polyglossia", "fontspec", "unicode-math", "microtype", "setspace", "enumitem",
    "fancyhdr", "titlesec", "tocloft", "appendix", "csquotes", "url", "xurl", "mathtools", "bm",
    "physics", "braket", "cancel", "todonotes", "lipsum", "blindtext", "pdfpages", "subfiles",
    "import", "etoolbox", "xparse", "ifthen", "calc", "xspace", "ulem", "soul", "tcolorbox",
    "mdframed", "glossaries", "acronym", "nomencl", "makeidx", "imakeidx", "multicol", "placeins",
    "afterpage", "ragged2e", "rotating", "pdflscape", "lscape", "adjustbox", "makecell", "colortbl",
    "threeparttable", "dcolumn", "textcomp", "gensymb", "upgreek", "mathrsfs", "dsfont", "stmaryrd",
    "esint", "mhchem", "chemfig", "tikz-cd", "circuitikz", "forest", "qtree", "svg", "epstopdf",
    "standalone", "authblk", "orcidlink", "fontawesome5", "datetime2", "lastpage", "totcount",
    "fancyvrb", "verbatim", "comment", "xstring", "pifont", "eurosym", "marvosym", "tabularray",
];

#[rustfmt::skip]
const POPULAR_CLASSES: &[&str] = &[
    "article", "report", "book", "letter", "memoir", "beamer", "scrartcl", "scrreprt", "scrbook",
    "scrlttr2", "amsart", "amsbook", "IEEEtran", "elsarticle", "llncs", "acmart", "revtex4-2",
    "revtex4-1", "standalone", "moderncv", "exam", "tufte-book", "tufte-handout", "svjour3",
];

// ---------------------------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------------------------

fn hint(
    title: impl Into<String>,
    explanation: impl Into<String>,
    suggestions: Vec<String>,
    url: Option<&str>,
) -> Hint {
    Hint {
        title: title.into(),
        explanation: explanation.into(),
        suggestions,
        url: url.map(str::to_string),
    }
}

macro_rules! sv {
    ($($x:expr),* $(,)?) => { vec![$(String::from($x)),*] };
}

/// Optimal-string-alignment distance (Levenshtein + adjacent transpositions).
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (n, m) = (a.len(), b.len());
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[n][m]
}

/// Closest candidate within a length-dependent edit distance.
fn closest<'a>(word: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let len = word.chars().count();
    if len > 60 {
        return None;
    }
    let max = match len {
        0..=3 => 0,
        4..=6 => 1,
        _ => 2,
    };
    let lower = word.to_lowercase();
    let mut best: Option<(&str, usize)> = None;
    for c in candidates {
        if c == word {
            continue;
        }
        if c.to_lowercase() == lower {
            return Some(c);
        }
        if c.chars().count().abs_diff(len) > max {
            continue;
        }
        let d = edit_distance(word, c);
        if d <= max && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((c, d));
        }
    }
    best.map(|(c, _)| c)
}

/// Builds the `\usepackage` line for a package spec like `xcolor[table]`.
fn usepackage(spec: &str) -> String {
    match spec.split_once('[') {
        Some((name, opt)) => format!("\\usepackage[{}]{{{}}}", opt.trim_end_matches(']'), name),
        None => format!("\\usepackage{{{spec}}}"),
    }
}

fn pkg_name(spec: &str) -> &str {
    spec.split('[').next().unwrap_or(spec)
}

fn ctan(pkg: &str) -> String {
    format!("https://ctan.org/pkg/{}", pkg_name(pkg))
}

/// The TeX context lines of an error block: ("l.12 text before", "   text after").
fn context_pair(content: &str) -> Option<(&str, &str)> {
    static L_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^l\.\d+ ?(.*)$").expect("valid regex"));
    let mut lines = content.lines();
    while let Some(l) = lines.next() {
        if let Some(c) = L_RE.captures(l) {
            let before = c.get(1).map_or("", |m| m.as_str());
            let after = lines.next().unwrap_or("").trim();
            return Some((before, after));
        }
    }
    None
}

/// The first context line after the message (the innermost level TeX shows), without its label.
fn top_context_line(content: &str) -> Option<&str> {
    static LABEL_RE: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"^(?:l\.\d+|<[^>]*>|\\[A-Za-z@]+[^-]*->)\s?(.*)$").expect("valid regex")
    });
    let mut lines = content.lines().skip(1);
    while let Some(l) = lines.next() {
        if let Some(c) = LABEL_RE.captures(l) {
            let text = c.get(1).map_or("", |m| m.as_str());
            if text.trim().is_empty() && !l.starts_with("l.") {
                // e.g. "<write> " followed by the token list on the next line
                return lines.next().map(str::trim_end).or(Some(text));
            }
            return Some(text);
        }
    }
    None
}

/// Does the text before the undefined command look like a Windows path (`C:\Users`)?
fn looks_like_windows_path(content: &str, cs: &str) -> bool {
    let Some(line) = top_context_line(content) else {
        return false;
    };
    let needle = format!("\\{cs}");
    line.rfind(&needle)
        .is_some_and(|p| line[..p].ends_with(':') && line[..p].len() >= 2)
}

/// Extracts the undefined control sequence (without backslash) from an error's context.
pub(crate) fn undefined_command(content: &str) -> Option<String> {
    static CS_RE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"\\([A-Za-z@]+|[^A-Za-z@\s])").expect("valid regex"));
    let line = top_context_line(content)?;
    let last = CS_RE.captures_iter(line).last()?;
    Some(last.get(1)?.as_str().to_string())
}

/// The beginning of a runaway argument ("Runaway argument?" followed by the argument text).
fn runaway_text(content: &str) -> Option<String> {
    let mut lines = content.lines();
    while let Some(l) = lines.next() {
        if l.starts_with("Runaway ") {
            let t: String = lines.next()?.trim().chars().take(60).collect();
            return (!t.is_empty()).then_some(t);
        }
    }
    None
}

fn file_ext(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| !e.contains('/'))
        .unwrap_or_default()
}

fn loc(e: &LogEntry) -> String {
    match (&e.file, e.line) {
        (Some(f), Some(l)) => format!("{f}:{l}"),
        (Some(f), None) => f.clone(),
        (None, Some(l)) => format!("line {l}"),
        (None, None) => "the reported line".to_string(),
    }
}

// ---------------------------------------------------------------------------------------------
// Rule builders with logic
// ---------------------------------------------------------------------------------------------

fn undefined_cs_hint(e: &LogEntry) -> Hint {
    let url = Some(WB_ERRORS);
    let Some(cs) = undefined_command(&e.content) else {
        return hint(
            "Undefined control sequence",
            "LaTeX met a command it doesn't know: a typo, a missing \\usepackage, or a command used outside the class/package that defines it.",
            sv![
                format!("Look at the last command before the line break in the error context (at {}) and check its spelling.", loc(e)),
                "If the command comes from a package, add the corresponding \\usepackage{...} to the preamble.",
                "Commands are case-sensitive: \\Textbf is not \\textbf.",
            ],
            url,
        );
    };
    let title = format!("Undefined control sequence \\{cs}");
    if looks_like_windows_path(&e.content, &cs) {
        return hint(
            title,
            format!("A Windows path with backslashes (…:\\{cs}…) is being read as TeX commands."),
            sv![
                "Write paths with forward slashes in LaTeX: C:/Users/... (or better, relative paths like figures/plot.pdf).",
                "If the path comes from biblatex relaying a biber warning (in the .bbl), fix that biber warning (see the biber log); the error itself is harmless.",
            ],
            Some(WB_ERRORS),
        );
    }
    if let Some(spec) = CMD_MAP.get(cs.as_str()) {
        if let Some(class) = spec.strip_prefix("class:") {
            let (expl, sugg) = match class {
                "beamer" => (
                    format!("\\{cs} is a beamer command; it only works in slides made with the beamer class."),
                    sv![
                        "Use \\documentclass{beamer} for presentations.",
                        format!("If this is not a presentation, remove \\{cs}."),
                    ],
                ),
                "report" => (
                    format!("\\{cs} doesn't exist in the article class (it has no chapters)."),
                    sv![
                        "Use \\section instead, or switch to \\documentclass{report} / {book} / {memoir} / {scrreprt} for chapters.",
                    ],
                ),
                other => (
                    format!("\\{cs} is not a standard LaTeX command; it is provided by {other}."),
                    sv![
                        format!("Use the document class that provides \\{cs}, or remove it."),
                    ],
                ),
            };
            return hint(title, expl, sugg, Some(OL_COMMANDS));
        }
        if let Some(code) = spec.strip_prefix("define:") {
            return hint(
                title,
                format!("\\{cs} is a common shorthand but not a standard command — documents usually define it themselves."),
                sv![
                    format!("Define it in the preamble: {code}."),
                    "If you copied this from another project, copy its macro definitions too.",
                ],
                Some(WB_MACROS),
            );
        }
        let pkg = pkg_name(spec);
        let mut sugg = vec![format!("Add {} to the preamble.", usepackage(spec))];
        match pkg {
            "fontspec" | "unicode-math" | "xeCJK" => sugg.push(
                "This package needs XeLaTeX or LuaLaTeX: change the compiler in the project settings.".into(),
            ),
            "natbib" => sugg.push(
                "Or replace it with \\cite if you don't need natbib's author-year commands.".into(),
            ),
            "biblatex" => sugg.push(
                "Use \\usepackage[backend=biber]{biblatex} and \\addbibresource{refs.bib}; don't mix with natbib/\\bibliographystyle.".into(),
            ),
            "algpseudocode" => sugg.push(
                "Write pseudocode inside \\begin{algorithmic} ... \\end{algorithmic} (wrap in \\begin{algorithm} for a float).".into(),
            ),
            "tikz" => sugg.push(
                "TikZ drawing commands like \\draw and \\node only work inside \\begin{tikzpicture} ... \\end{tikzpicture}.".into(),
            ),
            "siunitx" => sugg.push(
                "siunitx v3 prefers \\qty{..}{..} and \\unit{..}; \\SI and \\si still work.".into(),
            ),
            _ => {}
        }
        sugg.push(format!("Check for a typo in \\{cs}."));
        return hint(
            title,
            format!("\\{cs} is defined by the {pkg} package, which is not loaded."),
            sugg,
            Some(&ctan(pkg)),
        );
    }
    let all = KERNEL_COMMANDS
        .iter()
        .copied()
        .chain(CMD_PACKAGES.iter().map(|(c, _)| *c));
    if let Some(best) = closest(&cs, all) {
        let mut sugg = vec![format!(
            "Did you mean \\{best}? Replace \\{cs} with \\{best}."
        )];
        if let Some(spec) = CMD_MAP.get(best) {
            if !spec.contains(':') {
                sugg.push(format!("\\{best} needs {}.", usepackage(spec)));
            }
        }
        sugg.push(format!(
            "If \\{cs} is your own macro, define it with \\newcommand before using it."
        ));
        return hint(
            title,
            format!("LaTeX doesn't know \\{cs} — it looks like a typo of \\{best}."),
            sugg,
            url,
        );
    }
    hint(
        title,
        format!("LaTeX doesn't know the command \\{cs}: it is misspelled, defined in a package that isn't loaded, or never defined."),
        sv![
            format!("Check the spelling of \\{cs} (commands are case-sensitive)."),
            format!("If \\{cs} comes from a package, add that package with \\usepackage; search CTAN for it."),
            format!("If it's your own macro, define it with \\newcommand{{\\{cs}}}{{...}} in the preamble."),
            "A missing space can glue a command to the following text: write \\LaTeX{} or \\LaTeX\\ instead of \\LaTeXtext.",
        ],
        url,
    )
}

fn env_undefined_hint(e: &LogEntry, c: &Captures<'_>) -> Hint {
    let env = c.get(1).map_or("", |m| m.as_str());
    let title = format!("Environment {env} undefined");
    if let Some(spec) = ENV_MAP.get(env) {
        if let Some(code) = spec.strip_prefix("define:") {
            return hint(
                title,
                format!("The {env} environment isn't predefined; theorem-like environments must be declared."),
                sv![
                    format!("Add to the preamble (with \\usepackage{{amsthm}}): {code}."),
                    "Copy the \\newtheorem declarations from your template if you use one.",
                ],
                Some(WB_ERRORS),
            );
        }
        if let Some(class) = spec.strip_prefix("class:") {
            return hint(
                title,
                format!("The {env} environment belongs to the {class} class."),
                sv![format!(
                    "Use \\documentclass{{{class}}} or remove the {env} environment."
                )],
                Some(OL_ENVS),
            );
        }
        let pkg = pkg_name(spec);
        return hint(
            title,
            format!("The {env} environment is provided by the {pkg} package, which is not loaded."),
            sv![
                format!("Add {} to the preamble.", usepackage(spec)),
                format!("Check the spelling of \\begin{{{env}}}."),
            ],
            Some(&ctan(pkg)),
        );
    }
    let all = KERNEL_ENVS
        .iter()
        .copied()
        .chain(ENV_PACKAGES.iter().map(|(c, _)| *c));
    if let Some(best) = closest(env, all) {
        let mut sugg = vec![format!(
            "Did you mean {best}? Use \\begin{{{best}}} ... \\end{{{best}}}."
        )];
        if let Some(spec) = ENV_MAP.get(best) {
            if !spec.contains(':') {
                sugg.push(format!("{best} needs {}.", usepackage(spec)));
            }
        }
        return hint(
            title,
            format!("There is no environment called {env}; it looks like a typo of {best}."),
            sugg,
            Some(OL_ENVS),
        );
    }
    hint(
        title,
        format!("There is no environment called {env}: it is misspelled, from a package that isn't loaded, or never defined."),
        sv![
            format!("Check the spelling in \\begin{{{env}}} at {}.", loc(e)),
            "Load the package that provides it, or define it with \\newenvironment / \\newtheorem.",
        ],
        Some(OL_ENVS),
    )
}

fn missing_file_hint(_e: &LogEntry, name: &str) -> Hint {
    let ext = file_ext(name);
    let stem = name.rsplit('/').next().unwrap_or(name);
    let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s);
    match ext.as_str() {
        "sty" => {
            let mut sugg = vec![
                format!("Install the package that provides {name} with the package manager (TeX Live: tlmgr install {stem})."),
            ];
            if let Some(best) = closest(stem, POPULAR_PACKAGES.iter().copied()) {
                sugg.insert(0, format!("Did you mean \\usepackage{{{best}}}? \"{stem}\" looks like a typo."));
            }
            sugg.push("If it is a custom style file from a journal template, upload the .sty file into the project folder.".into());
            hint(
                format!("Package {stem} not found"),
                format!("LaTeX can't find {name}: the package isn't installed or its name is misspelled."),
                sugg,
                Some(WB_PKGS),
            )
        }
        "cls" => {
            let mut sugg = vec![
                format!("Install the class with the package manager (TeX Live: tlmgr install {stem})."),
                format!("If it is a journal/university template, put {name} in the project folder next to the main file."),
            ];
            if let Some(best) = closest(stem, POPULAR_CLASSES.iter().copied()) {
                sugg.insert(0, format!("Did you mean \\documentclass{{{best}}}?"));
            }
            hint(
                format!("Document class {stem} not found"),
                format!("LaTeX can't find the class file {name}."),
                sugg,
                Some(WB_PKGS),
            )
        }
        "png" | "jpg" | "jpeg" | "pdf" | "eps" | "svg" | "gif" | "bmp" | "tif" | "tiff" => hint(
            format!("Image {name} not found"),
            "The image file passed to \\includegraphics doesn't exist at that path.",
            sv![
                format!("Check that {name} exists in the project and that the path is relative to the main .tex file (not to the chapter file)."),
                "File names are case-sensitive on many systems: Figure.PNG is not figure.png.",
                "If you use \\graphicspath{{figures/}}, keep the trailing slash and the double braces.",
                "Avoid spaces and special characters in image file names.",
            ],
            Some(OL_IMAGES),
        ),
        "tex" | "" => hint(
            format!("File {name} not found"),
            "An \\input/\\include/\\subfile points to a file that doesn't exist.",
            sv![
                format!("Check the path of {name}: it is resolved relative to the main .tex file's folder."),
                "Check the spelling and capitalization of folder and file names.",
                "\\include{chapters/intro} — don't add the .tex extension with \\include.",
            ],
            Some(WB_MODULAR),
        ),
        "bib" => hint(
            format!("Bibliography database {name} not found"),
            "The .bib file named in \\bibliography / \\addbibresource doesn't exist at that path.",
            sv![
                format!("Check that {name} exists and the path is relative to the main file."),
                "With BibTeX write \\bibliography{refs} (no extension); with biblatex write \\addbibresource{refs.bib} (with extension).",
            ],
            Some(WB_BIB),
        ),
        "bst" => hint(
            format!("Bibliography style {stem} not found"),
            format!("BibTeX can't find the style file {name}."),
            sv![
                format!("Check \\bibliographystyle{{{stem}}} for typos (common styles: plain, unsrt, alpha, abbrv, ieeetr, plainnat, apalike)."),
                format!("If it's a journal style, upload {name} into the project folder or install it (tlmgr install ...)."),
            ],
            Some(WB_BIB),
        ),
        "tfm" | "mf" | "pfb" | "otf" | "ttf" | "fd" | "enc" | "map" => hint(
            format!("Font file {name} not found"),
            "A font needed by the document is not installed.",
            sv![
                "Install the font package with the package manager.",
                "If you use \\usepackage[T1]{fontenc}, also install cm-super or load \\usepackage{lmodern}.",
            ],
            Some(WB_FONTS),
        ),
        _ => hint(
            format!("File {name} not found"),
            format!("A file required by the document ({name}) is missing."),
            sv![
                format!("If {name} belongs to a package, install that package with the package manager."),
                "If it is one of your files, check its path and capitalization.",
            ],
            Some(WB_PKGS),
        ),
    }
}

/// LaTeX replacements for characters that pdfLaTeX doesn't know.
fn unicode_replacement(cp: u32) -> Option<&'static str> {
    Some(match cp {
        0x00A0 => "~ (non-breaking space)",
        0x2009 | 0x202F => "\\, (thin space)",
        0x200B | 0xFEFF | 0x200E | 0x200F => {
            "nothing — it is an invisible character from copy-paste; delete it"
        }
        0x2010 | 0x2011 => "- (a normal hyphen)",
        0x2012 | 0x2013 => "-- (en dash)",
        0x2014 => "--- (em dash)",
        0x2212 => "$-$ (minus sign)",
        0x2018 => "` (left quote)",
        0x2019 => "' (right quote/apostrophe)",
        0x201C => "`` (left double quote)",
        0x201D => "'' (right double quote)",
        0x2026 => "\\ldots",
        0x00B0 => "\\textdegree{} or $^\\circ$",
        0x00B1 => "$\\pm$",
        0x00D7 => "$\\times$",
        0x00F7 => "$\\div$",
        0x00B7 => "$\\cdot$",
        0x2022 => "\\textbullet{}",
        0x00B5 | 0x03BC => "$\\mu$ (or \\textmu{} in text)",
        0x2264 => "$\\leq$",
        0x2265 => "$\\geq$",
        0x2260 => "$\\neq$",
        0x2248 => "$\\approx$",
        0x2261 => "$\\equiv$",
        0x221E => "$\\infty$",
        0x2192 => "$\\rightarrow$",
        0x2190 => "$\\leftarrow$",
        0x21D2 => "$\\Rightarrow$",
        0x2194 => "$\\leftrightarrow$",
        0x2032 => "$'$ (prime)",
        0x2211 => "$\\sum$",
        0x220F => "$\\prod$",
        0x222B => "$\\int$",
        0x2202 => "$\\partial$",
        0x2207 => "$\\nabla$",
        0x2208 => "$\\in$",
        0x2200 => "$\\forall$",
        0x2203 => "$\\exists$",
        0x221A => "$\\sqrt{}$",
        0x03B1 => "$\\alpha$",
        0x03B2 => "$\\beta$",
        0x03B3 => "$\\gamma$",
        0x03B4 => "$\\delta$",
        0x03B5 => "$\\varepsilon$",
        0x03B8 => "$\\theta$",
        0x03BB => "$\\lambda$",
        0x03C0 => "$\\pi$",
        0x03C3 => "$\\sigma$",
        0x03C4 => "$\\tau$",
        0x03C6 => "$\\phi$",
        0x03C9 => "$\\omega$",
        0x0394 => "$\\Delta$",
        0x03A3 => "$\\Sigma$",
        0x03A9 => "$\\Omega$",
        0x20AC => "\\texteuro{} (or \\euro with eurosym)",
        0x00A9 => "\\textcopyright{}",
        0x00AE => "\\textregistered{}",
        0x2122 => "\\texttrademark{}",
        0x2030 => "\\textperthousand{}",
        0x2713 | 0x2714 => "\\checkmark (amssymb)",
        _ => return None,
    })
}

fn unicode_hint(_e: &LogEntry, c: &Captures<'_>) -> Hint {
    let ch = c.get(1).map_or("?", |m| m.as_str()).trim();
    let code = c.get(2).map_or("", |m| m.as_str());
    let cp = u32::from_str_radix(code, 16).unwrap_or(0);
    let title = format!(
        "Unicode character {ch} (U+{}) not supported by pdfLaTeX",
        code.to_uppercase()
    );
    let cjk = (0x2E80..=0x9FFF).contains(&cp)
        || (0xAC00..=0xD7AF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0x3040..=0x30FF).contains(&cp);
    let cyr = (0x0400..=0x04FF).contains(&cp);
    let mut sugg = Vec::new();
    if let Some(rep) = unicode_replacement(cp) {
        sugg.push(format!("Replace {ch} with {rep}."));
    }
    if cjk {
        sugg.push("For Chinese/Japanese/Korean text compile with XeLaTeX and use \\usepackage{xeCJK} (or the ctex classes).".into());
    } else if cyr {
        sugg.push("For Cyrillic use \\usepackage[T2A]{fontenc} and babel with the language, or compile with XeLaTeX/LuaLaTeX.".into());
    }
    sugg.push(format!("Or switch the compiler to XeLaTeX/LuaLaTeX, which support Unicode natively (with a font that contains {ch})."));
    sugg.push(format!(
        "Or define it: \\usepackage{{newunicodechar}} \\newunicodechar{{{ch}}}{{...}}."
    ));
    hint(
        title,
        "pdfLaTeX only knows a limited set of Unicode characters; this one (often pasted from Word or a PDF) has no definition.",
        sugg,
        Some(WB_SPECIAL),
    )
}

fn missing_dollar_hint(e: &LogEntry) -> Hint {
    let mut sugg = Vec::new();
    if let Some((before, after)) = context_pair(&e.content) {
        let tail: String = before
            .chars()
            .rev()
            .take(40)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if before.contains('_') || after.starts_with('_') {
            sugg.push("An underscore _ in normal text: write \\_ (e.g. file\\_name), or put subscripts in math: $x_1$.".to_string());
        }
        if before.contains('^') || after.starts_with('^') {
            sugg.push(
                "A ^ in normal text: use \\textasciicircum{} or put superscripts in math: $x^2$."
                    .to_string(),
            );
        }
        static MATHCMD: Lazy<Regex> = Lazy::new(|| {
            Regex::new(r"\\(alpha|beta|gamma|delta|epsilon|theta|lambda|mu|sigma|pi|omega|frac|sum|int|sqrt|leq|geq|neq|times|cdot|infty|mathbb|mathbf|mathrm|mathcal|partial|approx|rightarrow|in|subset)\b").expect("valid regex")
        });
        if let Some(m) = MATHCMD.captures_iter(&tail).last() {
            sugg.push(format!(
                "\\{} only works in math mode: wrap it in $...$ (e.g. ${}$).",
                &m[1], &m[0]
            ));
        }
        if before.contains("\\end{") || before.contains("\\]") {
            sugg.push("A blank line inside an equation is not allowed — remove empty lines between \\begin{equation} and \\end{equation}.".to_string());
        }
    }
    sugg.push(format!("Check the math at {}: every $ needs a matching $, and math commands must be inside $...$, \\[...\\] or an equation environment.", loc(e)));
    sugg.push(
        "Inside math, write text with \\text{...} (amsmath) rather than leaving math mode."
            .to_string(),
    );
    hint(
        "Missing $ inserted",
        "TeX found something that only works in math mode (like _, ^, \\alpha) in normal text, or a math formula that isn't closed properly.",
        sugg,
        Some(WB_MATH),
    )
}

fn overfull_hint(e: &LogEntry, c: &Captures<'_>) -> Hint {
    let amount: f64 = c
        .get(1)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0.0);
    let in_alignment = e.message.contains("in alignment");
    let looks_url =
        e.content.contains("http") || e.content.contains("/cmtt/") || e.content.contains("tt/m/n");
    let mut sugg = Vec::new();
    if amount < 1.0 {
        sugg.push(format!(
            "Only {amount}pt too wide — invisible in practice; you can ignore it."
        ));
    }
    if in_alignment {
        sugg.push("The table is wider than the text: use tabularx with X columns, p{width} columns, \\small, or \\resizebox{\\textwidth}{!}{...}.".into());
    } else {
        if looks_url {
            sugg.push("Long URLs/monospaced text can't be hyphenated: use \\usepackage{xurl} (or \\url with hyperref), or add \\allowbreak.".into());
        }
        sugg.push(
            "Load \\usepackage{microtype}: it fixes most overfull lines automatically.".into(),
        );
        sugg.push("Rephrase the sentence slightly, or allow hyphenation of a long word with \\- (e.g. data\\-base).".into());
        sugg.push("For a too-wide figure use \\includegraphics[width=\\linewidth]{...}.".into());
    }
    hint(
        format!("Overfull \\hbox ({amount}pt too wide)"),
        format!("A line at {} sticks out into the right margin by {amount}pt because TeX found no good line break.", loc(e)),
        sugg,
        Some(OL_LINEBREAKS),
    )
}

fn tex_capacity_hint(_e: &LogEntry, c: &Captures<'_>) -> Hint {
    let what = c.get(1).map_or("", |m| m.as_str());
    let mut sugg = Vec::new();
    if what.contains("input stack") || what.contains("main memory") || what.contains("save size") {
        sugg.push("Usually an infinite loop: a macro that calls itself, e.g. \\renewcommand{\\foo}{\\foo ...}, or \\input of a file that inputs itself.".to_string());
    }
    if what.contains("grouping levels") {
        sugg.push(
            "Too many nested { or \\begin without matching } / \\end — check for unclosed braces."
                .to_string(),
        );
    }
    if what.contains("pool size") || what.contains("hash size") {
        sugg.push("Too many macros/strings: often a huge auto-generated file (e.g. TikZ externalization or a big .bib).".to_string());
    }
    sugg.push(
        "Check the most recently changed code first: comment it out to locate the culprit."
            .to_string(),
    );
    sugg.push("For very large pgfplots/TikZ figures, compile with LuaLaTeX (dynamic memory) or externalize them.".to_string());
    hint(
        format!("TeX capacity exceeded ({what})"),
        "TeX ran out of an internal resource; this is nearly always caused by an infinite recursion rather than a genuinely large document.",
        sugg,
        Some(WB_ERRORS),
    )
}

fn citation_hint(e: &LogEntry, c: &Captures<'_>) -> Hint {
    let key = c.get(1).map_or("", |m| m.as_str());
    hint(
        format!("Citation '{key}' undefined"),
        format!("LaTeX has no bibliography entry for the key '{key}'; it is shown as [?] or in bold in the PDF."),
        sv![
            format!("Check that an entry with the key {key} exists in your .bib file (keys are case-sensitive)."),
            "Make sure the .bib file is listed: \\bibliography{refs} (BibTeX) or \\addbibresource{refs.bib} (biblatex).",
            "Check the BibTeX/biber log for errors in the .bib file — one syntax error can drop the following entries.",
            format!("If you just added the citation, it resolves after the bibliography tool runs and LaTeX reruns (at {}).", loc(e)),
        ],
        Some(WB_BIB),
    )
}

fn reference_hint(_e: &LogEntry, c: &Captures<'_>) -> Hint {
    let key = c.get(1).map_or("", |m| m.as_str());
    hint(
        format!("Reference '{key}' undefined"),
        format!("There is no \\label{{{key}}} matching this \\ref; it appears as ?? in the PDF."),
        sv![
            format!("Check that \\label{{{key}}} exists and is spelled exactly the same (case-sensitive)."),
            "For figures and tables, put \\label after \\caption, otherwise the reference points to the section.",
            "If the label is in a file excluded by \\includeonly or commented out, the reference can't resolve.",
            "New labels need a second LaTeX run — VellTeX reruns automatically.",
        ],
        Some(OL_XREF),
    )
}

fn font_shape_hint(_e: &LogEntry, c: &Captures<'_>) -> Hint {
    let shape = c.get(1).map_or("", |m| m.as_str());
    let mut sugg = Vec::new();
    if shape.contains("/b") && shape.ends_with("/sc") || shape.contains("bx/sc") {
        sugg.push("Bold small caps aren't available in Computer Modern: load \\usepackage[T1]{fontenc} and \\usepackage{lmodern}, or avoid \\textsc inside bold text.".to_string());
    }
    sugg.push(
        "Load \\usepackage[T1]{fontenc} with \\usepackage{lmodern} for a complete set of shapes."
            .to_string(),
    );
    sugg.push(
        "Usually harmless: LaTeX substitutes a similar shape — check that the PDF looks right."
            .to_string(),
    );
    hint(
        format!("Font shape {shape} undefined"),
        "The requested combination of font family, weight and shape doesn't exist, so LaTeX used a substitute.",
        sugg,
        Some(WB_FONTS),
    )
}

fn shell_escape_hint(e: &LogEntry) -> Hint {
    let pkg = e
        .package
        .clone()
        .unwrap_or_else(|| "this package".to_string());
    hint(
        "Shell escape required",
        format!("{pkg} needs to run external programs during compilation, which is disabled by default for security."),
        sv![
            "Enable shell escape (-shell-escape) in the project's compiler settings if you trust the project.",
            if pkg == "minted" { "minted also needs Python's Pygments installed; alternatively use the listings package, which needs no shell escape." } else { "Alternatively convert the external content beforehand (e.g. SVG → PDF) and include the result." },
        ],
        Some(OL_MINTED),
    )
}

// ---------------------------------------------------------------------------------------------
// Rule table
// ---------------------------------------------------------------------------------------------

type BuildFn = fn(&LogEntry, &Captures<'_>) -> Hint;

struct Rule {
    /// Sources this rule applies to (empty = all).
    sources: &'static [&'static str],
    /// Match against `content` instead of `message`.
    on_content: bool,
    pattern: Regex,
    build: BuildFn,
}

fn rule(sources: &'static [&'static str], pattern: &str, build: BuildFn) -> Rule {
    Rule {
        sources,
        on_content: false,
        pattern: Regex::new(pattern).expect("valid hint regex"),
        build,
    }
}

const TEX: &[&str] = &["latex"];
const BIB: &[&str] = &["bibtex", "biber"];
const BIBTEX: &[&str] = &["bibtex"];
const BIBER: &[&str] = &["biber"];
const ANY: &[&str] = &[];

#[rustfmt::skip]
fn build_rules() -> Vec<Rule> {
    vec![
        // ---- shell escape (before generic package errors) ----
        rule(TEX, r"shell[- ]escape|write18", |e, _| shell_escape_hint(e)),
        // ---- undefined things ----
        rule(TEX, r"^Undefined control sequence", |e, _| undefined_cs_hint(e)),
        rule(TEX, r"Environment (\S+?) undefined", env_undefined_hint),
        rule(TEX, r"fontspec package requires either XeTeX or|requires (?:either )?XeTeX or LuaTeX|requires LuaTeX or XeTeX|must be used with (?:either )?XeTeX or LuaTeX", |_, _| hint(
            "fontspec needs XeLaTeX or LuaLaTeX",
            "fontspec (and unicode-math, polyglossia, xeCJK) only work with the XeLaTeX or LuaLaTeX engines, but this document is compiled with pdfLaTeX.",
            sv!["Change the compiler to XeLaTeX or LuaLaTeX in the project settings.",
                "Or, to stay on pdfLaTeX, remove \\usepackage{fontspec}/\\setmainfont and use \\usepackage[T1]{fontenc} with a font package (e.g. \\usepackage{lmodern} or {libertine})."],
            Some(OL_XELATEX))),
        rule(TEX, r#"The font "(.+?)" cannot be found"#, |_, c| hint(
            format!("Font \"{}\" not found", &c[1]),
            "fontspec couldn't find this font among the installed system/TeX fonts.",
            sv![format!("Check the exact font name (e.g. \"TeX Gyre Termes\", \"Latin Modern Roman\"); \"{}\" may be misspelled or not installed.", &c[1]),
                "Put the .otf/.ttf files in the project and load them by file name: \\setmainfont{MyFont}[Path=fonts/, Extension=.otf, UprightFont=*-Regular].",
                "Fonts installed only for your Windows user may be invisible to XeLaTeX; install them for all users or use the Path option."],
            Some(OL_XELATEX))),
        rule(TEX, r"[Ff]ile [`'](.+?)' not found|I can't find file [`'](.+?)'|Metric \(TFM\) file", |e, c| {
            let name = e.missing_file.clone()
                .or_else(|| c.get(1).or_else(|| c.get(2)).map(|m| m.as_str().to_string()))
                .or_else(|| {
                    // "Font \T1/cmr/m/n/10=ecrm1000 at 10.0pt not loadable: Metric (TFM) file ..."
                    let after = e.message.split_once('=')?.1;
                    let name = after.split_whitespace().next()?;
                    Some(format!("{name}.tfm"))
                })
                .unwrap_or_else(|| "file".into());
            missing_file_hint(e, &name)
        }),
        rule(TEX, r"Unicode character (.+?) \(U\+([0-9A-Fa-f]{2,6})\)", unicode_hint),
        rule(TEX, r"Invalid UTF-8 byte|Invalid UTF-8 byte sequence|Keyboard character used is undefined|not set up for use with LaTeX", |_, _| hint(
            "File is not valid UTF-8",
            "The source file contains bytes that aren't valid UTF-8 — usually it was saved in a legacy encoding (Windows-1252/Latin-1).",
            sv!["Re-save the file as UTF-8 (VellTeX's editor uses UTF-8; re-paste the affected text).",
                "Look for accented characters or curly quotes near the reported line."],
            Some(WB_INTL))),
        rule(TEX, r"Text line contains an invalid character", |e, _| hint(
            "Invalid character in the source",
            "The line contains an invisible control character (often pasted from a PDF or Word).",
            sv![format!("Delete and retype the text around {}.", loc(e)), "Watch for characters that render as boxes or nothing at all in the editor."],
            Some(WB_SPECIAL))),
        // ---- math ----
        rule(TEX, r"^Missing \$ inserted", |e, _| missing_dollar_hint(e)),
        rule(TEX, r"(\\[A-Za-z@]+) allowed only in math mode", |e, c| {
            let cmd = c.get(1).map(|m| m.as_str()).unwrap_or("This command");
            hint(
                &format!("{cmd} used outside math"),
                &format!("{cmd} only works inside a formula, but at {} it appears in normal text.", loc(e)),
                sv![
                    format!("Wrap the formula in dollar signs, e.g. ${cmd}{{R}}^n$ (inline) or \\[ ... \\] (display)."),
                    "If the formula is already in $...$, check for an earlier unbalanced $ that ended math mode too soon."
                ],
                Some(OL_MATH),
            )
        }),
        rule(TEX, r"Display math should end with \$\$", |_, _| hint(
            "Display math not closed properly",
            "A display formula started with $$ or \\[ wasn't closed with the matching delimiter.",
            sv!["Use \\[ ... \\] (not $$ ... $$) for unnumbered display math, and make sure both delimiters are present.",
                "Don't mix: \\[ must be closed by \\], $$ by $$."],
            Some(OL_MATH))),
        rule(TEX, r"Bad math environment delimiter", |_, _| hint(
            "Bad math delimiter",
            "A \\( \\) or \\[ \\] delimiter appears where math mode was already open (or closed).",
            sv!["Don't put \\[ ... \\] inside $...$ or an equation environment.", "Check that every \\( has a matching \\) and every \\[ a matching \\]."],
            Some(WB_MATH))),
        rule(TEX, r"Double superscript", |_, _| hint(
            "Double superscript",
            "Two ^ apply to the same base, e.g. x^2^3, which TeX can't typeset.",
            sv!["Group them: x^{2^3} or {x^2}^3.", "For primes with exponents write x'^2 as {x'}^2 or x^{\\prime 2}."],
            Some(WB_MATH))),
        rule(TEX, r"Double subscript", |_, _| hint(
            "Double subscript",
            "Two _ apply to the same base, e.g. x_i_j.",
            sv!["Group them: x_{i_j} or x_{ij}."],
            Some(WB_MATH))),
        rule(TEX, r"Missing \\right\. inserted|Extra \\right", |_, _| hint(
            "Unbalanced \\left / \\right",
            "Every \\left delimiter needs a matching \\right in the same formula line (and vice versa).",
            sv!["Add the missing \\right) — use \\right. for an invisible delimiter.",
                "\\left and \\right can't span lines of align/split: use \\bigl( ... \\bigr) per line instead."],
            Some(WB_ADVMATH))),
        rule(TEX, r"\\begin\{equation\} allowed only in paragraph mode|Erroneous nesting of equation structures|allowed only in paragraph mode", |_, _| hint(
            "Nested math environments",
            "A display environment (equation, align, ...) was started while already in math mode.",
            sv!["Don't put equation/align inside $...$, \\[...\\] or another equation.",
                "To group lines inside an equation use aligned, gathered or split instead of align."],
            Some(OL_ALIGN))),
        rule(TEX, r"Multiple \\label's: label [`'](.+?)' will be lost", |_, c| hint(
            "Multiple labels in one equation",
            format!("An equation line has more than one \\label; '{}' is dropped.", &c[1]),
            sv!["Use one \\label per numbered line; in align put the label on the line it belongs to."],
            Some(OL_ALIGN))),
        rule(TEX, r"\\tag not allowed here", |_, _| hint(
            "\\tag not allowed here",
            "\\tag can only be used in numbered display environments (equation, align, ...).",
            sv!["Move \\tag into an equation environment, or drop it."],
            Some(OL_ALIGN))),
        rule(TEX, r"Command \\(\S+?) invalid in math mode", |_, c| hint(
            format!("\\{} can't be used in math", &c[1]),
            format!("\\{} is a text command used inside a formula.", &c[1]),
            sv![format!("Move \\{} outside $...$, or wrap text in \\text{{...}} (amsmath).", &c[1])],
            Some(WB_MATH))),
        // ---- braces and arguments ----
        rule(TEX, r"Extra \}, or forgotten \$", |e, _| hint(
            "Extra }, or forgotten $",
            "Braces and math delimiters are mismatched: a } closes nothing, or a $ is missing before it.",
            sv![format!("Check the braces and $ signs at {} — every {{ needs a }}.", loc(e)), "A } inside $...$ that opened outside it (or vice versa) also causes this."],
            Some(WB_ERRORS))),
        rule(TEX, r"Too many \}'s", |e, _| hint(
            "Too many }'s",
            "There is a closing brace } without a matching opening brace.",
            sv![format!("Remove the extra }} near {}, or add the missing {{.", loc(e)), "Use the editor's bracket matching to find the unpaired brace."],
            Some(WB_ERRORS))),
        rule(TEX, r"^Missing \} inserted", |e, _| hint(
            "Missing } inserted",
            "TeX expected a closing brace (often inside math or a table cell) that never came.",
            sv![format!("Check for an unclosed {{ near {}.", loc(e)), "In math, \\left/\\right or & inside braces can also cause this."],
            Some(WB_ERRORS))),
        rule(TEX, r"^Missing \{ inserted", |e, _| hint(
            "Missing { inserted",
            "A command that needs a braced argument didn't get one, usually in math (e.g. a subscript followed by a command).",
            sv![format!("Add braces around arguments near {}: x_{{\\alpha}} rather than x_\\alpha{{}}.", loc(e)), "Check that \\frac, \\sqrt etc. have their {...} arguments."],
            Some(WB_ERRORS))),
        rule(TEX, r"Paragraph ended before \\(\S+?) was complete", |e, c| {
            let raw = &c[1];
            // internal LaTeX names (\text@command, \@sect, ...) are not what the user typed
            let cmd = if raw.contains('@') { "a command (e.g. \\textbf, \\section, \\caption)".to_string() } else { format!("\\{raw}") };
            let start = runaway_text(&e.content);
            let mut sugg = vec![format!("Add the missing }} for {cmd} (the argument started before {}).", loc(e))];
            if let Some(s) = start {
                sugg.insert(0, format!("The unfinished argument starts with: {s}"));
            }
            sugg.push("Remove blank lines inside the argument (they mean \\par).".into());
            hint(
                "Argument not closed (runaway argument)",
                format!("The argument of {cmd} contains a blank line or is missing its closing brace, so TeX reached the end of the paragraph."),
                sugg,
                Some(WB_ERRORS))
        }),
        rule(TEX, r"File ended while scanning use of \\(\S+?)\.?$", |_, c| hint(
            format!("File ended inside \\{}", &c[1]),
            format!("The file ended while TeX was still reading the argument of \\{} — a closing brace is missing.", &c[1]),
            sv![format!("Find the \\{} with the unclosed {{ and add the }}.", &c[1]), "If the file is \\input, the missing } may be in that file."],
            Some(WB_ERRORS))),
        rule(TEX, r"Argument of \\(\S+?) has an extra \}", |_, c| hint(
            format!("Argument of \\{} has an extra }}", &c[1]),
            format!("\\{} received a closing brace where it expected an argument, often because a fragile command was used in a moving argument.", &c[1]),
            sv!["Check braces around the command.", "In \\section/\\caption arguments, put \\protect before fragile commands."],
            Some(WB_ERRORS))),
        rule(TEX, r"Use of \\(\S+?) doesn't match its definition", |_, c| hint(
            format!("\\{} used with the wrong syntax", &c[1]),
            format!("\\{} was called with arguments that don't match how it was defined (e.g. missing delimiter).", &c[1]),
            sv![format!("Check the documentation for the expected syntax of \\{}.", &c[1]), "Make sure you aren't using a command name that a package already defines differently."],
            Some(WB_MACROS))),
        rule(TEX, r"Illegal parameter number in definition of \\(\S+?)\.?$", |_, c| hint(
            format!("Bad # in definition of \\{}", &c[1]),
            "A # in a macro definition refers to an argument that doesn't exist, or a literal # wasn't escaped.",
            sv!["Write \\# for a literal hash sign.", "\\newcommand{\\foo}[2]{#1 #2} — the [n] must cover every #n used.", "Inside a definition within a definition, use ## for inner arguments."],
            Some(WB_MACROS))),
        rule(TEX, r"Missing \\endcsname inserted", |_, _| hint(
            "Missing \\endcsname",
            "A command was used inside a label/key or environment name that must be plain text.",
            sv!["Use only letters, digits and simple punctuation in \\label, \\ref and \\begin{...} names.", "Remove formatting commands (\\textbf, math) from labels and keys."],
            Some(WB_REFS))),
        rule(TEX, r"Incomplete \\if\S*; all text was ignored after line (\d+)", |_, c| hint(
            "Unterminated \\if",
            format!("A conditional started near line {} is never closed with \\fi.", &c[1]),
            sv!["Add the missing \\fi, or check \\newif/\\ifthenelse usage."],
            Some(WB_MACROS))),
        rule(TEX, r"^Extra \\(else|fi|or|endgroup)|^Missing \\endgroup", |_, _| hint(
            "Unbalanced \\if / \\begingroup",
            "A \\fi, \\else, \\or or \\endgroup has no matching opening.",
            sv!["Check conditionals and groups in your own macros for balance."],
            Some(WB_MACROS))),
        // ---- tables & alignment ----
        rule(TEX, r"Extra alignment tab has been changed to \\cr", |e, _| hint(
            "Too many & in a table row",
            "A row has more cells (& separators) than the column specification allows.",
            sv![format!("Count the & in the row at {}: n columns need n-1 &.", loc(e)), "Add a column to the spec, e.g. {lcc} → {lccc}.", "Check for a missing \\\\ at the end of the previous row."],
            Some(OL_TABLES))),
        rule(TEX, r"Misplaced alignment tab character &", |_, _| hint(
            "& outside a table",
            "& separates table/align cells; outside them it's an error.",
            sv!["Write \\& for a literal ampersand (e.g. R\\&D, and in .bib titles).", "If this is an equation, use align (amsmath) instead of equation for &-alignment."],
            Some(OL_TABLES))),
        rule(TEX, r"Misplaced \\noalign", |_, _| hint(
            "\\hline or rule in the wrong place",
            "\\hline, \\toprule, \\midrule etc. must come right after \\\\ (at the start of a row).",
            sv!["Make sure the previous row ends with \\\\ before the rule.", "Don't put \\hline inside a cell."],
            Some(OL_TABLES))),
        rule(TEX, r"Misplaced \\omit|Misplaced \\span", |_, _| hint(
            "\\multicolumn in the wrong place",
            "\\multicolumn must be the first thing in a table cell.",
            sv!["Move \\multicolumn to the start of the cell, before any text or spaces-producing commands."],
            Some(WB_TABLES))),
        rule(TEX, r"Misplaced \\cr|Misplaced \\crcr|Missing \\cr inserted", |_, _| hint(
            "Row end in the wrong place",
            "A \\\\ or \\cr appears where no table row can end.",
            sv!["Check \\\\ placement; inside a table cell use \\newline or a p{} column for line breaks."],
            Some(WB_TABLES))),
        rule(TEX, r"Illegal pream-token|Unknown column type", |_, _| hint(
            "Unknown column type",
            "The table's column specification contains a letter that isn't a defined column type.",
            sv!["Standard types: l c r p{width} |. X needs tabularx, S needs siunitx, m{}/b{} need array.",
                "Define custom types with \\newcolumntype (array package)."],
            Some(OL_TABLES))),
        rule(TEX, r"There's no line here to end", |e, _| hint(
            "No line to end",
            "\\\\ or \\newline was used where there's no line (e.g. after a blank line, at the start of a paragraph or after \\item).",
            sv![format!("Remove the \\\\ near {}.", loc(e)), "For vertical space use \\vspace{1em} or \\medskip instead of \\\\.", "Don't end the last line of a paragraph with \\\\."],
            Some(OL_LINEBREAKS))),
        // ---- lists & structure ----
        rule(TEX, r"Lonely \\item", |_, _| hint(
            "\\item outside a list",
            "\\item is only valid inside itemize, enumerate or description.",
            sv!["Wrap the items in \\begin{itemize} ... \\end{itemize}.", "Check that the list wasn't closed too early by an \\end{itemize}."],
            Some(OL_LISTS))),
        rule(TEX, r"Something's wrong--perhaps a missing \\item", |_, _| hint(
            "Perhaps a missing \\item",
            "Text appears in a list environment before the first \\item, or a list-like environment is used incorrectly.",
            sv!["Start each list entry with \\item.", "An empty itemize/enumerate also causes this — add an \\item or remove the list.", "In thebibliography every entry needs \\bibitem."],
            Some(OL_LISTS))),
        rule(TEX, r"Too deeply nested", |_, _| hint(
            "Lists nested too deeply",
            "LaTeX supports at most 4 nested levels of itemize/enumerate (6 lists in total).",
            sv!["Flatten the list structure.", "Or use enumitem: \\setlistdepth{9} plus \\renewlist for more levels.", "Often caused by a missing \\end{itemize} that leaves lists open."],
            Some(WB_LISTS))),
        rule(TEX, r"\\begin\{document\} ended by \\end\{(.+?)\}", |_, c| hint(
            format!("Extra \\end{{{}}}", &c[1]),
            format!("There is an \\end{{{}}} without a matching \\begin.", &c[1]),
            sv![format!("Remove the stray \\end{{{}}} or add the missing \\begin{{{}}}.", &c[1], &c[1])],
            Some(OL_ENVS))),
        rule(TEX, r"\\begin\{(.+?)\} on input line (\d+) ended by \\end\{(.+?)\}", |_, c| hint(
            format!("\\begin{{{}}} closed by \\end{{{}}}", &c[1], &c[3]),
            format!("The {} environment opened on line {} is closed by \\end{{{}}}: environments are mismatched or one is not closed.", &c[1], &c[2], &c[3]),
            sv![format!("Add the missing \\end{{{}}} before \\end{{{}}}.", &c[1], &c[3]), "Check that nested environments are closed in reverse order of opening.", "A typo in an \\end{...} name causes this too."],
            Some(OL_ENVS))),
        rule(TEX, r"Missing \\begin\{document\}", |_, _| hint(
            "Missing \\begin{document}",
            "Text or a typesetting command appears in the preamble (before \\begin{document}).",
            sv!["Move text after \\begin{document}.", "Look for a stray character in the preamble, or a package option typed outside [...].", "If this file is \\input, check that it isn't the main file by mistake."],
            Some(WB_DOCSTRUCT))),
        rule(TEX, r"Can be used only in preamble", |_, _| hint(
            "Command only allowed in the preamble",
            "A command like \\usepackage or \\documentclass appears after \\begin{document}.",
            sv!["Move \\usepackage lines above \\begin{document}.", "If an \\input file contains \\usepackage, move those lines to the main preamble."],
            Some(WB_DOCSTRUCT))),
        rule(TEX, r"\\include cannot be nested", |_, _| hint(
            "\\include cannot be nested",
            "A file loaded with \\include contains another \\include.",
            sv!["Use \\input for files inside included chapters."],
            Some(OL_LARGE))),
        rule(TEX, r"Not in outer par mode", |_, _| hint(
            "Float inside a box or another float",
            "A figure/table or \\marginpar was placed inside a box, minipage, table cell or another float.",
            sv!["Move the figure/table environment out of the minipage/tabular/float.", "Inside a minipage use \\captionof{figure}{...} (caption package) instead of a figure environment.", "For a figure inside a float use subfigure (subcaption)."],
            Some(WB_FLOATS))),
        rule(TEX, r"(?:Command|Environment) (\\?[^\s.]+) already defined", |_, c| {
            let name = c.get(1).map_or("", |m| m.as_str());
            hint(
                format!("{} already defined", name),
                format!("\\newcommand/\\newenvironment was used for {name}, which already exists (possibly defined by a package)."),
                sv![format!("Use \\renewcommand to redefine {name}, or pick a different name."), "Two packages defining the same command can also clash — check which package you really need."],
                Some(WB_MACROS))
        }),
        rule(TEX, r"You can't use [`'](.+?)' in (.+?) mode", |_, c| hint(
            format!("{} not allowed in {} mode", &c[1], &c[2]),
            format!("The command {} is used where TeX can't accept it ({} mode).", &c[1], &c[2]),
            sv!["\\\\ can't start a paragraph; # must be written \\#; math-only commands need $...$.",
                "In vertical mode, start the paragraph first (e.g. \\noindent) before horizontal material."],
            Some(WB_ERRORS))),
        rule(TEX, r"Counter too large", |_, _| hint(
            "Counter too large",
            "A counter is displayed in a format that can't represent its value (e.g. \\alph beyond 26, or \\fnsymbol beyond 9).",
            sv!["Use \\arabic numbering, or reset the counter.", "Footnotes in \\fnsymbol style allow only 9 per page/chapter."],
            Some(WB_COUNTERS))),
        rule(TEX, r"No counter [`'](.+?)' defined", |_, c| hint(
            format!("Counter {} undefined", &c[1]),
            "A command refers to a counter that doesn't exist.",
            sv![format!("Create it with \\newcounter{{{}}}, or check the spelling.", &c[1]), "Theorem environments sharing a counter must be declared after the counter's owner."],
            Some(WB_COUNTERS))),
        rule(TEX, r"Illegal unit of measure \(pt inserted\)", |e, _| hint(
            "Missing or invalid unit",
            "A length was given without a valid unit (pt, cm, mm, in, em, ex, \\textwidth...).",
            sv![format!("Add a unit to the length near {}: width=5cm, not width=5.", loc(e)), "Use 0.5\\textwidth (no space or * between number and \\textwidth).", "\\\\ followed by a [ on the next line is read as \\\\[length] — write \\\\{} [ or \\\\ \\relax."],
            Some(WB_LENGTHS))),
        rule(TEX, r"Missing number, treated as zero", |e, _| hint(
            "Missing number",
            "TeX expected a number or length and got something else.",
            sv![format!("Check numeric arguments near {} (e.g. \\vspace{{}}, \\setcounter, column widths).", loc(e)), "\\\\ followed by [ on the next line is read as an optional length: write \\\\ \\relax or {[}.", "An undefined length/counter name also causes this."],
            Some(WB_LENGTHS))),
        rule(TEX, r"Dimension too large", |_, _| hint(
            "Dimension too large",
            "A length exceeded TeX's maximum (about 5.7 m / 16384pt), typically in plots or scaled graphics.",
            sv!["For pgfplots with large/small numbers, use the fpu library or scale data (e.g. x in thousands).", "Check \\includegraphics scale/width values and image bounding boxes.", "In TikZ, avoid huge coordinates; rescale with [scale=...]."],
            Some(WB_ERRORS))),
        rule(TEX, r"Arithmetic overflow", |_, _| hint(
            "Arithmetic overflow",
            "A TeX calculation exceeded the integer range, often division by zero in a length computation.",
            sv!["Check \\setlength/\\addtolength computations and package options with numbers."],
            Some(WB_LENGTHS))),
        rule(TEX, r"Infinite glue shrinkage", |_, _| hint(
            "Infinite glue shrinkage",
            "A paragraph contains glue that can shrink infinitely (e.g. \\hspace{-\\fill}), so TeX can't break lines.",
            sv!["Remove negative \\fill glue from running text."],
            Some(WB_ERRORS))),
        // ---- floats & graphics ----
        rule(TEX, r"Too many unprocessed floats", |_, _| hint(
            "Too many unprocessed floats",
            "More than 18 figures/tables are waiting to be placed, usually because they're too big or have restrictive [h] placement.",
            sv!["Use [htbp] placement instead of [h] or [H].", "Add \\clearpage after a group of figures to flush them.", "Load \\usepackage{placeins} and use \\FloatBarrier, or \\usepackage{morefloats}/extrafloats."],
            Some(OL_POSITION))),
        rule(TEX, r"Float\(s\) lost", |_, _| hint(
            "Float(s) lost",
            "A figure/table or \\marginpar was placed somewhere it can't float, e.g. inside a minipage or a \\parbox.",
            sv!["Move the figure/table environment out of boxes, minipages and other floats.", "Inside a minipage use \\captionof (caption package)."],
            Some(WB_FLOATS))),
        rule(TEX, r"float specifier changed to", |_, _| hint(
            "Float placement changed",
            "[h] alone is too restrictive, so LaTeX changed it to [ht].",
            sv!["Use [htbp] to give LaTeX freedom, or [H] (float package) to force the position."],
            Some(OL_POSITION))),
        rule(TEX, r"Unknown graphics extension: ?(\S*?)\.?$", |_, c| {
            let ext = c.get(1).map_or("", |m| m.as_str());
            hint(
                format!("Unsupported image format {ext}"),
                "pdfLaTeX can include PDF, PNG, JPG (and EPS via automatic conversion), but not this format.",
                sv![if ext.eq_ignore_ascii_case(".svg") { "For SVG use \\usepackage{svg} with \\includesvg (needs Inkscape and shell escape), or export the SVG to PDF.".to_string() } else { format!("Convert the image to PDF (vector) or PNG/JPG (bitmap); {ext} isn't supported.") },
                    "Check the file name: dots in names (fig.v2.png) confuse extension detection — rename or wrap as {fig.v2}.png."],
                Some(OL_IMAGES))
        }),
        rule(TEX, r"Cannot determine size of graphic", |_, _| hint(
            "Cannot determine image size",
            "The image has no bounding box information — typical for EPS or bitmap images when compiling with the latex (DVI) engine.",
            sv!["Compile with pdfLaTeX and use PNG/JPG/PDF images.", "For EPS, keep pdfLaTeX (it converts EPS automatically) or convert to PDF."],
            Some(WB_GRAPHICS))),
        rule(TEX, r"Division by 0", |_, _| hint(
            "Division by 0 in graphics",
            "The image has zero width or height (often a broken or empty image file, or width=0pt).",
            sv!["Check that the image file opens correctly and is not empty.", "Check width/height/scale arguments of \\includegraphics."],
            Some(OL_IMAGES))),
        rule(TEX, r"cannot find image file|cannot open image|PDF inclusion: required page does not exist|reading image file failed|cannot read image", |_, _| hint(
            "Image could not be read",
            "pdfTeX couldn't open or read the image file.",
            sv!["Check the file path and that the file isn't corrupted (re-export it).", "PDFs with a newer version than supported, or password-protected PDFs, can fail — re-save the PDF."],
            Some(OL_IMAGES))),
        rule(TEX, r"\\caption outside float", |_, _| hint(
            "\\caption outside a float",
            "\\caption is only valid inside figure or table environments.",
            sv!["Wrap the content in \\begin{figure} ... \\end{figure}.", "Outside floats (e.g. minipage) use \\captionof{figure}{...} from the caption package."],
            Some(WB_FLOATS))),
        rule(TEX, r"Marginpar on page \S+ moved", |_, _| hint(
            "Margin note moved",
            "A margin note was moved down to avoid overlapping another one.",
            sv!["Harmless; to avoid it, space out \\marginpar/\\todo notes."],
            None)),
        // ---- packages & options ----
        rule(TEX, r"Option clash for package (\S+?)\.?$", |_, c| hint(
            format!("Option clash for package {}", &c[1]),
            format!("{} is loaded twice with different options (possibly once by the class or another package).", &c[1]),
            sv![format!("Load {} only once, with all options together: \\usepackage[opt1,opt2]{{{}}}.", &c[1], &c[1]),
                format!("If another package loads {} first, pass options early with \\PassOptionsToPackage{{opts}}{{{}}} before \\documentclass.", &c[1], &c[1])],
            Some(WB_PKGS))),
        rule(TEX, r"Unknown option [`'](.+?)' for (?:package|class) [`'](.+?)'", |_, c| hint(
            format!("Unknown option '{}' for {}", &c[1], &c[2]),
            format!("{} doesn't recognize the option '{}'.", &c[2], &c[1]),
            sv!["Check the spelling of the option in the package/class documentation.", format!("Older/newer versions of {} may use a different option name.", &c[2])],
            Some(&ctan(&c[2])))),
        rule(TEX, r"babel Error: (?:Unknown option|You haven't defined the language|Unknown language) [`']?([^'\s.]+)", |_, c| hint(
            format!("Language {} not available", &c[1]),
            "babel doesn't know this language name, or its definition file is not installed.",
            sv!["Use standard names: english, ngerman, french, spanish, italian, portuguese, russian ...", "Install the babel language package (e.g. babel-german) with the package manager."],
            Some(OL_INTL))),
        rule(TEX, r"You have requested(?:,)? (?:package|document class) [`'](.+?)',", |_, c| hint(
            "Package name mismatch",
            format!("The file loaded as '{}' declares a different package name — typically a .sty loaded with a path.", &c[1]),
            sv!["Load local packages without the folder: \\usepackage{mystyle}, and add the folder to TEXINPUTS or move the .sty next to main.tex.", "Harmless if the document compiles correctly."],
            Some(WB_PKGS))),
        rule(TEX, r"Undefined color [`'](.+?)'", |_, c| hint(
            format!("Undefined color {}", &c[1]),
            format!("The color '{}' hasn't been defined.", &c[1]),
            sv![format!("Define it: \\definecolor{{{}}}{{RGB}}{{0,90,160}}.", &c[1]), "For names like Maroon or ForestGreen load \\usepackage[dvipsnames]{xcolor}; for svgnames use the [svgnames] option.", "Check the spelling (color names are case-sensitive)."],
            Some(WB_COLORS))),
        rule(TEX, r"I do not know the key [`'](.+?)'", |_, c| {
            let key = &c[1];
            let short = key.rsplit('/').next().unwrap_or(key);
            hint(
                format!("Unknown key {short}"),
                format!("A TikZ/pgf option '{short}' isn't defined (full key {key})."),
                sv![format!("Check the spelling of '{short}'."), "Some keys need a TikZ library: \\usetikzlibrary{arrows.meta, positioning, calc, shapes, decorations.pathreplacing}.", "pgfplots keys only work inside an axis environment."],
                Some(OL_TIKZ))
        }),
        rule(TEX, r"Package keyval Error: (\S+?) undefined", |_, c| hint(
            format!("Unknown option {}", &c[1]),
            format!("An option key '{}' passed in [...] isn't known to the command or package.", &c[1]),
            sv![format!("Check the spelling of '{}' (e.g. width=, height=, scale= for \\includegraphics).", &c[1]), "Make sure the option belongs to this command."],
            Some(WB_ERRORS))),
        rule(TEX, r"Giving up on this path\. Did you forget a semicolon", |_, _| hint(
            "TikZ path not terminated",
            "Every TikZ path command (\\draw, \\node, \\fill, \\path...) must end with a semicolon.",
            sv!["Add ; at the end of the \\draw/\\node statement.", "Check for unbalanced brackets or parentheses in coordinates."],
            Some(WB_TIKZ))),
        rule(TEX, r"running in backwards compatibility mode", |_, _| hint(
            "pgfplots compatibility mode",
            "pgfplots is running in a legacy mode; newer features and better label placement are off.",
            sv!["Add \\pgfplotsset{compat=1.18} after \\usepackage{pgfplots}."],
            Some(OL_TIKZ))),
        rule(TEX, r"siunitx.*(?:Invalid number|Invalid unit|invalid-number|unknown unit|Invalid token)", |_, _| hint(
            "Invalid siunitx input",
            "siunitx couldn't parse a number or unit.",
            sv!["Numbers must be plain: \\num{1.5e3}, not \\num{1.5\\times10^3}.", "Units use macros or plain text: \\unit{\\kilo\\meter\\per\\second} or \\unit{km/s}."],
            Some(&ctan("siunitx")))),
        rule(TEX, r"\\headheight is too small", |_, _| hint(
            "\\headheight too small",
            "The page header is taller than the space reserved for it.",
            sv!["Add \\setlength{\\headheight}{14.5pt} (use the value from the warning) to the preamble, or pass headheight= to geometry."],
            Some(OL_HEADERS))),
        rule(TEX, r"Over-specification in [`'](.+?)'-direction", |_, c| hint(
            "Conflicting page dimensions",
            format!("geometry received too many dimensions for the {} direction.", &c[1]),
            sv!["Give only two of paper width, text width and margins per direction (e.g. left and right margin only)."],
            Some(OL_PAGESIZE))),
        rule(TEX, r"Command \\(\S+?) unavailable in encoding (\S+?)\.?$", |_, c| hint(
            format!("\\{} not available in {} encoding", &c[1], &c[2]),
            "The symbol isn't available in the current font encoding.",
            sv!["Add \\usepackage[T1]{fontenc} and \\usepackage{textcomp}.", "Or use the math equivalent of the symbol."],
            Some(WB_FONTS))),
        rule(TEX, r"Encoding scheme [`'](.+?)' unknown", |_, c| hint(
            format!("Unknown font encoding {}", &c[1]),
            "A font encoding is used that wasn't loaded.",
            sv![format!("Load it with \\usepackage[{},T1]{{fontenc}}.", &c[1])],
            Some(WB_FONTS))),
        // ---- fonts ----
        rule(TEX, r"Font shape [`'](.+?)' undefined", font_shape_hint),
        rule(TEX, r"Font shape [`'](.+?)' in size .* not available", |_, _| hint(
            "Font size substituted",
            "The font isn't available at the requested size, so a nearby size is used.",
            sv!["Load \\usepackage{lmodern} (scalable fonts) or \\usepackage{fix-cm}."],
            Some(WB_FONTS))),
        rule(TEX, r"Some font shapes were not available|Size substitutions with differences", |_, _| hint(
            "Font substitutions",
            "Summary: some font shapes or sizes were replaced by similar ones.",
            sv!["Usually harmless. For complete coverage load \\usepackage[T1]{fontenc} and \\usepackage{lmodern}."],
            Some(WB_FONTS))),
        rule(TEX, r"Missing character: There is no (.+?) in font (.+?)!?$", |_, c| hint(
            format!("Character {} missing from font", &c[1]),
            format!("The font {} has no glyph for {}, so it is left out of the PDF.", &c[2], &c[1]),
            sv!["Choose a font that contains the character (\\setmainfont with XeLaTeX/LuaLaTeX), or switch font only for it with \\newfontfamily.", "For CJK text use xeCJK/ctex; for symbols use a math or symbol command instead."],
            Some(OL_XELATEX))),
        // ---- references & citations ----
        rule(TEX, r#"Citation [`'"](.+?)['"](?: on page \S+)? undefined"#, citation_hint),
        rule(TEX, r#"(?:Hyper r|R)eference [`'"](.+?)['"] on page \S+ undefined"#, reference_hint),
        rule(TEX, r"There were undefined references|There were undefined citations", |_, _| hint(
            "Undefined references",
            "Some \\ref or \\cite targets couldn't be resolved (shown as ?? or [?]).",
            sv!["Look at the individual 'Reference ... undefined' / 'Citation ... undefined' warnings for the keys.", "Fresh labels and citations need another run of LaTeX (and BibTeX/biber) — VellTeX reruns automatically."],
            Some(OL_XREF))),
        rule(TEX, r"Label [`'](.+?)' multiply defined", |_, c| hint(
            format!("Label '{}' defined twice", &c[1]),
            format!("\\label{{{}}} appears more than once, so references to it may point to the wrong place.", &c[1]),
            sv![format!("Search the project for \\label{{{}}} and rename one of them.", &c[1]), "Copy-pasted figures/equations often keep their old label."],
            Some(OL_XREF))),
        rule(TEX, r"There were multiply-defined labels", |_, _| hint(
            "Duplicate labels",
            "At least one \\label name is used more than once.",
            sv!["See the individual 'Label ... multiply defined' warnings and rename the duplicates."],
            Some(OL_XREF))),
        rule(TEX, r"Label\(s\) may have changed|Rerun to get|Please rerun LaTeX|Table widths have changed|has changed\. .*Rerun|Temporary extra page", |_, _| hint(
            "Rerun needed",
            "Cross-references, outlines or table widths changed during this run and will be correct after another run.",
            sv!["Nothing to fix — VellTeX reruns LaTeX automatically. If it persists, look for a label that changes every run (e.g. in a page header)."],
            Some(OL_XREF))),
        rule(TEX, r"Please \(re\)run Biber|Please rerun Biber|run Biber on the file", |_, _| hint(
            "Biber needs to run",
            "biblatex needs biber to (re)generate the bibliography (.bbl).",
            sv!["VellTeX runs biber automatically; if this persists, check the biber log for errors (.bib syntax, missing file).", "If you intended BibTeX, use \\usepackage[backend=bibtex]{biblatex}."],
            Some(OL_BIBLATEX))),
        rule(TEX, r"Please \(re\)run BibTeX|run BibTeX on the file", |_, _| hint(
            "BibTeX needs to run",
            "The bibliography must be (re)generated by BibTeX.",
            sv!["VellTeX runs BibTeX automatically; if this persists, check the BibTeX log for errors."],
            Some(OL_BIBTEX))),
        rule(TEX, r"^No file (.+)\.bbl", |_, _| hint(
            "Bibliography not generated yet",
            "The .bbl file (the formatted bibliography) doesn't exist yet — normal on the first compile.",
            sv!["VellTeX runs BibTeX/biber and recompiles automatically.", "If it stays missing, make sure you have \\bibliography{...} + \\bibliographystyle{...} (BibTeX) or \\addbibresource + \\printbibliography (biblatex), and at least one \\cite."],
            Some(WB_BIB))),
        rule(TEX, r"Empty bibliography", |_, _| hint(
            "Empty bibliography",
            "biblatex found no entries to print.",
            sv!["Cite something (\\cite{key}) or use \\nocite{*} to list everything.", "Check that \\addbibresource{refs.bib} includes the .bib extension and that biber ran without errors."],
            Some(OL_BIBLATEX))),
        rule(TEX, r"The following entry could not be found", |e, _| {
            let key = e.message.split("database:").nth(1).map(|s| s.split_whitespace().next().unwrap_or("").to_string()).unwrap_or_default();
            hint(
                if key.is_empty() { "Bibliography entry not found".to_string() } else { format!("Entry '{key}' not found in the .bib") },
                "biblatex was asked to cite a key that biber didn't find in the bibliography database.",
                sv!["Check the citation key spelling against your .bib file.", "Make sure the .bib file containing the entry is loaded with \\addbibresource."],
                Some(OL_BIBLATEX))
        }),
        rule(TEX, r"Bibliography not compatible with author-year citations", |_, _| hint(
            "natbib: numeric bibliography with author-year citations",
            "natbib is in author-year mode but the bibliography style produces numeric labels.",
            sv!["Load natbib with the numbers option: \\usepackage[numbers]{natbib}.", "Or use an author-year style such as plainnat, abbrvnat or apalike."],
            Some(OL_NATBIB))),
        rule(TEX, r"Incompatible package [`'](.+?)'", |_, c| hint(
            format!("{} is incompatible with biblatex", &c[1]),
            "biblatex replaces natbib/cite/chapterbib; loading them together fails.",
            sv![format!("Remove \\usepackage{{{}}}; for natbib-style commands use \\usepackage[natbib=true]{{biblatex}}.", &c[1])],
            Some(OL_BIBLATEX))),
        rule(TEX, r"\\bibliographystyle' invalid", |_, _| hint(
            "\\bibliographystyle with biblatex",
            "With biblatex the style is chosen by a package option, not \\bibliographystyle.",
            sv!["Remove \\bibliographystyle and use \\usepackage[style=authoryear]{biblatex} (or numeric, ieee, apa, ...)."],
            Some(OL_BIBLATEX))),
        // ---- hyperref / pdf ----
        rule(TEX, r"Token not allowed in a PDF string", |_, _| hint(
            "Formatting in PDF bookmarks",
            "A section title contains commands (math, formatting) that can't appear in PDF bookmarks; hyperref drops them.",
            sv!["Use \\texorpdfstring{$\\alpha$}{alpha} in the title to give a plain-text alternative.", "Harmless otherwise — the printed title is unaffected."],
            Some(OL_HYPERLINKS))),
        rule(TEX, r"destination with the same identifier", |_, _| hint(
            "Duplicate hyperlink targets",
            "Two pages or objects got the same internal link name (often with \\pagenumbering{roman} then {arabic}, or a counter reset).",
            sv!["Use \\usepackage[hypertexnames=false]{hyperref}, or start front matter with \\pagenumbering{alph} inside a titlepage.", "Usually harmless, but links may jump to the wrong page."],
            Some(WB_HYPERLINKS))),
        rule(TEX, r"\\pdfendlink ended up in different nesting level", |_, _| hint(
            "Link broken across pages",
            "A hyperlink (e.g. a citation or URL) starts and ends on different pages or boxes.",
            sv!["Rephrase so the link doesn't break across a page, or use hyperref's [hidelinks] or the breaklinks option."],
            Some(WB_HYPERLINKS))),
        rule(TEX, r"Suppressing link with empty target", |_, _| hint(
            "Empty link target",
            "hyperref was asked to create a link with an empty destination (e.g. \\ref{} or \\href{}{...}).",
            sv!["Fill in the missing label/URL."],
            Some(OL_HYPERLINKS))),
        rule(TEX, r"I can't write on file [`'](.+?)'", |_, c| hint(
            format!("Can't write {}", &c[1]),
            "The output file is locked — usually the PDF is open in another viewer (Acrobat locks files on Windows) or the folder is read-only/synced.",
            sv!["Close the PDF in external viewers (Acrobat Reader) and compile again.", "Check that the build folder isn't read-only or locked by a cloud-sync tool."],
            None)),
        rule(TEX, r"\\verb ended by end of line|\\verb illegal in argument|\\verb.*command argument", |_, _| hint(
            "\\verb used incorrectly",
            "\\verb can't be used inside arguments of other commands (like \\section, \\footnote, \\caption) and must end on the same line.",
            sv!["Use \\texttt{...} with escaped characters (\\_ \\# \\%) inside arguments.", "Or use \\path/\\url (url package) for paths and URLs."],
            Some(WB_SOURCE))),
        // ---- fatal / generic ----
        rule(TEX, r"TeX capacity exceeded, sorry \[(.+?)\]", tex_capacity_hint),
        rule(TEX, r"Emergency stop", |e, _| {
            if e.content.contains("no legal \\end found") {
                return hint(
                    "Missing \\end{document}",
                    "The main file ended before \\end{document}, so TeX stopped without finishing the document.",
                    sv!["Add \\end{document} at the end of the main file.", "If it is there, an unclosed brace or environment earlier may have swallowed it (look for a 'Runaway argument' or 'File ended while scanning' error)."],
                    Some(WB_DOCSTRUCT));
            }
            if e.content.contains("cannot \\read from terminal") {
                return hint(
                    "Compilation stopped: file not found",
                    "TeX asked for a file name interactively (because a file was missing) and had to stop.",
                    sv!["Fix the 'File ... not found' error just above: install the package or correct the file name."],
                    Some(WB_PKGS));
            }
            hint(
                "Compilation stopped",
                "TeX hit an error it couldn't recover from and stopped.",
                sv!["Fix the first error above this one — it is usually the cause.", "A missing file or \\end{document}, or a fatal package error, typically triggers this."],
                Some(WB_ERRORS))
        }),
        rule(BIBTEX, r"I found no database files", |_, _| hint(
            "No usable .bib file",
            "BibTeX couldn't read any of the .bib files named in \\bibliography{...}.",
            sv!["Check the earlier 'I couldn't open database file' error: the .bib path or name is wrong.", "Write \\bibliography{refs} without the .bib extension, relative to the main file."],
            Some(OL_BIBTEX))),
        rule(TEX, r"Fatal error occurred", |_, _| hint(
            "No PDF produced",
            "Compilation failed before any page could be written.",
            sv!["Fix the first error in the list; the others are often consequences."],
            Some(WB_ERRORS))),
        rule(TEX, r"No pages of output", |_, _| hint(
            "Empty document",
            "The document compiled but produced no pages.",
            sv!["Add content between \\begin{document} and \\end{document}.", "Check that you're compiling the right main file."],
            Some(WB_DOCSTRUCT))),
        rule(TEX, r"^Overfull \\hbox \(([\d.]+)pt too wide\)", overfull_hint),
        rule(TEX, r"^Underfull \\hbox \(badness (\d+)\)", |e, c| hint(
            format!("Underfull \\hbox (badness {})", &c[1]),
            format!("A line at {} is stretched more than TeX likes (too much space between words).", loc(e)),
            sv!["Badness 10000 often comes from \\\\ or \\newline at the end of a paragraph, or \\\\\\\\ for spacing — remove them and use blank lines/\\vspace.",
                "In narrow columns use \\raggedright or the ragged2e package.", "Usually cosmetic — check the PDF before changing anything."],
            Some(WB_TEXTFMT))),
        rule(TEX, r"^Overfull \\vbox \(([\d.]+)pt too high\)", |_, c| hint(
            format!("Overfull \\vbox ({}pt too high)", &c[1]),
            "Content is taller than the available space on the page or in a box (e.g. a figure taller than the text height).",
            sv!["Reduce the height of the figure/table (\\includegraphics[height=0.8\\textheight]).", "Allow page breaks inside long tables with longtable."],
            Some(WB_PAGELAYOUT))),
        rule(TEX, r"^Underfull \\vbox \(badness (\d+)\)", |_, _| hint(
            "Underfull \\vbox",
            "A page is stretched vertically because there's too little material to fill it (often caused by large floats or \\flushbottom).",
            sv!["Usually harmless; \\raggedbottom in the preamble avoids stretched pages."],
            Some(WB_PAGELAYOUT))),
        // ---- BibTeX ----
        rule(BIB, r#"I didn't find a database entry for ["'](.+?)["']"#, |_, c| hint(
            format!("No .bib entry for '{}'", &c[1]),
            format!("The citation key '{}' isn't in any of the loaded .bib files.", &c[1]),
            sv![format!("Add an entry with key {} to the .bib file, or fix the key in \\cite.", &c[1]), "Keys are case-sensitive and can't contain spaces.", "If the .bib has a syntax error before this entry, fix that first."],
            Some(WB_BIB))),
        rule(BIBTEX, r"I couldn't open database file (\S+)", |_, c| hint(
            format!("Can't open {}", &c[1]),
            "BibTeX couldn't find the .bib file named in \\bibliography{...}.",
            sv![format!("Check the file name: \\bibliography{{{}}} without the .bib extension and relative to the main file.", c[1].trim_end_matches(".bib")), "Don't put spaces after commas: \\bibliography{a,b}."],
            Some(WB_BIB))),
        rule(BIBTEX, r"I couldn't open style file (\S+)", |e, c| missing_file_hint(e, &c[1])),
        rule(BIBTEX, r"I couldn't open (?:auxiliary )?file", |_, _| hint(
            "BibTeX can't open the .aux file",
            "BibTeX ran before LaTeX produced the .aux file, or in the wrong folder.",
            sv!["Compile with LaTeX first; VellTeX runs the steps in the right order automatically."],
            Some(OL_BIBTEX))),
        rule(BIBTEX, r"I found no \\citation commands", |_, _| hint(
            "No citations",
            "BibTeX found no \\cite commands, so the bibliography is empty.",
            sv!["Cite at least one source, or use \\nocite{*} to include every entry of the .bib.", "If you use biblatex, run biber instead of BibTeX."],
            Some(OL_BIBTEX))),
        rule(BIBTEX, r"I found no \\bibdata command", |_, _| hint(
            "No \\bibliography command",
            "BibTeX doesn't know which .bib file to read.",
            sv!["Add \\bibliography{refs} where the bibliography should appear.", "If you use biblatex (\\addbibresource), the bibliography tool must be biber, not BibTeX."],
            Some(OL_BIBTEX))),
        rule(BIBTEX, r"I found no \\bibstyle command", |_, _| hint(
            "No \\bibliographystyle",
            "BibTeX doesn't know which style to use.",
            sv!["Add \\bibliographystyle{plain} (or unsrt, alpha, ieeetr, plainnat...) before \\bibliography."],
            Some(OL_BIBTEX))),
        rule(BIBTEX, r"^Repeated entry", |e, _| hint(
            "Duplicate .bib entry",
            "Two entries in the .bib file share the same key; the second is ignored.",
            sv![format!("Remove or rename the duplicate entry (at {}).", loc(e))],
            Some(WB_BIB))),
        rule(BIBTEX, r"I was expecting a [`'](.+?)' or a [`'](.+?)'|I was expecting", |e, _| hint(
            ".bib syntax error",
            "An entry in the .bib file is malformed (missing comma, brace or quote).",
            sv![format!("Look at {}: each field needs `name = {{value}},` and the entry must end with }}.", loc(e)), "Check for unescaped special characters or a missing comma after the previous field."],
            Some(WB_BIB))),
        rule(BIBTEX, r"Illegal end of database file|Unbalanced braces|You're missing a field name|Too many commas|Illegal, another", |e, _| hint(
            ".bib syntax error",
            "The .bib file has unbalanced braces or a malformed entry.",
            sv![format!("Check the entry at {} for missing/extra braces and commas.", loc(e)), "Author lists are separated by ' and ', not commas."],
            Some(WB_BIB))),
        rule(BIBTEX, r"^empty (\S+) in (\S+)", |_, c| hint(
            format!("Empty {} in {}", &c[1], &c[2]),
            format!("Entry {} has no {} field, which the style expects.", &c[2], &c[1]),
            sv![format!("Add the {} field to {} in the .bib (or ignore if not applicable).", &c[1], &c[2])],
            Some(WB_BIB))),
        rule(BIBTEX, r"can't use both (\S+) and (\S+) fields", |_, c| hint(
            format!("Both {} and {} given", &c[1], &c[2]),
            "The style allows only one of these fields for this entry type.",
            sv![format!("Remove {} or {} from the entry.", &c[1], &c[2])],
            Some(WB_BIB))),
        rule(BIBTEX, r#"entry type for ["'](.+?)["'] isn't style-file defined"#, |_, c| hint(
            format!("Unknown entry type for {}", &c[1]),
            "The bibliography style doesn't support this @type, so it's treated as @misc.",
            sv!["Use a standard type: @article, @book, @inproceedings, @incollection, @phdthesis, @techreport, @misc."],
            Some(WB_BIB))),
        rule(BIBTEX, r#"I'm ignoring (.+?)'s extra ["'](.+?)["'] field"#, |_, c| hint(
            format!("Duplicate field {} in {}", &c[2], &c[1]),
            "The entry has the same field twice; the extra one is ignored.",
            sv!["Delete the duplicate field from the .bib entry."],
            Some(WB_BIB))),
        rule(BIBTEX, r#"string name ["'](.+?)["'] is undefined"#, |_, c| hint(
            format!("Undefined @string {}", &c[1]),
            "A field uses a bare word that isn't a defined @string abbreviation.",
            sv![format!("Put the value in braces: month = {{{}}}, or define @string{{{} = \"...\"}}.", &c[1], &c[1])],
            Some(WB_BIB))),
        rule(BIBTEX, r"Sorry---you've exceeded BibTeX's", |_, _| hint(
            "BibTeX capacity exceeded",
            "The bibliography is too large for classic BibTeX's fixed limits.",
            sv!["Switch to biblatex with biber, or use bibtex8/bibtexu with larger limits.", "Remove unused huge fields (abstracts) from the .bib."],
            Some(OL_BIBLATEX))),
        // ---- biber ----
        rule(BIBER, r"BibTeX subsystem: .*?, line (\d+), (.*)", |e, c| hint(
            ".bib syntax error",
            format!("biber couldn't parse the .bib file near line {}: {}.", &c[1], c[2].trim()),
            sv![format!("Open {} at line {} and check braces, commas and quotes of that entry.", e.file.as_deref().unwrap_or("the .bib file"), &c[1]), "Entries following a broken entry may be skipped — fixing this one often fixes several citations."],
            Some(OL_BIBLATEX))),
        rule(BIBER, r"Cannot find control file", |_, _| hint(
            "biber found no .bcf file",
            "biber needs the .bcf file that biblatex writes during the LaTeX run.",
            sv!["Make sure LaTeX compiles with \\usepackage{biblatex} (backend=biber).", "If LaTeX stopped with an error before writing the .bcf, fix that error first."],
            Some(OL_BIBLATEX))),
        rule(BIBER, r"Cannot find (?:file )?'(.+?)'", |e, c| missing_file_hint(e, &c[1])),
        rule(BIBER, r"Found biblatex control file version (\S+), expected version (\S+)", |_, c| hint(
            "biber/biblatex version mismatch",
            format!("The installed biblatex writes control file version {} but biber expects {}.", &c[1], &c[2]),
            sv!["Update both biblatex and biber to matching versions with the package manager.", "Don't mix a system biber with VellTeX's TeX Live."],
            Some(OL_BIBLATEX))),
        rule(BIBER, r"Duplicate entry key '(.+?)'", |_, c| hint(
            format!("Duplicate .bib key '{}'", &c[1]),
            "Two entries share the same key; biber keeps only the first.",
            sv![format!("Rename or remove one of the entries with key {}.", &c[1])],
            Some(OL_BIBLATEX))),
        rule(BIBER, r"Missing mandatory field '(.+?)'", |_, c| hint(
            format!("Missing field {}", &c[1]),
            format!("An entry lacks the required field '{}' for its type.", &c[1]),
            sv![format!("Add {} to the entry, or change the entry type.", &c[1])],
            Some(OL_BIBLATEX))),
        rule(BIBER, r"Invalid format '(.+?)' of date field", |_, c| hint(
            "Invalid date in .bib",
            format!("biber can't parse the date '{}'.", &c[1]),
            sv!["Use ISO format: date = {2024-03-15} or {2024}; or year = {2024}, month = {mar}."],
            Some(OL_BIBLATEX))),
        rule(BIBER, r"Invalid field '(.+?)'|Field '(.+?)' invalid in data model", |_, _| hint(
            "Unknown .bib field",
            "The entry contains a field the biblatex data model doesn't know; it's ignored.",
            sv!["Usually harmless; remove the field or check its spelling."],
            Some(OL_BIBLATEX))),
        rule(BIBER, r"Overwriting field '(.+?)'", |_, c| hint(
            format!("Field {} set twice", &c[1]),
            "An entry defines the same field twice (e.g. year and date).",
            sv![format!("Keep a single {} field in the entry.", &c[1])],
            Some(OL_BIBLATEX))),
        rule(BIBER, r#"Name "(.+?)" has too many commas"#, |_, c| hint(
            "Malformed author name",
            format!("The name \"{}\" has too many commas.", &c[1]),
            sv!["Separate authors with ' and ': author = {Doe, Jane and Smith, John}."],
            Some(OL_BIBLATEX))),
        // ---- generic fallbacks ----
        rule(ANY, r"^(?:LaTeX Error|Package (\S+) Error|Class (\S+) Error)", |e, c| {
            let pkg = c.get(1).or_else(|| c.get(2)).map(|m| m.as_str().to_string()).or_else(|| e.package.clone());
            hint(
                match &pkg { Some(p) => format!("{p} error"), None => "LaTeX error".to_string() },
                "A LaTeX or package error; the message describes what went wrong.",
                sv![format!("Check the code at {} against the documentation.", loc(e)), "Fix the first error first — later errors are often consequences."],
                Some(pkg.as_deref().map(ctan).as_deref().unwrap_or(WB_ERRORS)))
        }),
    ]
}

static RULES: Lazy<Vec<Rule>> = Lazy::new(build_rules);

/// Number of rules in the knowledge base.
pub fn rule_count() -> usize {
    RULES.len()
}

/// Returns a hint for a log entry, or `None` when no rule matches.
pub fn hint_for(entry: &LogEntry) -> Option<Hint> {
    for r in RULES.iter() {
        if !r.sources.is_empty() && !r.sources.contains(&entry.source.as_str()) {
            continue;
        }
        let hay = if r.on_content {
            &entry.content
        } else {
            &entry.message
        };
        if let Some(c) = r.pattern.captures(hay) {
            return Some((r.build)(entry, &c));
        }
    }
    if entry.level == LogLevel::Error && entry.source == "latex" {
        return Some(hint(
            "LaTeX error",
            "TeX reported an error; the context shows where it noticed the problem (the actual mistake may be just before).",
            sv![format!("Look at {} and the line before it.", loc(entry)), "Fix the first error first — later errors are often consequences."],
            Some(WB_ERRORS),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(msg: &str, content: &str) -> LogEntry {
        let mut e = LogEntry::new(LogLevel::Error, msg);
        e.content = content.to_string();
        e
    }

    #[test]
    fn at_least_60_rules_and_150_commands() {
        assert!(rule_count() >= 60, "{} rules", rule_count());
        assert!(CMD_PACKAGES.len() >= 150, "{} commands", CMD_PACKAGES.len());
        // no duplicate command keys
        let mut seen = std::collections::HashSet::new();
        for (c, _) in CMD_PACKAGES {
            assert!(seen.insert(*c), "duplicate command {c}");
        }
    }

    #[test]
    fn undefined_cs_package() {
        let e = err(
            "Undefined control sequence.",
            "./main.tex:5: Undefined control sequence.\nl.5 \\includegraphics\n                   [width=3cm]{fig}",
        );
        let h = hint_for(&e).expect("hint");
        assert!(h.title.contains("\\includegraphics"), "{h:?}");
        assert!(h.explanation.contains("graphicx"));
        assert!(h.suggestions[0].contains("\\usepackage{graphicx}"));
    }

    #[test]
    fn undefined_cs_in_argument_and_typo() {
        let e = err(
            "Undefined control sequence.",
            "! Undefined control sequence.\n<argument> \\textbf {\\secton \n                       }\nl.9 \\section{\\textbf{\\secton}}",
        );
        assert_eq!(undefined_command(&e.content).as_deref(), Some("secton"));
        let h = hint_for(&e).expect("hint");
        assert!(h.suggestions[0].contains("\\section"), "{h:?}");
    }

    #[test]
    fn typo_transposition() {
        assert_eq!(
            closest(
                "inlcudegraphics",
                KERNEL_COMMANDS
                    .iter()
                    .copied()
                    .chain(CMD_PACKAGES.iter().map(|(c, _)| *c))
            ),
            Some("includegraphics")
        );
        assert_eq!(
            closest("Textbf", KERNEL_COMMANDS.iter().copied()),
            Some("textbf")
        );
    }

    #[test]
    fn missing_sty() {
        let mut e = err("LaTeX Error: File `graphix.sty' not found.", "");
        e.missing_file = Some("graphix.sty".into());
        let h = hint_for(&e).expect("hint");
        assert!(h.title.contains("graphix"));
        assert!(h.suggestions[0].contains("graphicx"), "{h:?}");
    }

    #[test]
    fn unicode_minus() {
        let e = err(
            "LaTeX Error: Unicode character − (U+2212) not set up for use with LaTeX.",
            "",
        );
        let h = hint_for(&e).expect("hint");
        assert!(h.suggestions[0].contains("$-$"), "{h:?}");
    }

    #[test]
    fn fontspec_engine() {
        let e = err(
            "Fatal Package fontspec Error: The fontspec package requires either XeTeX or LuaTeX.",
            "",
        );
        let h = hint_for(&e).expect("hint");
        assert!(h.suggestions[0].contains("XeLaTeX"));
    }
}
