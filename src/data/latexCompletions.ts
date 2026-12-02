/**
 * LaTeX completion data for the VellTeX editor.
 *
 * - `latexCommands`     — backslash commands (label includes the backslash). `snippet` uses the
 *                          CodeMirror 6 snippet template syntax: `${1:placeholder}`, `${2}`, `${}`.
 *                          Commands without a snippet are inserted verbatim (just the label).
 *                          NOTE: CodeMirror's snippet() turns `\{` / `\}` into bare braces, so no
 *                          snippet in this file contains those sequences.
 * - `latexEnvironments` — completions for `\begin{...}`; `args` follows `\begin{name}`, `body` is the
 *                          snippet for the inside of the environment (default `${}`).
 * - `packageNames`      — popular CTAN packages for `\usepackage{...}` completion.
 * - `documentClasses`   — document classes for `\documentclass{...}` completion.
 *
 * Pure static data; no imports.
 */

export interface CmdCompletion {
  /** e.g. "\\frac" */
  label: string;
  snippet?: string;
  detail?: string;
  info?: string;
  type?: "function" | "keyword" | "constant" | "variable" | "type" | "class" | "property";
  pkg?: string;
  /** true = mainly used in math mode */
  math?: boolean;
}

export interface EnvCompletion {
  name: string;
  /** snippet for the inside, default "${}" */
  body?: string;
  /** snippet text after \begin{name}, e.g. "{${1:c c}}" */
  args?: string;
  detail?: string;
  pkg?: string;
}

/** [label, snippet ("" = none), detail, info] */
type Row = [string, string?, string?, string?];
type Opts = Omit<CmdCompletion, "label" | "snippet" | "detail" | "info">;

function g(opts: Opts, list: Row[]): CmdCompletion[] {
  return list.map(([label, snippet, detail, info]) => {
    const c: CmdCompletion = { label, ...opts };
    if (snippet) c.snippet = snippet;
    if (detail) c.detail = detail;
    if (info) c.info = info;
    return c;
  });
}

/** Plain math symbol rows: [name-without-backslash, glyph, pkg?] */
function sym(opts: Opts, list: [string, string, string?][]): CmdCompletion[] {
  return list.map(([name, glyph, pkg]) => {
    const c: CmdCompletion = { label: "\\" + name, detail: glyph, type: "constant", math: true, ...opts };
    if (pkg) c.pkg = pkg;
    return c;
  });
}

// ---------------------------------------------------------------------------
// Document structure & preamble
// ---------------------------------------------------------------------------
const structure = g({ type: "keyword" }, [
  ["\\documentclass", "\\documentclass[${1:11pt}]{${2:article}}", "Document class"],
  ["\\usepackage", "\\usepackage{${1:package}}", "Load a package"],
  ["\\RequirePackage", "\\RequirePackage{${1:package}}", "Load a package (class/package files)"],
  ["\\begin", "\\begin{${1:env}}\n\t${2}\n\\end{${1:env}}", "Begin an environment"],
  ["\\end", "\\end{${1:env}}", "End an environment"],
  ["\\title", "\\title{${1:Title}}", "Document title"],
  ["\\author", "\\author{${1:Author}}", "Document author(s)"],
  ["\\date", "\\date{${1:\\today}}", "Document date"],
  ["\\thanks", "\\thanks{${1:text}}", "Footnote in title/author"],
  ["\\and", "", "Separate authors"],
  ["\\maketitle", "", "Typeset the title block"],
  ["\\tableofcontents", "", "Table of contents"],
  ["\\listoffigures", "", "List of figures"],
  ["\\listoftables", "", "List of tables"],
  ["\\appendix", "", "Start appendices"],
  ["\\frontmatter", "", "Front matter (book)"],
  ["\\mainmatter", "", "Main matter (book)"],
  ["\\backmatter", "", "Back matter (book)"],
  ["\\input", "\\input{${1:file}}", "Insert file contents"],
  ["\\include", "\\include{${1:file}}", "Include file on a new page"],
  ["\\includeonly", "\\includeonly{${1:files}}", "Restrict \\include"],
  ["\\subfile", "\\subfile{${1:file}}", "Include subfile", "Requires the subfiles package."],
  ["\\newcommand", "\\newcommand{\\${1:name}}[${2:1}]{${3:#1}}", "Define a command"],
  ["\\renewcommand", "\\renewcommand{\\${1:name}}{${2:definition}}", "Redefine a command"],
  ["\\providecommand", "\\providecommand{\\${1:name}}{${2:definition}}", "Define if undefined"],
  ["\\NewDocumentCommand", "\\NewDocumentCommand{\\${1:name}}{${2:m}}{${3:#1}}", "Define command (xparse)"],
  ["\\newenvironment", "\\newenvironment{${1:name}}{${2:begin}}{${3:end}}", "Define an environment"],
  ["\\renewenvironment", "\\renewenvironment{${1:name}}{${2:begin}}{${3:end}}", "Redefine an environment"],
  ["\\DeclareMathOperator", "\\DeclareMathOperator{\\${1:name}}{${2:text}}", "Define a math operator", "amsmath"],
  ["\\DeclareMathOperator*", "\\DeclareMathOperator*{\\${1:name}}{${2:text}}", "Operator with limits below", "amsmath"],
  ["\\newcounter", "\\newcounter{${1:name}}", "New counter"],
  ["\\setcounter", "\\setcounter{${1:counter}}{${2:0}}", "Set counter value"],
  ["\\addtocounter", "\\addtocounter{${1:counter}}{${2:1}}", "Add to counter"],
  ["\\stepcounter", "\\stepcounter{${1:counter}}", "Increment counter"],
  ["\\refstepcounter", "\\refstepcounter{${1:counter}}", "Increment counter (referencable)"],
  ["\\arabic", "\\arabic{${1:counter}}", "Counter as 1, 2, 3"],
  ["\\roman", "\\roman{${1:counter}}", "Counter as i, ii, iii"],
  ["\\Roman", "\\Roman{${1:counter}}", "Counter as I, II, III"],
  ["\\alph", "\\alph{${1:counter}}", "Counter as a, b, c"],
  ["\\Alph", "\\Alph{${1:counter}}", "Counter as A, B, C"],
  ["\\value", "\\value{${1:counter}}", "Counter value"],
  ["\\newlength", "\\newlength{\\${1:name}}", "New length"],
  ["\\setlength", "\\setlength{\\${1:parindent}}{${2:0pt}}", "Set a length"],
  ["\\addtolength", "\\addtolength{\\${1:textwidth}}{${2:1cm}}", "Add to a length"],
  ["\\settowidth", "\\settowidth{\\${1:len}}{${2:text}}", "Set length to text width"],
  ["\\pagestyle", "\\pagestyle{${1:plain}}", "Page style (plain, empty, headings, fancy)"],
  ["\\thispagestyle", "\\thispagestyle{${1:empty}}", "Page style for this page"],
  ["\\pagenumbering", "\\pagenumbering{${1:arabic}}", "Page numbering style"],
  ["\\linespread", "\\linespread{${1:1.3}}", "Line spacing factor"],
  ["\\geometry", "\\geometry{${1:margin=2.5cm}}", "Page layout", "geometry"],
  ["\\newgeometry", "\\newgeometry{${1:margin=2cm}}", "Change layout mid-document", "geometry"],
  ["\\restoregeometry", "", "Restore original layout", "geometry"],
  ["\\hypersetup", "\\hypersetup{${1:colorlinks=true, linkcolor=blue}}", "hyperref options", "hyperref"],
  ["\\graphicspath", "\\graphicspath{{${1:figures/}}}", "Image search path", "graphicx"],
  ["\\makeatletter", "", "Make @ a letter"],
  ["\\makeatother", "", "Make @ other"],
  ["\\today", "", "Current date"],
  ["\\LaTeX", "", "LaTeX logo"],
  ["\\TeX", "", "TeX logo"],
  ["\\LaTeXe", "", "LaTeX2e logo"],
  ["\\numberwithin", "\\numberwithin{${1:equation}}{${2:section}}", "Number counter within another", "amsmath"],
  ["\\counterwithin", "\\counterwithin{${1:figure}}{${2:section}}", "Number counter within another"],
  ["\\counterwithout", "\\counterwithout{${1:footnote}}{${2:chapter}}", "Stop numbering within"],
  ["\\setcounter{secnumdepth}", "\\setcounter{secnumdepth}{${1:3}}", "Section numbering depth"],
  ["\\setcounter{tocdepth}", "\\setcounter{tocdepth}{${1:2}}", "ToC depth"],
  ["\\addcontentsline", "\\addcontentsline{${1:toc}}{${2:section}}{${3:title}}", "Add entry to ToC"],
  ["\\IfFileExists", "\\IfFileExists{${1:file}}{${2:true}}{${3:false}}", "Conditional on file"],
  ["\\ifthenelse", "\\ifthenelse{${1:test}}{${2:then}}{${3:else}}", "Conditional", "ifthen"],
  ["\\AtBeginDocument", "\\AtBeginDocument{${1:code}}", "Hook at \\begin{document}"],
  ["\\AtEndDocument", "\\AtEndDocument{${1:code}}", "Hook at \\end{document}"],
]);

const sectioning = g({ type: "keyword" }, [
  ["\\part", "\\part{${1:title}}", "Part"],
  ["\\chapter", "\\chapter{${1:title}}\n\\label{chap:${2:label}}", "Chapter"],
  ["\\section", "\\section{${1:title}}\n\\label{sec:${2:label}}", "Section"],
  ["\\subsection", "\\subsection{${1:title}}\n\\label{sec:${2:label}}", "Subsection"],
  ["\\subsubsection", "\\subsubsection{${1:title}}", "Subsubsection"],
  ["\\paragraph", "\\paragraph{${1:title}}", "Paragraph heading"],
  ["\\subparagraph", "\\subparagraph{${1:title}}", "Subparagraph heading"],
  ["\\part*", "\\part*{${1:title}}", "Unnumbered part"],
  ["\\chapter*", "\\chapter*{${1:title}}", "Unnumbered chapter"],
  ["\\section*", "\\section*{${1:title}}", "Unnumbered section"],
  ["\\subsection*", "\\subsection*{${1:title}}", "Unnumbered subsection"],
  ["\\subsubsection*", "\\subsubsection*{${1:title}}", "Unnumbered subsubsection"],
]);

// ---------------------------------------------------------------------------
// Text formatting, sizes, breaks, spacing, boxes
// ---------------------------------------------------------------------------
const textFormat = g({ type: "function" }, [
  ["\\textbf", "\\textbf{${1:text}}", "Bold"],
  ["\\textit", "\\textit{${1:text}}", "Italic"],
  ["\\emph", "\\emph{${1:text}}", "Emphasis"],
  ["\\underline", "\\underline{${1:text}}", "Underline"],
  ["\\texttt", "\\texttt{${1:text}}", "Typewriter"],
  ["\\textsc", "\\textsc{${1:text}}", "Small caps"],
  ["\\textsf", "\\textsf{${1:text}}", "Sans serif"],
  ["\\textrm", "\\textrm{${1:text}}", "Roman"],
  ["\\textsl", "\\textsl{${1:text}}", "Slanted"],
  ["\\textup", "\\textup{${1:text}}", "Upright"],
  ["\\textmd", "\\textmd{${1:text}}", "Medium weight"],
  ["\\textnormal", "\\textnormal{${1:text}}", "Normal font"],
  ["\\textsuperscript", "\\textsuperscript{${1:text}}", "Superscript text"],
  ["\\textsubscript", "\\textsubscript{${1:text}}", "Subscript text"],
  ["\\bfseries", "", "Bold (declaration)"],
  ["\\itshape", "", "Italic (declaration)"],
  ["\\ttfamily", "", "Typewriter (declaration)"],
  ["\\scshape", "", "Small caps (declaration)"],
  ["\\sffamily", "", "Sans serif (declaration)"],
  ["\\rmfamily", "", "Roman (declaration)"],
  ["\\mdseries", "", "Medium (declaration)"],
  ["\\upshape", "", "Upright (declaration)"],
  ["\\slshape", "", "Slanted (declaration)"],
  ["\\normalfont", "", "Reset font"],
  ["\\MakeUppercase", "\\MakeUppercase{${1:text}}", "Uppercase"],
  ["\\MakeLowercase", "\\MakeLowercase{${1:text}}", "Lowercase"],
  ["\\sout", "\\sout{${1:text}}", "Strike out", "ulem"],
  ["\\uline", "\\uline{${1:text}}", "Underline (breakable)", "ulem"],
  ["\\uwave", "\\uwave{${1:text}}", "Wavy underline", "ulem"],
  ["\\hl", "\\hl{${1:text}}", "Highlight", "soul"],
  ["\\st", "\\st{${1:text}}", "Strike through", "soul"],
  ["\\enquote", "\\enquote{${1:text}}", "Quotation marks", "csquotes"],
  ["\\foreignlanguage", "\\foreignlanguage{${1:language}}{${2:text}}", "Text in another language", "babel"],
  ["\\verb", "\\verb|${1:code}|", "Inline verbatim"],
  ["\\lstinline", "\\lstinline|${1:code}|", "Inline code", "listings"],
  ["\\mintinline", "\\mintinline{${1:python}}|${2:code}|", "Inline code", "minted"],
  ["\\lipsum", "\\lipsum[${1:1-2}]", "Dummy text", "lipsum"],
  ["\\blindtext", "", "Dummy text", "blindtext"],
]);
const textFormatPkgs: Record<string, string> = {
  "\\sout": "ulem", "\\uline": "ulem", "\\uwave": "ulem", "\\hl": "soul", "\\st": "soul",
  "\\enquote": "csquotes", "\\foreignlanguage": "babel", "\\lstinline": "listings",
  "\\mintinline": "minted", "\\lipsum": "lipsum", "\\blindtext": "blindtext",
};
for (const c of textFormat) {
  const p = textFormatPkgs[c.label];
  if (p) { c.pkg = p; delete c.info; }
}

