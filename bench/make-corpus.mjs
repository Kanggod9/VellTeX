// Generates the benchmark corpus in bench/corpus/.
//   node bench/make-corpus.mjs
// Documents:
//   article   – the 'article' template (biblatex + biber, ~3 pages)
//   beamer    – the 'beamer' template
//   thesis60  – a ~60-page QE/thesis-style report: 6 chapters, 18 pgfplots/TikZ figures, ~120 equations,
//               tables, 60 references (BibTeX/natbib), hyperref, cleveref, siunitx, physics, microtype.
//   tikzheavy – 40 pgfplots figures on 20 pages (stress test for the engine)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "..");
const out = path.join(here, "corpus");
fs.rmSync(out, { recursive: true, force: true });
fs.mkdirSync(out, { recursive: true });

function copyDir(src, dst) {
  fs.mkdirSync(dst, { recursive: true });
  for (const e of fs.readdirSync(src, { withFileTypes: true })) {
    if (e.name === "template.json") continue;
    const s = path.join(src, e.name), d = path.join(dst, e.name);
    if (e.isDirectory()) copyDir(s, d); else fs.copyFileSync(s, d);
  }
}
copyDir(path.join(root, "templates", "article"), path.join(out, "article"));
copyDir(path.join(root, "templates", "beamer"), path.join(out, "beamer"));

// Deterministic pseudo-random text.
let seed = 42;
const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
const words = ("system model method result analysis data signal network parameter estimate boundary condition linear operator " +
  "spectrum decay rate stochastic process dynamics energy function equation variable constraint optimal solution " +
  "field sample distribution matrix eigenvalue transform symmetry error bound convergence quadratic approximation " +
  "frequency response interaction strength numerical simulation analytical framework experimental setup measurement " +
  "baseline benchmark dataset periodic structure mode vector space gradient descent effective rate").split(" ");
const sentence = () => {
  const n = 12 + Math.floor(rnd() * 14);
  const w = Array.from({ length: n }, () => words[Math.floor(rnd() * words.length)]);
  w[0] = w[0][0].toUpperCase() + w[0].slice(1);
  return w.join(" ") + ".";
};
const paragraph = (cites) => {
  const s = Array.from({ length: 5 + Math.floor(rnd() * 4) }, sentence);
  if (cites) s.splice(2, 0, `This was studied in detail before~\\cite{ref${1 + Math.floor(rnd() * 60)},ref${1 + Math.floor(rnd() * 60)}}.`);
  return s.join(" ");
};

function figure(id) {
  const k = 1 + (id % 5);
  return `\\begin{figure}[htbp]
  \\centering
  \\begin{tikzpicture}
    \\begin{axis}[width=0.78\\linewidth, height=5.2cm, xlabel={$k a/\\pi$}, ylabel={$\\omega/\\omega_0$}, grid=major, legend pos=north west]
      \\addplot[thick, blue, domain=-1:1, samples=120] {1 + 0.${k}*x^2 + 0.05*sin(deg(${k}*x))};
      \\addplot[thick, red, dashed, domain=-1:1, samples=120] {1.4 - 0.${k}*x^2};
      \\legend{upper band, lower band}
    \\end{axis}
  \\end{tikzpicture}
  \\caption{Response of the model as the parameter varies (configuration ${id}).}
  \\label{fig:disp${id}}
\\end{figure}`;
}

function equations(id) {
  return `\\begin{equation}
  H = \\hbar\\omega_e \\sigma^\\dagger\\sigma + \\sum_{\\mathbf{k}} \\hbar\\omega_{\\mathbf{k}} a^\\dagger_{\\mathbf{k}} a_{\\mathbf{k}} + \\hbar \\sum_{\\mathbf{k}} \\left( g_{\\mathbf{k}} \\sigma^\\dagger a_{\\mathbf{k}} + \\mathrm{h.c.} \\right)
  \\label{eq:h${id}}
\\end{equation}
\\begin{align}
  \\dv{\\rho}{t} &= -\\frac{i}{\\hbar}\\comm{H}{\\rho} + \\gamma_{${id}} \\left( \\sigma\\rho\\sigma^\\dagger - \\frac{1}{2}\\acomm{\\sigma^\\dagger\\sigma}{\\rho} \\right), \\label{eq:me${id}} \\\\
  \\Sigma(\\omega) &= \\sum_{\\mathbf{k}} \\frac{\\abs{g_{\\mathbf{k}}}^2}{\\omega - \\omega_{\\mathbf{k}} + i\\kappa_{\\mathbf{k}}/2} \\approx \\int \\dd[2]{k}\\, \\frac{G^2(\\mathbf{k})}{\\omega - \\omega_c - \\alpha k^2 + i \\beta k^2}. \\label{eq:se${id}}
\\end{align}
Equation~\\eqref{eq:se${id}} shows that the leakage rate vanishes as \\SI{${(id * 0.7).toFixed(1)}}{\\micro\\metre} periods are approached, consistent with Fig.~\\ref{fig:disp${id % 4 === 0 ? id - 1 : id}}.`;
}

