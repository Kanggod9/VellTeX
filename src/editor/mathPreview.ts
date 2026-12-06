// Live math preview (KaTeX): shows the rendered formula while the cursor is inside math, or on hover.
// Gives Typst-like instant feedback for equations without waiting for a compile.
import { StateField, type EditorState, type Extension } from "@codemirror/state";
import { showTooltip, hoverTooltip, type Tooltip, EditorView } from "@codemirror/view";
import katex from "katex";
import { katexMacros } from "./projectIndex";

const MATH_ENVS = "equation|equation\\*|align|align\\*|gather|gather\\*|multline|multline\\*|flalign|flalign\\*|alignat|alignat\\*|eqnarray|eqnarray\\*|displaymath|math";

export interface MathRange { from: number; to: number; tex: string; display: boolean }

/** Find the math region containing `pos` (searches a window around it). */
export function findMath(state: EditorState, pos: number): MathRange | null {
  const winFrom = Math.max(0, pos - 4000);
  const winTo = Math.min(state.doc.length, pos + 4000);
  const text = state.sliceDoc(winFrom, winTo);
  const rel = pos - winFrom;
  // environments
  const envRe = new RegExp(`\\\\begin\\{(${MATH_ENVS})\\}([\\s\\S]*?)\\\\end\\{\\1\\}`, "g");
  let m: RegExpExecArray | null;
  while ((m = envRe.exec(text))) {
    if (m.index <= rel && rel <= m.index + m[0].length) {
      const env = m[1].replace("*", "");
      const body = m[2].replace(/\\label\{[^}]*\}/g, "").replace(/\\nonumber|\\notag/g, "");
      const wrapped = /align|eqnarray|flalign|alignat/.test(env) ? `\\begin{aligned}${body}\\end{aligned}` : /gather/.test(env) ? `\\begin{gathered}${body}\\end{gathered}` : /multline/.test(env) ? `\\begin{gathered}${body}\\end{gathered}` : body;
      return { from: winFrom + m.index, to: winFrom + m.index + m[0].length, tex: wrapped, display: true };
    }
  }
  // \[ \]  and  \( \)
  for (const [open, close, display] of [["\\[", "\\]", true], ["\\(", "\\)", false], ["$$", "$$", true]] as const) {
    let i = text.lastIndexOf(open, rel);
    while (i >= 0) {
      const j = text.indexOf(close, i + open.length);
      if (j < 0) break;
      if (rel >= i && rel <= j + close.length) {
        if (open === "$$" && text.slice(0, i).split("$$").length % 2 === 0) break;
        return { from: winFrom + i, to: winFrom + j + close.length, tex: text.slice(i + open.length, j), display };
      }
      break;
    }
  }
  // inline $...$ on the current line(s)
  const line = state.doc.lineAt(pos);
  const lt = line.text;
  const lrel = pos - line.from;
  const dollars: number[] = [];
  for (let i = 0; i < lt.length; i++) {
    if (lt[i] === "\\") { i++; continue; }
    if (lt[i] === "%") break;
    if (lt[i] === "$") {
      if (lt[i + 1] === "$") { i++; continue; }
      dollars.push(i);
    }
  }
  for (let k = 0; k + 1 < dollars.length; k += 2) {
    if (lrel > dollars[k] && lrel <= dollars[k + 1]) {
      return { from: line.from + dollars[k], to: line.from + dollars[k + 1] + 1, tex: lt.slice(dollars[k] + 1, dollars[k + 1]), display: false };
    }
  }
  return null;
}

function render(range: MathRange): HTMLElement {
  const dom = document.createElement("div");
  dom.className = "cm-math-preview";
  try {
    katex.render(range.tex, dom, {
      displayMode: range.display,
      throwOnError: false,
      strict: "ignore",
      trust: false,
      macros: { "\\R": "\\mathbb{R}", "\\N": "\\mathbb{N}", "\\Z": "\\mathbb{Z}", "\\C": "\\mathbb{C}", ...katexMacros() },
      maxExpand: 500,
    });
  } catch (e) {
    dom.textContent = String(e);
    dom.classList.add("error");
  }
  return dom;
}

function cursorTooltip(state: EditorState): readonly Tooltip[] {
  const sel = state.selection.main;
  if (!sel.empty) return [];
  const r = findMath(state, sel.head);
  if (!r || !r.tex.trim()) return [];
  return [{ pos: r.from, above: false, strictSide: false, arrow: false, create: () => ({ dom: render(r) }) }];
}

const cursorMathField = StateField.define<readonly Tooltip[]>({
  create: cursorTooltip,
  update(value, tr) {
    if (!tr.docChanged && !tr.selection) return value;
    return cursorTooltip(tr.state);
  },
  provide: (f) => showTooltip.computeN([f], (state) => state.field(f)),
});

const hoverMath = hoverTooltip((view, pos) => {
  const r = findMath(view.state, pos);
  if (!r || !r.tex.trim()) return null;
  return { pos: r.from, end: r.to, above: true, create: () => ({ dom: render(r) }) };
});

export function mathPreview(mode: "cursor" | "hover" | "off"): Extension {
  if (mode === "off") return [];
  if (mode === "hover") return hoverMath;
  return [cursorMathField, EditorView.baseTheme({})];
}