const sizes = g({ type: "keyword" }, [
  ["\\tiny", "", "Font size: tiny"],
  ["\\scriptsize", "", "Font size: script"],
  ["\\footnotesize", "", "Font size: footnote"],
  ["\\small", "", "Font size: small"],
  ["\\normalsize", "", "Font size: normal"],
  ["\\large", "", "Font size: large"],
  ["\\Large", "", "Font size: Large"],
  ["\\LARGE", "", "Font size: LARGE"],
  ["\\huge", "", "Font size: huge"],
  ["\\Huge", "", "Font size: Huge"],
  ["\\fontsize", "\\fontsize{${1:12}}{${2:14}}\\selectfont", "Explicit font size"],
  ["\\selectfont", "", "Apply font changes"],
]);

const spacing = g({ type: "function" }, [
  ["\\newpage", "", "New page"],
  ["\\clearpage", "", "New page, flush floats"],
  ["\\cleardoublepage", "", "New odd page, flush floats"],
  ["\\pagebreak", "", "Page break"],
  ["\\nopagebreak", "", "Discourage page break"],
  ["\\linebreak", "", "Line break (justified)"],
  ["\\nolinebreak", "", "Discourage line break"],
  ["\\newline", "", "New line"],
  ["\\hspace", "\\hspace{${1:1em}}", "Horizontal space"],
  ["\\hspace*", "\\hspace*{${1:1em}}", "Horizontal space (kept at line start)"],
  ["\\vspace", "\\vspace{${1:1em}}", "Vertical space"],
  ["\\vspace*", "\\vspace*{${1:1em}}", "Vertical space (kept at page top)"],
  ["\\hfill", "", "Horizontal fill"],
  ["\\vfill", "", "Vertical fill"],
  ["\\hrulefill", "", "Fill with rule"],
  ["\\dotfill", "", "Fill with dots"],
  ["\\smallskip", "", "Small vertical skip"],
  ["\\medskip", "", "Medium vertical skip"],
  ["\\bigskip", "", "Big vertical skip"],
  ["\\noindent", "", "No paragraph indent"],
  ["\\indent", "", "Paragraph indent"],
  ["\\par", "", "End paragraph"],
  ["\\centering", "", "Center (declaration)"],
  ["\\raggedright", "", "Left-align (declaration)"],
  ["\\raggedleft", "", "Right-align (declaration)"],
  ["\\onehalfspacing", "", "1.5 line spacing", "setspace"],
  ["\\doublespacing", "", "Double spacing", "setspace"],
  ["\\singlespacing", "", "Single spacing", "setspace"],
  ["\\phantom", "\\phantom{${1:text}}", "Invisible box of text size"],
  ["\\hphantom", "\\hphantom{${1:text}}", "Invisible box (width only)"],
  ["\\vphantom", "\\vphantom{${1:text}}", "Invisible box (height only)"],
  ["\\strut", "", "Invisible strut"],
  ["\\enspace", "", "Half-em space"],
  ["\\quad", "", "1em space"],
  ["\\qquad", "", "2em space"],
]);
for (const c of spacing) {
  if (c.info === "setspace") { c.pkg = "setspace"; delete c.info; }
}

const boxes = g({ type: "function" }, [
  ["\\mbox", "\\mbox{${1:text}}", "Unbreakable box"],
  ["\\fbox", "\\fbox{${1:text}}", "Framed box"],
  ["\\framebox", "\\framebox[${1:width}][${2:c}]{${3:text}}", "Framed box with width"],
  ["\\makebox", "\\makebox[${1:width}][${2:c}]{${3:text}}", "Box with width"],
  ["\\parbox", "\\parbox{${1:0.5\\linewidth}}{${2:text}}", "Paragraph box"],
  ["\\raisebox", "\\raisebox{${1:1ex}}{${2:text}}", "Raise a box"],
  ["\\rule", "\\rule{${1:\\linewidth}}{${2:0.4pt}}", "Rule (line)"],
  ["\\colorbox", "\\colorbox{${1:yellow}}{${2:text}}", "Colored box", "xcolor"],
  ["\\fcolorbox", "\\fcolorbox{${1:black}}{${2:yellow}}{${3:text}}", "Framed colored box", "xcolor"],
  ["\\rotatebox", "\\rotatebox{${1:90}}{${2:text}}", "Rotate", "graphicx"],
  ["\\scalebox", "\\scalebox{${1:0.8}}{${2:content}}", "Scale", "graphicx"],
  ["\\resizebox", "\\resizebox{${1:\\linewidth}}{!}{${2:content}}", "Resize", "graphicx"],
  ["\\reflectbox", "\\reflectbox{${1:text}}", "Mirror", "graphicx"],
  ["\\tcbox", "\\tcbox{${1:text}}", "tcolorbox inline box", "tcolorbox"],
]);
for (const c of boxes) {
  if (c.info) { c.pkg = c.info; delete c.info; }
}

// ---------------------------------------------------------------------------
// Lists, references, citations, footnotes, links, colors
// ---------------------------------------------------------------------------
const lists = g({ type: "keyword" }, [
  ["\\item", "\\item ${}", "List item"],
  ["\\item[]", "\\item[${1:label}] ${}", "List item with label"],
  ["\\setlist", "\\setlist{${1:nosep}}", "List settings", "enumitem"],
  ["\\newlist", "\\newlist{${1:name}}{${2:enumerate}}{${3:3}}", "New list type", "enumitem"],
]);
lists[2].pkg = "enumitem"; delete lists[2].info;
lists[3].pkg = "enumitem"; delete lists[3].info;

const refs = g({ type: "function" }, [
  ["\\label", "\\label{${1:key}}", "Label for cross-references"],
  ["\\ref", "\\ref{${1:key}}", "Reference"],
  ["\\eqref", "\\eqref{${1:eq:}}", "Equation reference (with parentheses)"],
  ["\\pageref", "\\pageref{${1:key}}", "Page reference"],
  ["\\autoref", "\\autoref{${1:key}}", "Reference with type name"],
  ["\\Autoref", "\\Autoref{${1:key}}", "Reference with capitalized type name"],
  ["\\nameref", "\\nameref{${1:key}}", "Reference by title"],
  ["\\cref", "\\cref{${1:key}}", "Clever reference"],
  ["\\Cref", "\\Cref{${1:key}}", "Clever reference (capitalized)"],
  ["\\crefrange", "\\crefrange{${1:start}}{${2:end}}", "Range of references"],
  ["\\cpageref", "\\cpageref{${1:key}}", "Clever page reference"],
  ["\\vref", "\\vref{${1:key}}", "Reference with page info"],
  ["\\subref", "\\subref{${1:key}}", "Subfigure reference"],
]);
const refPkgs: Record<string, string> = {
  "\\autoref": "hyperref", "\\Autoref": "hyperref", "\\nameref": "hyperref", "\\cref": "cleveref",
  "\\Cref": "cleveref", "\\crefrange": "cleveref", "\\cpageref": "cleveref", "\\vref": "varioref",
  "\\subref": "subcaption", "\\eqref": "amsmath",
};
for (const c of refs) { const p = refPkgs[c.label]; if (p) c.pkg = p; }

const citations: CmdCompletion[] = [
  ...g({ type: "function" }, [
    ["\\cite", "\\cite{${1:key}}", "Citation"],
    ["\\cite[]", "\\cite[${1:p.~1}]{${2:key}}", "Citation with page/note"],
    ["\\nocite", "\\nocite{${1:*}}", "Add to bibliography without citing"],
    ["\\bibliography", "\\bibliography{${1:refs}}", "BibTeX database"],
    ["\\bibliographystyle", "\\bibliographystyle{${1:plain}}", "BibTeX style"],
    ["\\bibitem", "\\bibitem{${1:key}} ${2:entry}", "Bibliography item"],
  ]),
  ...g({ type: "function", pkg: "natbib" }, [
    ["\\citep", "\\citep{${1:key}}", "Parenthetical citation"],
    ["\\citet", "\\citet{${1:key}}", "Textual citation"],
    ["\\citealp", "\\citealp{${1:key}}", "Citation without parentheses"],
    ["\\citealt", "\\citealt{${1:key}}", "Textual citation without parentheses"],
    ["\\citeauthor", "\\citeauthor{${1:key}}", "Author name(s)"],
    ["\\citeyear", "\\citeyear{${1:key}}", "Year"],
    ["\\citeyearpar", "\\citeyearpar{${1:key}}", "Year in parentheses"],
    ["\\citep*", "\\citep*{${1:key}}", "Parenthetical, full author list"],
    ["\\citet*", "\\citet*{${1:key}}", "Textual, full author list"],
    ["\\Citet", "\\Citet{${1:key}}", "Textual citation (capitalized)"],
  ]),
  ...g({ type: "function", pkg: "biblatex" }, [
    ["\\parencite", "\\parencite{${1:key}}", "Citation in parentheses"],
    ["\\Parencite", "\\Parencite{${1:key}}", "Citation in parentheses (capitalized)"],
    ["\\textcite", "\\textcite{${1:key}}", "Textual citation"],
    ["\\Textcite", "\\Textcite{${1:key}}", "Textual citation (capitalized)"],
    ["\\autocite", "\\autocite{${1:key}}", "Style-dependent citation"],
    ["\\Autocite", "\\Autocite{${1:key}}", "Style-dependent citation (capitalized)"],
    ["\\footcite", "\\footcite{${1:key}}", "Citation in a footnote"],
    ["\\fullcite", "\\fullcite{${1:key}}", "Full bibliography entry"],
    ["\\smartcite", "\\smartcite{${1:key}}", "Footnote or parenthetical citation"],
    ["\\supercite", "\\supercite{${1:key}}", "Superscript citation"],
    ["\\cites", "\\cites{${1:key1}}{${2:key2}}", "Multiple citations"],
    ["\\citetitle", "\\citetitle{${1:key}}", "Title of work"],
    ["\\citeurl", "\\citeurl{${1:key}}", "URL of work"],
    ["\\citedate", "\\citedate{${1:key}}", "Date of work"],
    ["\\addbibresource", "\\addbibresource{${1:refs.bib}}", "Bibliography database"],
    ["\\printbibliography", "\\printbibliography${1:[heading=bibintoc]}", "Print bibliography"],
    ["\\printbibheading", "\\printbibheading", "Print bibliography heading"],
    ["\\DeclareFieldFormat", "\\DeclareFieldFormat{${1:title}}{${2:#1}}", "Field format"],
    ["\\ExecuteBibliographyOptions", "\\ExecuteBibliographyOptions{${1:option}}", "biblatex options"],
  ]),
];

const notes = g({ type: "function" }, [
  ["\\footnote", "\\footnote{${1:text}}", "Footnote"],
  ["\\footnotemark", "", "Footnote mark"],
  ["\\footnotetext", "\\footnotetext{${1:text}}", "Footnote text"],
  ["\\marginpar", "\\marginpar{${1:text}}", "Margin note"],
  ["\\todo", "\\todo{${1:text}}", "Todo note"],
  ["\\todo[inline]", "\\todo[inline]{${1:text}}", "Inline todo note"],
  ["\\missingfigure", "\\missingfigure{${1:description}}", "Placeholder figure"],
  ["\\listoftodos", "", "List of todos"],
]);
for (const c of notes) if (/todo|missing/.test(c.label)) c.pkg = "todonotes";