function table(id) {
  return `\\begin{table}[htbp]
  \\centering
  \\caption{Parameters used in simulation set ${id}.}
  \\label{tab:p${id}}
  \\begin{tabular}{lSSS}
    \\toprule
    {Quantity} & {Value A} & {Value B} & {Value C} \\\\
    \\midrule
    Period (\\si{\\nano\\metre}) & ${400 + id} & ${420 + id} & ${440 + id} \\\\
    Thickness (\\si{\\nano\\metre}) & 220 & 250 & 300 \\\\
    $Q$ factor & ${1000 * id} & ${1200 * id} & ${900 * id} \\\\
    Decay rate (\\si{\\giga\\hertz}) & 1.25 & 0.87 & 0.33 \\\\
    \\bottomrule
  \\end{tabular}
\\end{table}`;
}

function chapter(n, figs) {
  let s = `\\chapter{Chapter ${n}: ${["Introduction", "Background", "Model", "Results", "Discussion", "Outlook"][n - 1]}}\n\\label{ch:${n}}\n\n`;
  for (let sec = 1; sec <= 4; sec++) {
    s += `\\section{Section ${n}.${sec}}\n\\label{sec:${n}-${sec}}\n\n`;
    for (let p = 0; p < 4; p++) s += paragraph(p % 2 === 0) + "\n\n";
    const id = (n - 1) * 4 + sec;
    s += equations(id) + "\n\n";
    if (figs.includes(id)) s += figure(id) + "\n\n";
    if (sec === 2) s += table(id) + "\n\n";
    s += paragraph(true) + ` As shown in Section~\\ref{sec:${n}-${sec}} and Table~\\ref{tab:p${(n - 1) * 4 + 2}}.\n\n`;
  }
  return s;
}

// --- thesis60
const th = path.join(out, "thesis60");
fs.mkdirSync(path.join(th, "chapters"), { recursive: true });
const figIds = Array.from({ length: 24 }, (_, i) => i + 1).filter((i) => i % 4 !== 0); // 18 figures
for (let c = 1; c <= 6; c++) fs.writeFileSync(path.join(th, "chapters", `chapter0${c}.tex`), chapter(c, figIds));
fs.writeFileSync(path.join(th, "main.tex"), `\\documentclass[11pt,a4paper,oneside]{report}
\\usepackage[T1]{fontenc}
\\usepackage{lmodern}
\\usepackage[margin=2.5cm]{geometry}
\\usepackage{amsmath,amssymb,amsthm,mathtools}
\\usepackage{physics}
\\usepackage{siunitx}
\\usepackage{graphicx}
\\usepackage{booktabs}
\\usepackage{tikz}
\\usepackage{pgfplots}
\\pgfplotsset{compat=1.18}
\\usepackage{xcolor}
\\usepackage{microtype}
\\usepackage{setspace}
\\usepackage[numbers,sort&compress]{natbib}
\\usepackage{hyperref}
\\usepackage{cleveref}
\\onehalfspacing
\\title{A Study of Linear Models: Estimation, Stability and Convergence}
\\author{Benchmark Author}
\\date{December 2026}
\\begin{document}
\\begin{titlepage}\\maketitle\\end{titlepage}\\pagenumbering{roman}
\\begin{abstract}
${paragraph(false)} ${paragraph(false)}
\\end{abstract}
\\tableofcontents
\\listoffigures
\\listoftables
\\clearpage\\pagenumbering{arabic}
\\input{chapters/chapter01}
\\input{chapters/chapter02}
\\input{chapters/chapter03}
\\input{chapters/chapter04}
\\input{chapters/chapter05}
\\input{chapters/chapter06}
\\bibliographystyle{unsrtnat}
\\bibliography{refs}
\\end{document}
`);
let bib = "";
for (let i = 1; i <= 60; i++) {
  bib += `@article{ref${i},
  author = {Author${i}, A. and Coauthor, B. and Third, C.},
  title = {On the convergence of iterative estimators, part ${i}},
  journal = {Phys. Rev. ${["A", "B", "Lett.", "Research"][i % 4]}},
  volume = {${100 + i}},
  pages = {${1000 + i * 7}},
  year = {${2000 + (i % 26)}},
  doi = {10.1103/PhysRevA.${100 + i}.${1000 + i}}
}

`;
}
fs.writeFileSync(path.join(th, "refs.bib"), bib);

// --- tikzheavy
const tk = path.join(out, "tikzheavy");
fs.mkdirSync(tk, { recursive: true });
let body = "";
for (let i = 1; i <= 40; i++) body += figure(i).replace("[htbp]", "[p]") + "\n\\clearpage\n".repeat(i % 2);
fs.writeFileSync(path.join(tk, "main.tex"), `\\documentclass{article}
\\usepackage{tikz}
\\usepackage{pgfplots}
\\pgfplotsset{compat=1.18}
\\begin{document}
${body}
\\end{document}
`);

console.log("corpus written to", out);