const links = g({ type: "function", pkg: "hyperref" }, [
  ["\\href", "\\href{${1:https://}}{${2:text}}", "Hyperlink"],
  ["\\url", "\\url{${1:https://}}", "URL"],
  ["\\nolinkurl", "\\nolinkurl{${1:url}}", "URL without link"],
  ["\\hyperref", "\\hyperref[${1:label}]{${2:text}}", "Link to label"],
  ["\\hyperlink", "\\hyperlink{${1:target}}{${2:text}}", "Link to target"],
  ["\\hypertarget", "\\hypertarget{${1:name}}{${2:text}}", "Link target"],
  ["\\phantomsection", "", "Anchor for ToC entries"],
  ["\\texorpdfstring", "\\texorpdfstring{${1:TeX}}{${2:PDF}}", "Different text for PDF bookmarks"],
]);

const colors = g({ type: "function", pkg: "xcolor" }, [
  ["\\color", "\\color{${1:red}}", "Set text color"],
  ["\\textcolor", "\\textcolor{${1:red}}{${2:text}}", "Colored text"],
  ["\\definecolor", "\\definecolor{${1:name}}{${2:HTML}}{${3:1F77B4}}", "Define a color"],
  ["\\colorlet", "\\colorlet{${1:name}}{${2:blue!50!black}}", "Define color from mix"],
  ["\\pagecolor", "\\pagecolor{${1:white}}", "Page background color"],
  ["\\rowcolor", "\\rowcolor{${1:gray!15}}", "Table row color"],
  ["\\cellcolor", "\\cellcolor{${1:gray!15}}", "Table cell color"],
  ["\\columncolor", "\\columncolor{${1:gray!15}}", "Table column color"],
  ["\\rowcolors", "\\rowcolors{${1:2}}{${2:gray!10}}{${3:white}}", "Alternating row colors"],
]);

// ---------------------------------------------------------------------------
// Floats, graphics, tables
// ---------------------------------------------------------------------------
const floats = g({ type: "function" }, [
  ["\\includegraphics", "\\includegraphics[width=${1:0.8}\\linewidth]{${2:file}}", "Insert image", "graphicx"],
  ["\\includegraphics[]", "\\includegraphics[${1:width=\\linewidth,height=5cm,keepaspectratio}]{${2:file}}", "Insert image with options", "graphicx"],
  ["\\caption", "\\caption{${1:caption}}", "Float caption"],
  ["\\caption[]", "\\caption[${1:short}]{${2:long caption}}", "Caption with short version"],
  ["\\captionof", "\\captionof{${1:figure}}{${2:caption}}", "Caption outside float", "caption"],
  ["\\captionsetup", "\\captionsetup{${1:font=small,labelfont=bf}}", "Caption options", "caption"],
  ["\\subcaptionbox", "\\subcaptionbox{${1:caption}}{${2:content}}", "Subfigure box", "subcaption"],
  ["\\FloatBarrier", "", "Keep floats before this point", "placeins"],
  ["\\multicolumn", "\\multicolumn{${1:2}}{${2:c}}{${3:text}}", "Span columns"],
  ["\\multirow", "\\multirow{${1:2}}{${2:*}}{${3:text}}", "Span rows", "multirow"],
  ["\\toprule", "", "Top rule", "booktabs"],
  ["\\midrule", "", "Middle rule", "booktabs"],
  ["\\bottomrule", "", "Bottom rule", "booktabs"],
  ["\\cmidrule", "\\cmidrule(${1:lr}){${2:1-2}}", "Partial rule", "booktabs"],
  ["\\addlinespace", "", "Extra row space", "booktabs"],
  ["\\hline", "", "Horizontal line"],
  ["\\cline", "\\cline{${1:1-2}}", "Partial horizontal line"],
  ["\\tabularnewline", "", "End table row"],
  ["\\arraystretch", "\\renewcommand{\\arraystretch}{${1:1.2}}", "Row height factor"],
  ["\\tabcolsep", "\\setlength{\\tabcolsep}{${1:6pt}}", "Column separation"],
  ["\\newcolumntype", "\\newcolumntype{${1:C}}{>{\\centering\\arraybackslash}${2:X}}", "New column type", "array"],
  ["\\arraybackslash", "", "Restore \\ in p-columns", "array"],
  ["\\tablenum", "\\tablenum{${1:1.23}}", "Aligned number in table", "siunitx"],
]);
for (const c of floats) if (c.info) { c.pkg = c.info; delete c.info; }

// ---------------------------------------------------------------------------
// Math: structure, fonts, accents, operators, delimiters, misc
// ---------------------------------------------------------------------------
const mathStruct = g({ type: "function", math: true }, [
  ["\\frac", "\\frac{${1:num}}{${2:den}}", "Fraction"],
  ["\\dfrac", "\\dfrac{${1:num}}{${2:den}}", "Display-style fraction"],
  ["\\tfrac", "\\tfrac{${1:num}}{${2:den}}", "Text-style fraction"],
  ["\\cfrac", "\\cfrac{${1:num}}{${2:den}}", "Continued fraction"],
  ["\\sqrt", "\\sqrt{${1:x}}", "Square root"],
  ["\\sqrt[]", "\\sqrt[${1:n}]{${2:x}}", "n-th root"],
  ["\\binom", "\\binom{${1:n}}{${2:k}}", "Binomial coefficient"],
  ["\\dbinom", "\\dbinom{${1:n}}{${2:k}}", "Display binomial"],
  ["\\tbinom", "\\tbinom{${1:n}}{${2:k}}", "Text binomial"],
  ["\\sum", "\\sum_{${1:i=1}}^{${2:n}} ${}", "Sum"],
  ["\\prod", "\\prod_{${1:i=1}}^{${2:n}} ${}", "Product"],
  ["\\coprod", "\\coprod_{${1:i}} ${}", "Coproduct"],
  ["\\int", "\\int_{${1:a}}^{${2:b}} ${3:f(x)} \\,\\mathrm{d}${4:x}", "Integral"],
  ["\\iint", "\\iint_{${1:D}} ${}", "Double integral"],
  ["\\iiint", "\\iiint_{${1:V}} ${}", "Triple integral"],
  ["\\oint", "\\oint_{${1:C}} ${}", "Contour integral"],
  ["\\lim", "\\lim_{${1:x \\to \\infty}} ${}", "Limit"],
  ["\\limsup", "\\limsup_{${1:n \\to \\infty}} ${}", "Limit superior"],
  ["\\liminf", "\\liminf_{${1:n \\to \\infty}} ${}", "Limit inferior"],
  ["\\sup", "\\sup_{${1:x}} ${}", "Supremum"],
  ["\\inf", "\\inf_{${1:x}} ${}", "Infimum"],
  ["\\max", "\\max_{${1:x}} ${}", "Maximum"],
  ["\\min", "\\min_{${1:x}} ${}", "Minimum"],
  ["\\argmax", "\\operatorname*{arg\\,max}_{${1:x}} ${}", "arg max (via \\operatorname*)"],
  ["\\argmin", "\\operatorname*{arg\\,min}_{${1:x}} ${}", "arg min (via \\operatorname*)"],
  ["\\operatorname", "\\operatorname{${1:name}}", "Upright operator name", "amsmath"],
  ["\\operatorname*", "\\operatorname*{${1:name}}_{${2:sub}}", "Operator with limits", "amsmath"],
  ["\\left(", "\\left( ${} \\right)", "Auto-sized parentheses"],
  ["\\left[", "\\left[ ${} \\right]", "Auto-sized brackets"],
  ["\\left|", "\\left| ${} \\right|", "Auto-sized bars"],
  ["\\left\\langle", "\\left\\langle ${} \\right\\rangle", "Auto-sized angle brackets"],
  ["\\left.", "\\left. ${1} \\right|_{${2:x=0}}", "Evaluation bar"],
  ["\\left", "", "Left auto-sized delimiter"],
  ["\\right", "", "Right auto-sized delimiter"],
  ["\\middle", "\\middle|", "Middle auto-sized delimiter"],
  ["\\big", "", "Bigger delimiter"],
  ["\\Big", "", "Bigger delimiter"],
  ["\\bigg", "", "Even bigger delimiter"],
  ["\\Bigg", "", "Biggest delimiter"],
  ["\\bigl", "", "Big left delimiter"],
  ["\\bigr", "", "Big right delimiter"],
  ["\\Bigl", "", "Big left delimiter"],
  ["\\Bigr", "", "Big right delimiter"],
  ["\\text", "\\text{${1:text}}", "Text in math", "amsmath"],
  ["\\intertext", "\\intertext{${1:text}}", "Text between aligned lines", "amsmath"],
  ["\\shortintertext", "\\shortintertext{${1:text}}", "Short text between aligned lines", "mathtools"],
  ["\\overline", "\\overline{${1:x}}", "Overline"],
  ["\\underline", "", ""],
  ["\\overbrace", "\\overbrace{${1:x}}^{${2:text}}", "Brace over"],
  ["\\underbrace", "\\underbrace{${1:x}}_{${2:text}}", "Brace under"],
  ["\\overset", "\\overset{${1:above}}{${2:x}}", "Symbol above", "amsmath"],
  ["\\underset", "\\underset{${1:below}}{${2:x}}", "Symbol below", "amsmath"],
  ["\\stackrel", "\\stackrel{${1:above}}{${2:=}}", "Stack relation"],
  ["\\xrightarrow", "\\xrightarrow{${1:text}}", "Extensible right arrow", "amsmath"],
  ["\\xleftarrow", "\\xleftarrow{${1:text}}", "Extensible left arrow", "amsmath"],
  ["\\substack", "\\substack{${1:i<n} \\\\ ${2:j<m}}", "Multi-line subscript", "amsmath"],
  ["\\boxed", "\\boxed{${1:x}}", "Boxed formula", "amsmath"],
  ["\\cancel", "\\cancel{${1:x}}", "Cancel (strike)", "cancel"],
  ["\\cancelto", "\\cancelto{${1:0}}{${2:x}}", "Cancel to value", "cancel"],
  ["\\tag", "\\tag{${1:1}}", "Custom equation tag", "amsmath"],
  ["\\notag", "", "No equation number", "amsmath"],
  ["\\nonumber", "", "No equation number"],
  ["\\displaystyle", "", "Display math style"],
  ["\\textstyle", "", "Text math style"],
  ["\\scriptstyle", "", "Script math style"],
  ["\\scriptscriptstyle", "", "Scriptscript math style"],
  ["\\ensuremath", "\\ensuremath{${1:x}}", "Math mode if needed"],
  ["\\mod", "\\mod{${1:n}}", "Modulo (spaced)"],
  ["\\pmod", "\\pmod{${1:n}}", "Parenthesised modulo"],
  ["\\pod", "\\pod{${1:n}}", "Parenthesised (no 'mod')"],
  ["\\allowdisplaybreaks", "", "Allow page breaks in displays", "amsmath"],
  ["\\mathllap", "\\mathllap{${1:x}}", "Left overlap in math", "mathtools"],
  ["\\mathrlap", "\\mathrlap{${1:x}}", "Right overlap in math", "mathtools"],
  ["\\mathclap", "\\mathclap{${1:x}}", "Centered overlap in math", "mathtools"],
  ["\\smash", "\\smash{${1:x}}", "Zero height/depth"],
  ["\\mathstrut", "", "Math strut"],
]);
// \underline already defined in text formatting — drop duplicate placeholder row
const mathStructClean = mathStruct.filter((c) => !(c.label === "\\underline" && !c.snippet));
for (const c of mathStructClean) if (c.info) { c.pkg = c.info; delete c.info; }
for (const l of ["\\nonumber", "\\displaystyle", "\\textstyle", "\\scriptstyle", "\\scriptscriptstyle", "\\allowdisplaybreaks", "\\notag", "\\mathstrut", "\\left", "\\right", "\\big", "\\Big", "\\bigg", "\\Bigg", "\\bigl", "\\bigr", "\\Bigl", "\\Bigr"]) {
  const c = mathStructClean.find((x) => x.label === l);
  if (c) c.type = "keyword";
}

const mathFonts = g({ type: "function", math: true }, [
  ["\\mathbb", "\\mathbb{${1:R}}", "Blackboard bold", "amssymb"],
  ["\\mathcal", "\\mathcal{${1:A}}", "Calligraphic"],
  ["\\mathscr", "\\mathscr{${1:A}}", "Script", "mathrsfs"],
  ["\\mathfrak", "\\mathfrak{${1:g}}", "Fraktur", "amssymb"],
  ["\\mathrm", "\\mathrm{${1:x}}", "Upright roman"],
  ["\\mathbf", "\\mathbf{${1:x}}", "Bold"],
  ["\\mathit", "\\mathit{${1:x}}", "Italic"],
  ["\\mathsf", "\\mathsf{${1:x}}", "Sans serif"],
  ["\\mathtt", "\\mathtt{${1:x}}", "Typewriter"],
  ["\\boldsymbol", "\\boldsymbol{${1:\\alpha}}", "Bold symbol", "amsmath"],
  ["\\bm", "\\bm{${1:x}}", "Bold math", "bm"],
  ["\\mathnormal", "\\mathnormal{${1:x}}", "Normal math font"],
  ["\\pmb", "\\pmb{${1:x}}", "Poor man's bold", "amsmath"],
]);
for (const c of mathFonts) if (c.info) { c.pkg = c.info; delete c.info; }

const accents = g({ type: "function", math: true }, [
  ["\\hat", "\\hat{${1:a}}", "â  hat"],
  ["\\widehat", "\\widehat{${1:ab}}", "Wide hat"],
  ["\\tilde", "\\tilde{${1:a}}", "ã  tilde"],
  ["\\widetilde", "\\widetilde{${1:ab}}", "Wide tilde"],
  ["\\bar", "\\bar{${1:a}}", "ā  bar"],
  ["\\vec", "\\vec{${1:v}}", "Vector arrow"],
  ["\\dot", "\\dot{${1:x}}", "ẋ  dot"],
  ["\\ddot", "\\ddot{${1:x}}", "ẍ  double dot"],
  ["\\dddot", "\\dddot{${1:x}}", "Triple dot", "amsmath"],
  ["\\acute", "\\acute{${1:a}}", "á  acute"],
  ["\\grave", "\\grave{${1:a}}", "à  grave"],
  ["\\check", "\\check{${1:a}}", "ǎ  check"],
  ["\\breve", "\\breve{${1:a}}", "ă  breve"],
  ["\\mathring", "\\mathring{${1:a}}", "å  ring"],
  ["\\overrightarrow", "\\overrightarrow{${1:AB}}", "Arrow over"],
  ["\\overleftarrow", "\\overleftarrow{${1:AB}}", "Left arrow over"],
  ["\\overleftrightarrow", "\\overleftrightarrow{${1:AB}}", "Double arrow over"],
]);
for (const c of accents) if (c.info) { c.pkg = c.info; delete c.info; }

const mathFuncs: CmdCompletion[] = [
  "sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh", "coth",
  "log", "ln", "lg", "exp", "det", "dim", "ker", "deg", "gcd", "hom", "arg", "Pr", "bmod",
].map((n) => ({ label: "\\" + n, detail: n + " (operator)", type: "function" as const, math: true }));

const greek = sym({}, [
  ["alpha", "α"], ["beta", "β"], ["gamma", "γ"], ["delta", "δ"], ["epsilon", "ϵ"], ["varepsilon", "ε"],
  ["zeta", "ζ"], ["eta", "η"], ["theta", "θ"], ["vartheta", "ϑ"], ["iota", "ι"], ["kappa", "κ"],
  ["varkappa", "ϰ", "amssymb"], ["lambda", "λ"], ["mu", "μ"], ["nu", "ν"], ["xi", "ξ"], ["pi", "π"],
  ["varpi", "ϖ"], ["rho", "ρ"], ["varrho", "ϱ"], ["sigma", "σ"], ["varsigma", "ς"], ["tau", "τ"],
  ["upsilon", "υ"], ["phi", "ϕ"], ["varphi", "φ"], ["chi", "χ"], ["psi", "ψ"], ["omega", "ω"],
  ["Gamma", "Γ"], ["Delta", "Δ"], ["Theta", "Θ"], ["Lambda", "Λ"], ["Xi", "Ξ"], ["Pi", "Π"],
  ["Sigma", "Σ"], ["Upsilon", "Υ"], ["Phi", "Φ"], ["Psi", "Ψ"], ["Omega", "Ω"],
  ["varGamma", "Γ", "amsmath"], ["varDelta", "Δ", "amsmath"], ["varOmega", "Ω", "amsmath"], ["digamma", "ϝ", "amssymb"],
]);

const relations = sym({}, [
  ["leq", "≤"], ["geq", "≥"], ["le", "≤"], ["ge", "≥"], ["neq", "≠"], ["ne", "≠"], ["approx", "≈"],
  ["equiv", "≡"], ["sim", "∼"], ["simeq", "≃"], ["cong", "≅"], ["propto", "∝"], ["ll", "≪"], ["gg", "≫"],
  ["subset", "⊂"], ["supset", "⊃"], ["subseteq", "⊆"], ["supseteq", "⊇"], ["subsetneq", "⊊", "amssymb"],
  ["in", "∈"], ["notin", "∉"], ["ni", "∋"], ["perp", "⊥"], ["parallel", "∥"], ["mid", "∣"],
  ["nmid", "∤", "amssymb"], ["prec", "≺"], ["succ", "≻"], ["preceq", "⪯"], ["succeq", "⪰"],
  ["doteq", "≐"], ["models", "⊨"], ["vdash", "⊢"], ["dashv", "⊣"], ["asymp", "≍"],
  ["leqslant", "⩽", "amssymb"], ["geqslant", "⩾", "amssymb"], ["lesssim", "≲", "amssymb"],
  ["gtrsim", "≳", "amssymb"], ["coloneqq", "≔", "mathtools"], ["triangleq", "≜", "amssymb"],
  ["approxeq", "≊", "amssymb"], ["neg", "¬"], ["sqsubseteq", "⊑"], ["bowtie", "⋈"],
]);

const arrows = sym({}, [
  ["to", "→"], ["rightarrow", "→"], ["leftarrow", "←"], ["gets", "←"], ["leftrightarrow", "↔"],
  ["Rightarrow", "⇒"], ["Leftarrow", "⇐"], ["Leftrightarrow", "⇔"], ["implies", "⟹"], ["impliedby", "⟸"],
  ["iff", "⟺"], ["mapsto", "↦"], ["longmapsto", "⟼"], ["longrightarrow", "⟶"], ["longleftarrow", "⟵"],
  ["Longrightarrow", "⟹"], ["uparrow", "↑"], ["downarrow", "↓"], ["updownarrow", "↕"], ["Uparrow", "⇑"],
  ["Downarrow", "⇓"], ["nearrow", "↗"], ["searrow", "↘"], ["swarrow", "↙"], ["nwarrow", "↖"],
  ["hookrightarrow", "↪"], ["hookleftarrow", "↩"], ["rightharpoonup", "⇀"], ["rightleftharpoons", "⇌"],
  ["leadsto", "⇝", "amssymb"], ["twoheadrightarrow", "↠", "amssymb"], ["rightrightarrows", "⇉", "amssymb"],
]);

const binops = sym({}, [
  ["pm", "±"], ["mp", "∓"], ["times", "×"], ["div", "÷"], ["cdot", "⋅"], ["ast", "∗"], ["star", "⋆"],
  ["circ", "∘"], ["bullet", "∙"], ["oplus", "⊕"], ["otimes", "⊗"], ["ominus", "⊖"], ["odot", "⊙"],
  ["cup", "∪"], ["cap", "∩"], ["setminus", "∖"], ["wedge", "∧"], ["vee", "∨"], ["land", "∧"], ["lor", "∨"],
  ["sqcup", "⊔"], ["sqcap", "⊓"], ["uplus", "⊎"], ["amalg", "⨿"], ["wr", "≀"], ["diamond", "⋄"],
]);

const bigops = sym({ type: "function" }, [
  ["bigcup", "⋃"], ["bigcap", "⋂"], ["bigoplus", "⨁"], ["bigotimes", "⨂"], ["bigodot", "⨀"],
  ["bigvee", "⋁"], ["bigwedge", "⋀"], ["bigsqcup", "⨆"], ["biguplus", "⨄"],
]);

const delimiters: CmdCompletion[] = [
  ...sym({}, [
    ["langle", "⟨"], ["rangle", "⟩"], ["lfloor", "⌊"], ["rfloor", "⌋"], ["lceil", "⌈"], ["rceil", "⌉"],
    ["lvert", "|", "amsmath"], ["rvert", "|", "amsmath"], ["lVert", "‖", "amsmath"], ["rVert", "‖", "amsmath"],
    ["vert", "|"], ["Vert", "‖"], ["lbrace", "{"], ["rbrace", "}"],
  ]),
  { label: "\\{", detail: "{ (literal brace)", type: "constant" },
  { label: "\\}", detail: "} (literal brace)", type: "constant" },
];

const mathMisc = sym({}, [
  ["infty", "∞"], ["partial", "∂"], ["nabla", "∇"], ["hbar", "ℏ"], ["hslash", "ℏ", "amssymb"], ["ell", "ℓ"],
  ["Re", "ℜ"], ["Im", "ℑ"], ["aleph", "ℵ"], ["beth", "ℶ", "amssymb"], ["wp", "℘"], ["angle", "∠"],
  ["measuredangle", "∡", "amssymb"], ["triangle", "△"], ["square", "□", "amssymb"], ["Box", "□", "amssymb"],
  ["blacksquare", "■", "amssymb"], ["prime", "′"], ["forall", "∀"], ["exists", "∃"],
  ["nexists", "∄", "amssymb"], ["lnot", "¬"], ["emptyset", "∅"], ["varnothing", "∅", "amssymb"],
  ["top", "⊤"], ["bot", "⊥"], ["therefore", "∴", "amssymb"], ["because", "∵", "amssymb"],
  ["ldots", "…"], ["cdots", "⋯"], ["vdots", "⋮"], ["ddots", "⋱"], ["dots", "…"], ["dotsc", "…", "amsmath"],
  ["dotsb", "⋯", "amsmath"], ["colon", ":"], ["surd", "√"], ["flat", "♭"], ["sharp", "♯"], ["natural", "♮"],
  ["clubsuit", "♣"], ["heartsuit", "♡"], ["spadesuit", "♠"], ["diamondsuit", "♢"], ["checkmark", "✓", "amssymb"],
  ["complement", "∁", "amssymb"], ["mho", "℧", "amssymb"], ["imath", "ı"], ["jmath", "ȷ"],
]);
// a few of these work in text mode too
for (const c of mathMisc) if (["\\ldots", "\\dots"].includes(c.label)) c.math = false;

const mathSpacing = g({ type: "keyword", math: true }, [
  ["\\,", "", "Thin space"],
  ["\\:", "", "Medium space"],
  ["\\;", "", "Thick space"],
  ["\\!", "", "Negative thin space"],
]);

// ---------------------------------------------------------------------------
// amsthm, siunitx, physics
// ---------------------------------------------------------------------------
const amsthm = g({ type: "keyword", pkg: "amsthm" }, [
  ["\\newtheorem", "\\newtheorem{${1:theorem}}{${2:Theorem}}[${3:section}]", "Declare theorem environment"],
  ["\\newtheorem*", "\\newtheorem*{${1:remark}}{${2:Remark}}", "Declare unnumbered theorem"],
  ["\\theoremstyle", "\\theoremstyle{${1:definition}}", "plain / definition / remark"],
  ["\\qedhere", "", "Place QED symbol here"],
  ["\\qedsymbol", "", "QED symbol"],
  ["\\qed", "", "Print QED symbol"],
]);

const siunitx = g({ type: "function", pkg: "siunitx" }, [
  ["\\SI", "\\SI{${1:9.81}}{${2:\\metre\\per\\second\\squared}}", "Quantity (v2 syntax)"],
  ["\\si", "\\si{${1:\\kilo\\gram}}", "Unit (v2 syntax)"],
  ["\\qty", "\\qty{${1:9.81}}{${2:\\metre\\per\\second\\squared}}", "Quantity (siunitx v3)"],
  ["\\unit", "\\unit{${1:\\kilo\\gram}}", "Unit (siunitx v3)"],
  ["\\num", "\\num{${1:1.23e4}}", "Formatted number"],
  ["\\ang", "\\ang{${1:45}}", "Angle"],
  ["\\qtyrange", "\\qtyrange{${1:1}}{${2:10}}{${3:\\metre}}", "Quantity range"],
  ["\\numrange", "\\numrange{${1:1}}{${2:10}}", "Number range"],
  ["\\qtylist", "\\qtylist{${1:1;2;3}}{${2:\\metre}}", "Quantity list"],
  ["\\numlist", "\\numlist{${1:1;2;3}}", "Number list"],
  ["\\sisetup", "\\sisetup{${1:separate-uncertainty=true}}", "siunitx options"],
  ["\\metre", "", "m"], ["\\second", "", "s"], ["\\kilogram", "", "kg"], ["\\kelvin", "", "K"],
  ["\\newton", "", "N"], ["\\joule", "", "J"], ["\\watt", "", "W"], ["\\volt", "", "V"], ["\\hertz", "", "Hz"],
  ["\\pascal", "", "Pa"], ["\\ampere", "", "A"], ["\\percent", "", "%"], ["\\per", "", "Unit division"],
  ["\\squared", "", "Unit squared"], ["\\cubed", "", "Unit cubed"], ["\\kilo", "", "Prefix k"],
  ["\\milli", "", "Prefix m"], ["\\micro", "", "Prefix µ"], ["\\nano", "", "Prefix n"], ["\\mega", "", "Prefix M"],
  ["\\degreeCelsius", "", "°C"],
]);

const physics = g({ type: "function", pkg: "physics", math: true }, [
  ["\\bra", "\\bra{${1:\\psi}}", "⟨ψ| bra"],
  ["\\ket", "\\ket{${1:\\psi}}", "|ψ⟩ ket"],
  ["\\braket", "\\braket{${1:\\phi}}{${2:\\psi}}", "⟨φ|ψ⟩ inner product"],
  ["\\ketbra", "\\ketbra{${1:\\psi}}{${2:\\phi}}", "|ψ⟩⟨φ| outer product"],
  ["\\mel", "\\mel{${1:n}}{${2:H}}{${3:m}}", "Matrix element"],
  ["\\expval", "\\expval{${1:A}}", "Expectation value"],
  ["\\dv", "\\dv{${1:f}}{${2:x}}", "Total derivative"],
  ["\\dv[]", "\\dv[${1:2}]{${2:f}}{${3:x}}", "Higher total derivative"],
  ["\\pdv", "\\pdv{${1:f}}{${2:x}}", "Partial derivative"],
  ["\\pdv[]", "\\pdv[${1:2}]{${2:f}}{${3:x}}", "Higher partial derivative"],
  ["\\dd", "\\dd{${1:x}}", "Differential d"],
  ["\\abs", "\\abs{${1:x}}", "Absolute value"],
  ["\\norm", "\\norm{${1:x}}", "Norm"],
  ["\\comm", "\\comm{${1:A}}{${2:B}}", "Commutator"],
  ["\\acomm", "\\acomm{${1:A}}{${2:B}}", "Anticommutator"],
  ["\\order", "\\order{${1:x^2}}", "Big-O order"],
  ["\\eval", "\\eval{${1:f(x)}}_{${2:0}}^{${3:1}}", "Evaluated at"],
  ["\\grad", "", "Gradient ∇"],
  ["\\div", "", "Divergence ∇· (overrides ÷)"],
  ["\\curl", "", "Curl ∇×"],
  ["\\laplacian", "", "Laplacian ∇²"],
  ["\\vb", "\\vb{${1:r}}", "Bold vector"],
  ["\\vu", "\\vu{${1:r}}", "Unit vector"],
  ["\\tr", "", "Trace"],
  ["\\Tr", "", "Trace"],
]);
// \div is already a plain binary operator; keep the binop entry and drop physics duplicate
const physicsClean = physics.filter((c) => c.label !== "\\div");

// ---------------------------------------------------------------------------
// TikZ / pgfplots, beamer, algorithms, listings, misc packages
// ---------------------------------------------------------------------------
const tikz = g({ type: "function", pkg: "tikz" }, [
  ["\\draw", "\\draw[${1:->}] (${2:0,0}) -- (${3:1,1});", "Draw a path"],
  ["\\node", "\\node[${1:draw}] (${2:name}) at (${3:0,0}) {${4:text}};", "Place a node"],
  ["\\fill", "\\fill[${1:blue!20}] (${2:0,0}) rectangle (${3:1,1});", "Fill a path"],
  ["\\filldraw", "\\filldraw[fill=${1:blue!20}, draw=${2:black}] (${3:0,0}) circle (${4:1});", "Fill and draw"],
  ["\\path", "\\path (${1:0,0}) -- (${2:1,1});", "Path (invisible)"],
  ["\\coordinate", "\\coordinate (${1:A}) at (${2:0,0});", "Named coordinate"],
  ["\\foreach", "\\foreach \\${1:x} in {${2:1,...,5}} {${3}}", "Loop"],
  ["\\clip", "\\clip (${1:0,0}) rectangle (${2:4,3});", "Clip path"],
  ["\\shade", "\\shade[${1:left color=blue, right color=red}] (${2:0,0}) rectangle (${3:2,1});", "Shade"],
  ["\\usetikzlibrary", "\\usetikzlibrary{${1:arrows.meta,positioning}}", "Load TikZ libraries"],
  ["\\tikzset", "\\tikzset{${1:style}/.style={${2:draw}}}", "TikZ styles"],
  ["\\tikz", "\\tikz \\draw ${1:(0,0) -- (1,0)};", "Inline TikZ"],
  ["\\pgfplotsset", "\\pgfplotsset{${1:compat=1.18}}", "pgfplots options"],
  ["\\addplot", "\\addplot[${1:blue, thick}] {${2:x^2}};", "Plot (pgfplots)"],
  ["\\addplot coordinates", "\\addplot coordinates {(${1:0,0}) (${2:1,1})};", "Plot coordinates"],
  ["\\addplot table", "\\addplot table [x=${1:x}, y=${2:y}] {${3:data.dat}};", "Plot from table"],
  ["\\addplot3", "\\addplot3[${1:surf}] {${2:x*y}};", "3D plot"],
  ["\\addlegendentry", "\\addlegendentry{${1:label}}", "Legend entry"],
  ["\\pgfmathsetmacro", "\\pgfmathsetmacro{\\${1:name}}{${2:2*3}}", "Compute macro"],
]);
for (const c of tikz) if (/addplot|pgfplotsset|legend/.test(c.label)) c.pkg = "pgfplots";

const beamer = g({ type: "function", pkg: "beamer" }, [
  ["\\frametitle", "\\frametitle{${1:title}}", "Frame title"],
  ["\\framesubtitle", "\\framesubtitle{${1:subtitle}}", "Frame subtitle"],
  ["\\titlepage", "", "Title page frame content"],
  ["\\usetheme", "\\usetheme{${1:metropolis}}", "Presentation theme"],
  ["\\usecolortheme", "\\usecolortheme{${1:beaver}}", "Color theme"],
  ["\\usefonttheme", "\\usefonttheme{${1:professionalfonts}}", "Font theme"],
  ["\\useinnertheme", "\\useinnertheme{${1:circles}}", "Inner theme"],
  ["\\useoutertheme", "\\useoutertheme{${1:infolines}}", "Outer theme"],
  ["\\setbeamertemplate", "\\setbeamertemplate{${1:navigation symbols}}{${2}}", "Set template"],
  ["\\setbeamercolor", "\\setbeamercolor{${1:title}}{fg=${2:white}, bg=${3:blue}}", "Set color"],
  ["\\setbeamerfont", "\\setbeamerfont{${1:title}}{size=${2:\\large}}", "Set font"],
  ["\\institute", "\\institute{${1:Institute}}", "Author institute"],
  ["\\subtitle", "\\subtitle{${1:subtitle}}", "Subtitle"],
  ["\\titlegraphic", "\\titlegraphic{${1}}", "Title graphic"],
  ["\\logo", "\\logo{${1}}", "Logo"],
  ["\\pause", "", "Pause (overlay)"],
  ["\\onslide", "\\onslide<${1:2-}>{${2:content}}", "Show on slides"],
  ["\\only", "\\only<${1:2}>{${2:content}}", "Only on slides"],
  ["\\uncover", "\\uncover<${1:2-}>{${2:content}}", "Uncover on slides"],
  ["\\visible", "\\visible<${1:2-}>{${2:content}}", "Visible on slides"],
  ["\\invisible", "\\invisible<${1:1}>{${2:content}}", "Invisible on slides"],
  ["\\alert", "\\alert{${1:text}}", "Highlighted text"],
  ["\\structure", "\\structure{${1:text}}", "Structure-colored text"],
  ["\\note", "\\note{${1:speaker note}}", "Speaker note"],
  ["\\AtBeginSection", "\\AtBeginSection[]{\n\t\\begin{frame}{Outline}\n\t\t\\tableofcontents[currentsection]\n\t\\end{frame}\n}", "Outline at each section"],
  ["\\insertframenumber", "", "Current frame number"],
  ["\\inserttotalframenumber", "", "Total frames"],
]);

const algo = g({ type: "keyword", pkg: "algpseudocode" }, [
  ["\\State", "\\State ${}", "Statement"],
  ["\\If", "\\If{${1:condition}}\n\t\\State ${2}\n\\EndIf", "If block"],
  ["\\ElsIf", "\\ElsIf{${1:condition}}", "Else-if"],
  ["\\Else", "", "Else"],
  ["\\EndIf", "", "End if"],
  ["\\For", "\\For{${1:$i \\gets 1$ to $n$}}\n\t\\State ${2}\n\\EndFor", "For loop"],
  ["\\ForAll", "\\ForAll{${1:$x \\in S$}}\n\t\\State ${2}\n\\EndFor", "For-all loop"],
  ["\\EndFor", "", "End for"],
  ["\\While", "\\While{${1:condition}}\n\t\\State ${2}\n\\EndWhile", "While loop"],
  ["\\EndWhile", "", "End while"],
  ["\\Repeat", "\\Repeat\n\t\\State ${1}\n\\Until{${2:condition}}", "Repeat-until"],
  ["\\Return", "\\Return ${}", "Return"],
  ["\\Require", "\\Require ${}", "Input"],
  ["\\Ensure", "\\Ensure ${}", "Output"],
  ["\\Function", "\\Function{${1:Name}}{${2:args}}\n\t\\State ${3}\n\\EndFunction", "Function"],
  ["\\Procedure", "\\Procedure{${1:Name}}{${2:args}}\n\t\\State ${3}\n\\EndProcedure", "Procedure"],
  ["\\Call", "\\Call{${1:Name}}{${2:args}}", "Call"],
  ["\\Comment", "\\Comment{${1:comment}}", "Comment"],
]);

const codeCmds = g({ type: "function" }, [
  ["\\lstset", "\\lstset{${1:basicstyle=\\ttfamily\\small, breaklines=true}}", "listings options", "listings"],
  ["\\lstinputlisting", "\\lstinputlisting[language=${1:Python}]{${2:code.py}}", "Listing from file", "listings"],
  ["\\inputminted", "\\inputminted{${1:python}}{${2:code.py}}", "minted from file", "minted"],
  ["\\setminted", "\\setminted{${1:fontsize=\\small}}", "minted options", "minted"],
]);
for (const c of codeCmds) if (c.info) { c.pkg = c.info; delete c.info; }

const fancy = g({ type: "function", pkg: "fancyhdr" }, [
  ["\\fancyhf", "\\fancyhf{${}}", "Clear header/footer"],
  ["\\fancyhead", "\\fancyhead[${1:R}]{${2:text}}", "Header"],
  ["\\fancyfoot", "\\fancyfoot[${1:C}]{${2:\\thepage}}", "Footer"],
  ["\\lhead", "\\lhead{${1:text}}", "Left header"],
  ["\\chead", "\\chead{${1:text}}", "Center header"],
  ["\\rhead", "\\rhead{${1:text}}", "Right header"],
  ["\\lfoot", "\\lfoot{${1:text}}", "Left footer"],
  ["\\cfoot", "\\cfoot{${1:text}}", "Center footer"],
  ["\\rfoot", "\\rfoot{${1:text}}", "Right footer"],
  ["\\thepage", "", "Current page number"],
]);
fancy[fancy.length - 1].pkg = undefined;
delete fancy[fancy.length - 1].pkg;

const textSymbols = g({ type: "constant" }, [
  ["\\ldots", "", ""],
  ["\\textbackslash", "", "\\"],
  ["\\textasciitilde", "", "~"],
  ["\\textasciicircum", "", "^"],
  ["\\textbar", "", "|"],
  ["\\textless", "", "<"],
  ["\\textgreater", "", ">"],
  ["\\textendash", "", "–"],
  ["\\textemdash", "", "—"],
  ["\\textbullet", "", "•"],
  ["\\textperiodcentered", "", "·"],
  ["\\textdegree", "", "°", "textcomp"],
  ["\\textregistered", "", "®"],
  ["\\texttrademark", "", "™"],
  ["\\copyright", "", "©"],
  ["\\S", "", "§"],
  ["\\P", "", "¶"],
  ["\\dag", "", "†"],
  ["\\ddag", "", "‡"],
  ["\\pounds", "", "£"],
  ["\\euro", "", "€", "eurosym"],
  ["\\textmu", "", "µ"],
  ["\\textquotesingle", "", "'"],
  ["\\guillemotleft", "", "«"],
  ["\\guillemotright", "", "»"],
  ["\\slash", "", "/ (breakable)"],
  ["\\textvisiblespace", "", "␣"],
]).filter((c) => c.label !== "\\ldots");
for (const c of textSymbols) if (c.info) { c.pkg = c.info; delete c.info; }

const misc = g({ type: "function" }, [
  ["\\newtcolorbox", "\\newtcolorbox{${1:mybox}}{${2:colback=blue!5, colframe=blue!50!black}}", "Define tcolorbox", "tcolorbox"],
  ["\\tcbuselibrary", "\\tcbuselibrary{${1:theorems,skins,breakable}}", "tcolorbox libraries", "tcolorbox"],
  ["\\newtcbtheorem", "\\newtcbtheorem[${1:number within=section}]{${2:theo}}{${3:Theorem}}{${4:colback=blue!5}}{${5:th}}", "tcolorbox theorem", "tcolorbox"],
  ["\\newacronym", "\\newacronym{${1:key}}{${2:SHORT}}{${3:long form}}", "Define acronym", "glossaries"],
  ["\\gls", "\\gls{${1:key}}", "Glossary entry", "glossaries"],
  ["\\acrshort", "\\acrshort{${1:key}}", "Short acronym", "glossaries"],
  ["\\acrlong", "\\acrlong{${1:key}}", "Long acronym", "glossaries"],
  ["\\printglossaries", "", "Print glossaries", "glossaries"],
  ["\\ac", "\\ac{${1:key}}", "Acronym", "acronym"],
  ["\\makeindex", "", "Prepare index", "makeidx"],
  ["\\index", "\\index{${1:term}}", "Index entry", "makeidx"],
  ["\\printindex", "", "Print index", "makeidx"],
  ["\\setmainfont", "\\setmainfont{${1:TeX Gyre Termes}}", "Main font (XeLaTeX/LuaLaTeX)", "fontspec"],
  ["\\setsansfont", "\\setsansfont{${1:TeX Gyre Heros}}", "Sans font", "fontspec"],
  ["\\setmonofont", "\\setmonofont{${1:Latin Modern Mono}}", "Mono font", "fontspec"],
  ["\\setCJKmainfont", "\\setCJKmainfont{${1:FandolSong-Regular}}", "CJK main font", "xeCJK"],
  ["\\titleformat", "\\titleformat{\\${1:section}}{${2:\\large\\bfseries}}{${3:\\thesection}}{${4:1em}}{${5}}", "Section format", "titlesec"],
  ["\\titlespacing", "\\titlespacing*{\\${1:section}}{${2:0pt}}{${3:12pt}}{${4:6pt}}", "Section spacing", "titlesec"],
  ["\\newfloat", "\\newfloat{${1:program}}{${2:tbp}}{${3:lop}}", "New float type", "float"],
  ["\\mdfsetup", "\\mdfsetup{${1:linewidth=1pt}}", "mdframed options", "mdframed"],
  ["\\epigraph", "\\epigraph{${1:quote}}{${2:author}}", "Epigraph", "epigraph"],
  ["\\pdfbookmark", "\\pdfbookmark[${1:1}]{${2:text}}{${3:name}}", "PDF bookmark", "hyperref"],
  ["\\markboth", "\\markboth{${1:left}}{${2:right}}", "Running heads"],
  ["\\markright", "\\markright{${1:right}}", "Right running head"],
  ["\\verbatiminput", "\\verbatiminput{${1:file}}", "Verbatim file", "verbatim"],
  ["\\tikzexternalize", "\\tikzexternalize", "Externalize TikZ", "tikz"],
  ["\\SetKwInOut", "\\SetKwInOut{${1:Input}}{${2:Input}}", "algorithm2e keyword", "algorithm2e"],
  ["\\KwData", "\\KwData{${1:data}}", "algorithm2e data", "algorithm2e"],
  ["\\KwResult", "\\KwResult{${1:result}}", "algorithm2e result", "algorithm2e"],
  ["\\includepdf", "\\includepdf[pages=${1:-}]{${2:file.pdf}}", "Include PDF pages", "pdfpages"],
  ["\\DTMdate", "\\DTMdate{${1:2026-01-01}}", "Formatted date", "datetime2"],
  ["\\sectionmark", "\\sectionmark{${1:text}}", "Section mark"],
]);
for (const c of misc) if (c.info) { c.pkg = c.info; delete c.info; }

export const latexCommands: CmdCompletion[] = [
  ...structure,
  ...sectioning,
  ...textFormat,
  ...sizes,
  ...spacing,
  ...boxes,
  ...lists,
  ...refs,
  ...citations,
  ...notes,
  ...links,
  ...colors,
  ...floats,
  ...mathStructClean,
  ...mathFonts,
  ...accents,
  ...mathFuncs,
  ...greek,
  ...relations,
  ...arrows,
  ...binops,
  ...bigops,
  ...delimiters,
  ...mathMisc,
  ...mathSpacing,
  ...amsthm,
  ...siunitx,
  ...physicsClean,
  ...tikz,
  ...beamer,
  ...algo,
  ...codeCmds,
  ...fancy,
  ...textSymbols,
  ...misc,
];

// ---------------------------------------------------------------------------
// Environments
// ---------------------------------------------------------------------------
export const latexEnvironments: EnvCompletion[] = [
  // document & text
  { name: "document", detail: "Document body", body: "${}" },
  { name: "abstract", detail: "Abstract", body: "${1:Summary of the work.}" },
  { name: "center", detail: "Centered block" },
  { name: "flushleft", detail: "Left-aligned block" },
  { name: "flushright", detail: "Right-aligned block" },
  { name: "quote", detail: "Short quotation" },
  { name: "quotation", detail: "Long quotation" },
  { name: "verse", detail: "Poetry" },
  { name: "verbatim", detail: "Verbatim text" },
  { name: "verbatim*", detail: "Verbatim text (visible spaces)" },
  { name: "comment", detail: "Commented-out block", pkg: "comment" },
  { name: "minipage", args: "{${1:0.48\\linewidth}}", detail: "Mini page" },
  { name: "multicols", args: "{${1:2}}", detail: "Multiple columns", pkg: "multicols" },
  { name: "titlepage", detail: "Title page" },
  { name: "appendices", detail: "Appendices", pkg: "appendix" },
  { name: "thebibliography", args: "{${1:99}}", body: "\\bibitem{${2:key}} ${3:Author, Title, Year.}", detail: "Manual bibliography" },
  { name: "landscape", detail: "Landscape pages", pkg: "pdflscape" },
  { name: "spacing", args: "{${1:1.5}}", detail: "Line spacing", pkg: "setspace" },
  { name: "tcolorbox", args: "[colback=${1:blue!5}, colframe=${2:blue!50!black}, title=${3:Title}]", detail: "Colored box", pkg: "tcolorbox" },
  { name: "mdframed", detail: "Framed block", pkg: "mdframed" },
  { name: "framed", detail: "Framed block", pkg: "framed" },
  // lists
  { name: "itemize", body: "\\item ${}", detail: "Bulleted list" },
  { name: "enumerate", body: "\\item ${}", detail: "Numbered list" },
  { name: "description", body: "\\item[${1:Term}] ${2:Description}", detail: "Description list" },
  { name: "compactitem", body: "\\item ${}", detail: "Compact list", pkg: "paralist" },
  // floats
  {
    name: "figure", args: "[${1:htbp}]", detail: "Figure float",
    body: "\\centering\n\\includegraphics[width=0.8\\linewidth]{${2:example-image}}\n\\caption{${3:Caption}}\n\\label{fig:${4:label}}",
  },
  {
    name: "figure*", args: "[${1:t}]", detail: "Full-width figure (two-column)",
    body: "\\centering\n\\includegraphics[width=0.9\\textwidth]{${2:example-image}}\n\\caption{${3:Caption}}\n\\label{fig:${4:label}}",
  },
  {
    name: "table", args: "[${1:htbp}]", detail: "Table float (booktabs)",
    body: "\\centering\n\\caption{${2:Caption}}\n\\label{tab:${3:label}}\n\\begin{tabular}{${4:lcc}}\n\t\\toprule\n\t${5:Name} & ${6:A} & ${7:B} \\\\\n\t\\midrule\n\t${8:Row} & 1 & 2 \\\\\n\t\\bottomrule\n\\end{tabular}",
  },
  {
    name: "table*", args: "[${1:t}]", detail: "Full-width table (two-column)",
    body: "\\centering\n\\caption{${2:Caption}}\n\\label{tab:${3:label}}\n\\begin{tabular}{${4:lccc}}\n\t\\toprule\n\t${5:Name} & A & B & C \\\\\n\t\\midrule\n\t${6:Row} & 1 & 2 & 3 \\\\\n\t\\bottomrule\n\\end{tabular}",
  },
  {
    name: "subfigure", args: "[${1:b}]{${2:0.48\\linewidth}}", detail: "Subfigure", pkg: "subcaption",
    body: "\\centering\n\\includegraphics[width=\\linewidth]{${3:example-image-a}}\n\\caption{${4:Caption}}\n\\label{fig:${5:label}}",
  },
  {
    name: "subtable", args: "[${1:b}]{${2:0.48\\linewidth}}", detail: "Subtable", pkg: "subcaption",
    body: "\\centering\n\\begin{tabular}{${3:lc}}\n\t\\toprule\n\tA & B \\\\\n\t\\midrule\n\t1 & 2 \\\\\n\t\\bottomrule\n\\end{tabular}\n\\caption{${4:Caption}}",
  },
  { name: "wrapfigure", args: "{${1:r}}{${2:0.4\\linewidth}}", detail: "Text-wrapped figure", pkg: "wrapfig", body: "\\centering\n\\includegraphics[width=\\linewidth]{${3:example-image}}\n\\caption{${4:Caption}}" },
  // tables
  { name: "tabular", args: "{${1:lcr}}", body: "${2:a} & ${3:b} & ${4:c} \\\\", detail: "Table" },
  { name: "tabular*", args: "{${1:\\linewidth}}{@{\\extracolsep{\\fill}}${2:lcr}}", body: "${3}", detail: "Table with fixed width" },
  { name: "tabularx", args: "{${1:\\linewidth}}{${2:lX}}", body: "\\toprule\n${3:Key} & ${4:Description} \\\\\n\\midrule\n${5} \\\\\n\\bottomrule", detail: "Table with X columns", pkg: "tabularx" },
  { name: "tabulary", args: "{${1:\\linewidth}}{${2:LC}}", detail: "Table with balanced columns", pkg: "tabulary" },
  {
    name: "longtable", args: "{${1:lll}}", detail: "Multi-page table", pkg: "longtable",
    body: "\\caption{${2:Caption}}\\label{tab:${3:label}} \\\\\n\\toprule\nA & B & C \\\\\n\\midrule\n\\endfirsthead\n\\toprule\nA & B & C \\\\\n\\midrule\n\\endhead\n\\bottomrule\n\\endfoot\n${4:1 & 2 & 3} \\\\",
  },
  { name: "array", args: "{${1:cc}}", body: "${2:a} & ${3:b} \\\\", detail: "Math array" },
  // math
  { name: "equation", body: "${1:E = mc^2}\n\\label{eq:${2:label}}", detail: "Numbered equation" },
  { name: "equation*", body: "${}", detail: "Unnumbered equation", pkg: "amsmath" },
  { name: "align", body: "${1:a} &= ${2:b} \\label{eq:${3:label}} \\\\\n${4:c} &= ${5:d}", detail: "Aligned equations", pkg: "amsmath" },
  { name: "align*", body: "${1:a} &= ${2:b} \\\\\n${3:c} &= ${4:d}", detail: "Aligned equations (unnumbered)", pkg: "amsmath" },
  { name: "alignat", args: "{${1:2}}", body: "${}", detail: "Aligned at multiple points", pkg: "amsmath" },
  { name: "gather", body: "${1:a = b} \\\\\n${2:c = d}", detail: "Centered equations", pkg: "amsmath" },
  { name: "gather*", body: "${}", detail: "Centered equations (unnumbered)", pkg: "amsmath" },
  { name: "multline", body: "${1:a + b} \\\\\n${2:+ c}", detail: "Multi-line equation", pkg: "amsmath" },
  { name: "multline*", body: "${}", detail: "Multi-line equation (unnumbered)", pkg: "amsmath" },
  { name: "flalign", body: "${}", detail: "Full-width aligned", pkg: "amsmath" },
  { name: "split", body: "${1:a} &= ${2:b} \\\\\n&= ${3:c}", detail: "Split equation (inside equation)", pkg: "amsmath" },
  { name: "aligned", body: "${1:a} &= ${2:b} \\\\\n${3:c} &= ${4:d}", detail: "Aligned block (inside math)", pkg: "amsmath" },
  { name: "gathered", body: "${}", detail: "Gathered block (inside math)", pkg: "amsmath" },
  { name: "cases", body: "${1:1} & \\text{if } ${2:x > 0}, \\\\\n${3:0} & \\text{otherwise}.", detail: "Piecewise cases", pkg: "amsmath" },
  { name: "dcases", body: "${}", detail: "Display-style cases", pkg: "mathtools" },
  { name: "matrix", body: "${1:a} & ${2:b} \\\\\n${3:c} & ${4:d}", detail: "Matrix (no delimiters)", pkg: "amsmath" },
  { name: "pmatrix", body: "${1:a} & ${2:b} \\\\\n${3:c} & ${4:d}", detail: "Matrix ( )", pkg: "amsmath" },
  { name: "bmatrix", body: "${1:a} & ${2:b} \\\\\n${3:c} & ${4:d}", detail: "Matrix [ ]", pkg: "amsmath" },
  { name: "Bmatrix", body: "${1:a} & ${2:b} \\\\\n${3:c} & ${4:d}", detail: "Matrix with braces", pkg: "amsmath" },
  { name: "vmatrix", body: "${1:a} & ${2:b} \\\\\n${3:c} & ${4:d}", detail: "Determinant | |", pkg: "amsmath" },
  { name: "Vmatrix", body: "${1:a} & ${2:b} \\\\\n${3:c} & ${4:d}", detail: "Matrix ‖ ‖", pkg: "amsmath" },
  { name: "smallmatrix", body: "${1:a} & ${2:b} \\\\ ${3:c} & ${4:d}", detail: "Inline matrix", pkg: "amsmath" },
  { name: "subequations", body: "\\begin{align}\n\t${}\n\\end{align}", detail: "Sub-numbered equations", pkg: "amsmath" },
  { name: "math", detail: "Inline math" },
  { name: "displaymath", detail: "Display math" },
  // theorems
  { name: "theorem", args: "[${1:Name}]", body: "\\label{thm:${2:label}}\n${3:Statement.}", detail: "Theorem (amsthm)" },
  { name: "lemma", body: "\\label{lem:${1:label}}\n${2:Statement.}", detail: "Lemma (amsthm)" },
  { name: "proposition", body: "${}", detail: "Proposition (amsthm)" },
  { name: "corollary", body: "${}", detail: "Corollary (amsthm)" },
  { name: "definition", body: "\\label{def:${1:label}}\n${2:Definition.}", detail: "Definition (amsthm)" },
  { name: "example", body: "${}", detail: "Example (amsthm)" },
  { name: "remark", body: "${}", detail: "Remark (amsthm)" },
  { name: "proof", body: "${}", detail: "Proof", pkg: "amsthm" },
  // code
  { name: "lstlisting", args: "[language=${1:Python}, caption={${2:Caption}}]", body: "${}", detail: "Code listing", pkg: "listings" },
  { name: "minted", args: "{${1:python}}", body: "${}", detail: "Highlighted code (needs shell-escape)", pkg: "minted" },
  { name: "algorithm", args: "[${1:htbp}]", body: "\\caption{${2:Algorithm}}\n\\label{alg:${3:label}}\n\\begin{algorithmic}[1]\n\t\\Require ${4:input}\n\t\\State ${5}\n\t\\State \\Return ${6:result}\n\\end{algorithmic}", detail: "Algorithm float", pkg: "algorithm" },
  { name: "algorithmic", args: "[${1:1}]", body: "\\State ${}", detail: "Algorithm steps", pkg: "algpseudocode" },
  { name: "algorithm2e", args: "[${1:H}]", body: "\\caption{${2:Algorithm}}\n${}", detail: "Algorithm (algorithm2e)", pkg: "algorithm2e" },
  // tikz
  { name: "tikzpicture", args: "[${1:scale=1}]", body: "\\draw[->] (0,0) -- (${2:2,1});\n${}", detail: "TikZ picture", pkg: "tikz" },
  { name: "scope", args: "[shift={(${1:1,0})}]", body: "${}", detail: "TikZ scope", pkg: "tikz" },
  {
    name: "axis", args: "[\n\txlabel={${1:$x$}},\n\tylabel={${2:$y$}},\n\tgrid=major,\n]", detail: "pgfplots axis", pkg: "pgfplots",
    body: "\\addplot[${3:blue, thick}, domain=${4:0:4}] {${5:x^2}};\n\\addlegendentry{${6:$x^2$}}",
  },
  { name: "semilogyaxis", args: "[${1:xlabel=$x$, ylabel=$y$}]", body: "\\addplot {${2:exp(x)}};", detail: "Semi-log axis", pkg: "pgfplots" },
  { name: "loglogaxis", args: "[${1:xlabel=$x$, ylabel=$y$}]", body: "\\addplot {${2:x^2}};", detail: "Log-log axis", pkg: "pgfplots" },
  { name: "groupplot", args: "[group style={group size=${1:2 by 1}}]", body: "\\nextgroupplot\n\\addplot {${2:x}};", detail: "Group of plots", pkg: "pgfplots" },
  // beamer
  { name: "frame", args: "{${1:Title}}", body: "${2:Content}", detail: "Beamer slide", pkg: "beamer" },
  { name: "block", args: "{${1:Title}}", body: "${}", detail: "Beamer block", pkg: "beamer" },
  { name: "alertblock", args: "{${1:Title}}", body: "${}", detail: "Beamer alert block", pkg: "beamer" },
  { name: "exampleblock", args: "{${1:Title}}", body: "${}", detail: "Beamer example block", pkg: "beamer" },
  {
    name: "columns", args: "[${1:T}]", detail: "Beamer columns", pkg: "beamer",
    body: "\\begin{column}{0.5\\textwidth}\n\t${2:Left}\n\\end{column}\n\\begin{column}{0.5\\textwidth}\n\t${3:Right}\n\\end{column}",
  },
  { name: "column", args: "{${1:0.5\\textwidth}}", body: "${}", detail: "Beamer column", pkg: "beamer" },
  { name: "overprint", body: "\\onslide<1>\n${}", detail: "Overlay area", pkg: "beamer" },
  // poster / misc
  { name: "letter", args: "{${1:Recipient\\\\Address}}", body: "\\opening{${2:Dear Sir or Madam,}}\n\n${3}\n\n\\closing{${4:Yours faithfully,}}", detail: "Letter (letter class)" },
  { name: "filecontents", args: "[${1:overwrite}]{${2:refs.bib}}", body: "${}", detail: "Write an auxiliary file" },
  { name: "refsection", body: "${}", detail: "biblatex reference section", pkg: "biblatex" },
  { name: "CJK", args: "{UTF8}{${1:gbsn}}", body: "${}", detail: "CJK text (CJK package)", pkg: "CJK" },
  { name: "adjustbox", args: "{${1:max width=\\linewidth}}", body: "${}", detail: "Adjusted box", pkg: "adjustbox" },
  { name: "sidewaystable", body: "\\centering\n${}", detail: "Rotated table", pkg: "rotating" },
  { name: "sidewaysfigure", body: "\\centering\n${}", detail: "Rotated figure", pkg: "rotating" },
];

// ---------------------------------------------------------------------------
// Packages (for \usepackage{…})
// ---------------------------------------------------------------------------
const PKGS: [string, string][] = [
  ["amsmath", "AMS mathematical facilities"], ["amssymb", "AMS symbol fonts"], ["amsthm", "Theorem environments"],
  ["amsfonts", "AMS fonts"], ["mathtools", "Extensions and fixes for amsmath"], ["mathrsfs", "Script math letters (\\mathscr)"],
  ["bm", "Bold math symbols"], ["physics", "Physics notation macros"], ["siunitx", "SI units and numbers"],
  ["cancel", "Cancel terms in math"], ["esint", "Extended integral signs"], ["stmaryrd", "St Mary Road symbols"],
  ["wasysym", "Waldi symbol font"], ["mathdots", "Better dots in math"], ["nicefrac", "Nice inline fractions"],
  ["xfrac", "Split-level fractions"], ["breqn", "Automatic equation breaking"], ["empheq", "Emphasized equations"],
  ["unicode-math", "Unicode math fonts (XeLaTeX/LuaLaTeX)"], ["dsfont", "Double-stroke font"], ["bbm", "Blackboard bold variants"],
  ["upgreek", "Upright Greek letters"], ["braket", "Dirac bra-ket notation"], ["tensor", "Tensor indices"],
  ["mhchem", "Chemical formulae"], ["chemfig", "Chemical structure diagrams"], ["chemformula", "Chemical formulae"],
  ["graphicx", "Include graphics"], ["xcolor", "Colors"], ["color", "Basic colors"], ["tikz", "Create graphics (PGF/TikZ)"],
  ["pgfplots", "Plots in TikZ"], ["pgfplotstable", "Tables from data files"], ["pgf", "Portable graphics format"],
  ["tikz-cd", "Commutative diagrams"], ["circuitikz", "Electrical circuits"], ["forest", "Trees"],
  ["tikz-3dplot", "3D TikZ coordinates"], ["pgfgantt", "Gantt charts"], ["smartdiagram", "Smart diagrams"],
  ["tikzpeople", "People shapes for TikZ"], ["tikzmark", "Marks for TikZ"], ["mwe", "Example images and text"],
  ["svg", "Include SVG (needs Inkscape)"], ["epstopdf", "Convert EPS to PDF"], ["pdfpages", "Include PDF pages"],
  ["overpic", "Draw over images"], ["wrapfig", "Text-wrapped figures"], ["subcaption", "Subfigures and subtables"],
  ["subfig", "Subfigures (older)"], ["caption", "Customize captions"], ["float", "Float placement [H]"],
  ["placeins", "\\FloatBarrier"], ["afterpage", "Execute after page break"], ["rotating", "Rotated floats"],
  ["pdflscape", "Landscape pages"], ["lscape", "Landscape pages"], ["adjustbox", "Adjust boxes"],
  ["booktabs", "Publication-quality tables"], ["tabularx", "Tables with flexible columns"], ["tabulary", "Balanced column widths"],
  ["longtable", "Multi-page tables"], ["multirow", "Cells spanning rows"], ["array", "Extended tabular columns"],
  ["colortbl", "Colored table cells"], ["makecell", "Multiline table cells"], ["hhline", "Better table rules"],
  ["threeparttable", "Tables with notes"], ["dcolumn", "Decimal-aligned columns"], ["tabu", "Flexible tables (deprecated)"],
  ["tabularray", "Modern tables"], ["ltablex", "longtable + tabularx"], ["xltabular", "Multi-page tabularx"],
  ["diagbox", "Diagonal table cells"], ["csvsimple", "CSV files to tables"], ["datatool", "Databases"],
  ["hyperref", "Hyperlinks and PDF metadata"], ["url", "Typeset URLs"], ["cleveref", "Intelligent cross-references"],
  ["varioref", "Page-aware references"], ["nameref", "References by name"], ["bookmark", "PDF bookmarks"],
  ["xr", "Cross-document references"], ["zref", "Extended references"],
  ["biblatex", "Bibliographies (biber)"], ["natbib", "Author-year citations"], ["cite", "Compressed numeric citations"],
  ["apacite", "APA citations"], ["chicago", "Chicago style"], ["harvard", "Harvard citations"], ["jurabib", "Legal citations"],
  ["bibentry", "Full citations in text"], ["multibib", "Multiple bibliographies"], ["chapterbib", "Per-chapter bibliographies"],
  ["csquotes", "Context-sensitive quotes"], ["babel", "Multilingual support"], ["polyglossia", "Multilingual (XeLaTeX/LuaLaTeX)"],
  ["inputenc", "Input encoding"], ["fontenc", "Font encoding"], ["fontspec", "System fonts (XeLaTeX/LuaLaTeX)"],
  ["lmodern", "Latin Modern fonts"], ["times", "Times font (obsolete)"], ["mathptmx", "Times with math"],
  ["newtxtext", "Times-like text font"], ["newtxmath", "Times-like math font"], ["newpxtext", "Palatino-like text"],
  ["newpxmath", "Palatino-like math"], ["mathpazo", "Palatino math"], ["helvet", "Helvetica"], ["courier", "Courier"],
  ["libertine", "Linux Libertine fonts"], ["libertinus", "Libertinus fonts"], ["sourcesanspro", "Source Sans Pro"],
  ["sourceserifpro", "Source Serif Pro"], ["sourcecodepro", "Source Code Pro"], ["inconsolata", "Inconsolata mono"],
  ["beramono", "Bera Mono"], ["charter", "Charter font"], ["XCharter", "Extended Charter"], ["fourier", "Fourier-GUTenberg"],
  ["kpfonts", "Kp-Fonts"], ["tgtermes", "TeX Gyre Termes"], ["tgpagella", "TeX Gyre Pagella"], ["tgheros", "TeX Gyre Heros"],
  ["fira", "Fira fonts"], ["roboto", "Roboto fonts"], ["opensans", "Open Sans"], ["noto", "Noto fonts"],
  ["stix2", "STIX Two fonts"], ["microtype", "Micro-typography"], ["textcomp", "Text companion symbols"],
  ["fontawesome5", "Font Awesome 5 icons"], ["fontawesome", "Font Awesome icons"], ["academicons", "Academic icons"],
  ["marvosym", "Martin Vogel's symbols"], ["pifont", "Dingbats"], ["bbding", "Dingbat symbols"], ["eurosym", "Euro symbol"],
  ["gensymb", "Generic symbols (\\degree)"], ["ctex", "Chinese typesetting"], ["xeCJK", "CJK for XeLaTeX"],
  ["CJKutf8", "CJK for pdfLaTeX"], ["luatexja", "Japanese for LuaLaTeX"], ["kotex", "Korean"], ["arabxetex", "Arabic"],
  ["geometry", "Page layout"], ["fancyhdr", "Headers and footers"], ["titlesec", "Section titles"], ["titletoc", "ToC formatting"],
  ["tocloft", "List formatting"], ["tocbibind", "Add lists to ToC"], ["setspace", "Line spacing"], ["parskip", "Paragraph spacing"],
  ["indentfirst", "Indent first paragraph"], ["enumitem", "Customize lists"], ["paralist", "Compact lists"],
  ["multicol", "Multiple columns"], ["changepage", "Change page layout"], ["layout", "Display layout"],
  ["typearea", "KOMA page layout"], ["scrlayer-scrpage", "KOMA headers/footers"], ["emptypage", "Empty blank pages"],
  ["lastpage", "Reference last page"], ["pageslts", "Page labels"], ["background", "Page backgrounds"],
  ["eso-pic", "Picture on every page"], ["draftwatermark", "Watermarks"], ["xwatermark", "Watermarks"],
  ["footmisc", "Footnote styles"], ["footnote", "Footnotes in tables"], ["endnotes", "Endnotes"], ["sidenotes", "Side notes"],
  ["marginnote", "Margin notes"], ["todonotes", "Todo notes"], ["fixme", "Fixme notes"], ["changes", "Track changes"],
  ["soul", "Highlight and letterspacing"], ["ulem", "Underlines and strikeout"], ["xspace", "Smart space after macros"],
  ["xparse", "Document commands (now in kernel)"], ["etoolbox", "Programming tools"], ["ifthen", "Conditionals"],
  ["xifthen", "Extended conditionals"], ["ifpdf", "Detect pdfTeX"], ["iftex", "Detect engine"], ["calc", "Arithmetic in lengths"],
  ["xstring", "String manipulation"], ["pgfkeys", "Key-value"], ["keyval", "Key-value"], ["kvoptions", "Key-value options"],
  ["expl3", "LaTeX3 programming"], ["listings", "Source code listings"], ["minted", "Highlighted code (Pygments)"],
  ["fancyvrb", "Fancy verbatim"], ["verbatim", "Improved verbatim"], ["moreverb", "Verbatim extensions"],
  ["algorithm", "Algorithm float"], ["algorithmicx", "Algorithm typesetting"], ["algpseudocode", "Pseudocode layout"],
  ["algorithm2e", "Algorithms"], ["algorithms", "Algorithms (older)"], ["tcolorbox", "Colored boxes"],
  ["mdframed", "Framed environments"], ["framed", "Framed text"], ["fancybox", "Fancy boxes"], ["shadow", "Shadow boxes"],
  ["thmtools", "Theorem tools"], ["ntheorem", "Theorems"], ["glossaries", "Glossaries and acronyms"],
  ["glossaries-extra", "Glossaries extensions"], ["acronym", "Acronyms"], ["nomencl", "Nomenclature"],
  ["makeidx", "Index"], ["imakeidx", "Index with automatic run"], ["index", "Multiple indexes"],
  ["appendix", "Appendix tools"], ["titling", "Title control"], ["authblk", "Author affiliations"],
  ["abstract", "Abstract formatting"], ["epigraph", "Epigraphs"], ["lettrine", "Drop caps"], ["quoting", "Quotations"],
  ["blindtext", "Dummy text"], ["lipsum", "Lorem ipsum"], ["kantlipsum", "Dummy text (Kant)"], ["comment", "Comment blocks"],
  ["standalone", "Standalone subfiles"], ["subfiles", "Compile subfiles"], ["import", "Relative imports"],
  ["docmute", "Input full documents"], ["currfile", "Current file name"], ["filecontents", "Write files"],
  ["datetime2", "Dates and times"], ["datetime", "Dates"], ["isodate", "ISO dates"], ["advdate", "Date arithmetic"],
  ["fmtcount", "Formatted counters"], ["numprint", "Number formatting"], ["units", "Units"], ["SIunits", "SI units (obsolete)"],
  ["fp", "Fixed point arithmetic"], ["xfp", "Floating point"], ["pgfmath", "PGF math"],
  ["beamerposter", "Posters with beamer"], ["tikzposter", "Posters with TikZ"], ["a0poster", "A0 posters"],
  ["moderncv", "Modern CV"], ["europecv", "Europass CV"], ["currvita", "CVs"], ["etaremune", "Reversed enumerate"],
  ["beamerthemesplit", "Beamer split theme"], ["pgfpages", "Multiple pages per sheet"], ["animate", "PDF animations"],
  ["media9", "Multimedia in PDF"], ["qrcode", "QR codes"], ["pst-barcode", "Barcodes"], ["ean13isbn", "ISBN barcodes"],
  ["dirtree", "Directory trees"], ["menukeys", "Menu and key sequences"], ["keystroke", "Keyboard keys"],
  ["exam", "Exam questions (class)"], ["exsheets", "Exercise sheets"], ["answers", "Answers to exercises"],
  ["probsoln", "Problems and solutions"], ["tasks", "Horizontal lists"], ["xsim", "Exercises"],
  ["gb4e", "Linguistic examples"], ["linguex", "Linguistic examples"], ["tipa", "IPA phonetics"], ["qtree", "Syntax trees"],
  ["tikz-qtree", "Trees with TikZ"], ["musixtex", "Music notation"], ["chessboard", "Chess boards"], ["skak", "Chess notation"],
  ["karnaugh-map", "Karnaugh maps"], ["tikz-timing", "Timing diagrams"], ["bytefield", "Register diagrams"],
  ["pgf-umlsd", "UML sequence diagrams"], ["tikz-uml", "UML diagrams"], ["tikz-feynman", "Feynman diagrams"],
  ["feynmp", "Feynman diagrams (MetaPost)"], ["steinmetz", "Phasor notation"], ["siunitx-v2", "(compat) siunitx v2"],
  ["accsupp", "Accessibility support"], ["pdfcomment", "PDF annotations"], ["attachfile", "Attach files to PDF"],
  ["embedfile", "Embed files in PDF"], ["pdfx", "PDF/A and PDF/X"], ["hyperxmp", "XMP metadata"],
  ["refcount", "Counters from references"], ["totcount", "Total counter values"], ["chngcntr", "Change counter numbering"],
  ["perpage", "Reset counters per page"], ["needspace", "Reserve vertical space"], ["nowidow", "Avoid widows/orphans"],
  ["ragged2e", "Better ragged text"], ["hyphenat", "Hyphenation control"], ["seqsplit", "Split long strings"],
  ["spverbatim", "Verbatim with line breaks"], ["upquote", "Straight quotes in verbatim"], ["xurl", "Break URLs anywhere"],
  ["fontsize", "Arbitrary font sizes"], ["anyfontsize", "Any font size"], ["relsize", "Relative font sizes"],
  ["scrextend", "KOMA features for other classes"], ["memoir", "(class features)"], ["fncychap", "Fancy chapter headings"],
  ["quotchap", "Chapter quotes"], ["minitoc", "Mini ToCs"], ["etoc", "Custom ToCs"], ["shorttoc", "Short ToC"],
  ["multitoc", "Multi-column ToC"], ["blkarray", "Block arrays"], ["nicematrix", "Enhanced matrices"],
  ["delarray", "Delimiters in arrays"], ["systeme", "Systems of equations"], ["spalign", "Spaced alignments"],
  ["polynom", "Polynomial division"], ["xlop", "Arithmetic operations"], ["tkz-euclide", "Euclidean geometry"],
  ["tkz-graph", "Graph drawing"], ["pst-plot", "PSTricks plots"], ["pstricks", "PostScript graphics"],
  ["asymptote", "Asymptote graphics"], ["gnuplottex", "gnuplot in LaTeX"], ["luacode", "Lua code in LuaLaTeX"],
  ["pythontex", "Python code in LaTeX"], ["sagetex", "Sage in LaTeX"], ["knitr", "(R) knitr support"],
  ["silence", "Filter warnings"], ["scrhack", "KOMA compatibility fixes"], ["fixltx2e", "Kernel fixes (obsolete)"],
  ["lineno", "Line numbers"], ["vruler", "Vertical rulers"], ["showframe", "Show page frame"], ["showkeys", "Show labels"],
  ["refcheck", "Check references"], ["syntonly", "Syntax check only"], ["tracefnt", "Trace fonts"],
  ["acmart", "(ACM class) acmart"], ["IEEEtrantools", "IEEE tools"], ["spconf", "Signal processing conf."],
  ["jmlr", "JMLR style"], ["neurips", "NeurIPS style (external)"], ["icml", "ICML style (external)"],
  ["apa7", "APA 7th edition"], ["biblatex-apa", "APA biblatex style"], ["biblatex-ieee", "IEEE biblatex style"],
  ["biblatex-chicago", "Chicago biblatex style"], ["biblatex-nature", "Nature biblatex style"],
  ["fancyref", "Fancy references"], ["prettyref", "Pretty references"], ["hypcap", "Links to float tops"],
  ["marginfix", "Fix margin notes"], ["savesym", "Rename symbols"], ["accents", "Multiple accents"],
  ["mleftright", "Spacing of \\left/\\right"], ["interval", "Intervals"], ["mathabx", "Additional math symbols"],
  ["MnSymbol", "Mn symbol font"], ["txfonts", "Times math fonts"], ["pxfonts", "Palatino math fonts"],
  ["eucal", "Euler script"], ["euscript", "Euler script"], ["eufrak", "Euler fraktur"], ["yfonts", "Old German fonts"],
  ["cmbright", "CM Bright sans"], ["arev", "Arev sans"], ["ebgaramond", "EB Garamond"], ["garamondx", "Garamond"],
  ["mlmodern", "Bolder Latin Modern"], ["cfr-lm", "Latin Modern extensions"], ["luainputenc", "LuaTeX input enc"],
  ["selnolig", "Ligature suppression"], ["luaotfload", "OpenType in LuaTeX"], ["xltxtra", "XeLaTeX extras"],
  ["xunicode", "Unicode for XeTeX"], ["bidi", "Bidirectional text"], ["hyphsubst", "Hyphenation substitution"],
];
export const packageNames: { name: string; detail: string }[] = PKGS
  .filter(([n]) => n !== "siunitx-v2" && n !== "memoir" && n !== "acmart")
  .map(([name, detail]) => ({ name, detail }));

// ---------------------------------------------------------------------------
// Document classes
// ---------------------------------------------------------------------------
export const documentClasses: { name: string; detail: string }[] = [
  ["article", "Articles, short reports"], ["report", "Longer reports with chapters"], ["book", "Books"],
  ["letter", "Letters"], ["slides", "Simple slides"], ["proc", "Proceedings"], ["minimal", "Minimal (debugging)"],
  ["memoir", "Flexible books and articles"], ["beamer", "Presentations"], ["standalone", "Standalone figures"],
  ["scrartcl", "KOMA-Script article"], ["scrreprt", "KOMA-Script report"], ["scrbook", "KOMA-Script book"],
  ["scrlttr2", "KOMA-Script letter"], ["IEEEtran", "IEEE journals and conferences"], ["acmart", "ACM publications"],
  ["llncs", "Springer LNCS"], ["svjour3", "Springer journals"], ["elsarticle", "Elsevier journals"],
  ["revtex4-2", "APS/AIP journals (REVTeX)"], ["revtex4-1", "APS/AIP journals (REVTeX 4.1)"], ["amsart", "AMS article"],
  ["amsbook", "AMS book"], ["amsproc", "AMS proceedings"], ["tikzposter", "Posters with TikZ"], ["a0poster", "A0 posters"],
  ["moderncv", "Modern CV"], ["ctexart", "Chinese article (ctex)"], ["ctexrep", "Chinese report (ctex)"],
  ["ctexbook", "Chinese book (ctex)"], ["ctexbeamer", "Chinese beamer (ctex)"], ["exam", "Exams and quizzes"],
  ["tufte-handout", "Tufte-style handout"], ["tufte-book", "Tufte-style book"], ["extarticle", "Article with more font sizes"],
  ["extreport", "Report with more font sizes"], ["extbook", "Book with more font sizes"], ["jarticle", "Japanese article"],
  ["ltjsarticle", "Japanese article (LuaTeX-ja)"], ["aastex631", "AAS journals"], ["mnras", "MNRAS journal"],
  ["achemso", "ACS journals"], ["iopart", "IOP journals"], ["sigchi", "Legacy ACM SIGCHI"], ["jss", "Journal of Statistical Software"],
  ["isov2", "ISO standards"], ["cv", "Generic CV"], ["newlfm", "Letters, faxes, memos"], ["powerdot", "Presentations (PSTricks)"],
  ["sciposter", "Scientific posters"], ["baposter", "Posters (external)"], ["apa7", "APA 7th edition manuscripts"],
  ["kaobook", "Kao book (external)"], ["dinbrief", "German letters (DIN)"],
].map(([name, detail]) => ({ name, detail }));
