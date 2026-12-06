// "Visual" editing mode (like Overleaf's Visual Editor, built on CodeMirror decorations): sectioning
// commands render as headings, \textbf/\emph render bold/italic, inline math renders with KaTeX and
// markup is hidden unless the cursor is on it. The file on disk stays plain LaTeX.
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate, WidgetType } from "@codemirror/view";
import { RangeSetBuilder } from "@codemirror/state";
import katex from "katex";
import { index, katexMacros } from "./projectIndex";

class MathWidget extends WidgetType {
  constructor(readonly tex: string, readonly ver: number) { super(); }
  override eq(o: MathWidget) { return o.tex === this.tex && o.ver === this.ver; }
  toDOM() {
    const s = document.createElement("span");
    s.className = "cm-vis-math";
    try {
      katex.render(this.tex, s, { throwOnError: false, strict: "ignore", macros: katexMacros() });
    } catch {
      s.textContent = this.tex;
    }
    return s;
  }
  override ignoreEvent() { return false; }
}

class BulletWidget extends WidgetType {
  constructor(readonly label: string) { super(); }
  override eq(o: BulletWidget) { return o.label === this.label; }
  toDOM() {
    const s = document.createElement("span");
    s.className = "cm-vis-bullet";
    s.textContent = this.label;
    return s;
  }
}

const hide = Decoration.replace({});
const HEAD: Record<string, string> = {
  part: "cm-vis-h0", chapter: "cm-vis-h1", section: "cm-vis-h2", subsection: "cm-vis-h3", subsubsection: "cm-vis-h4", paragraph: "cm-vis-h5",
};
const INLINE: Record<string, string> = {
  textbf: "cm-vis-bold", textit: "cm-vis-italic", emph: "cm-vis-italic", underline: "cm-vis-underline",
  texttt: "cm-vis-mono", textsc: "cm-vis-sc", title: "cm-vis-title", caption: "cm-vis-caption", footnote: "cm-vis-footnote",
};

function cursorTouches(view: EditorView, from: number, to: number): boolean {
  for (const r of view.state.selection.ranges) if (r.from <= to && r.to >= from) return true;
  return false;
}

/** Index of the brace that closes the group opened at `open` (which must be "{"), or -1. */
function matchBrace(text: string, open: number): number {
  let d = 0;
  for (let i = open; i < text.length; i++) {
    const c = text[i];
    if (c === "\\") { i++; continue; }
    if (c === "{") d++;
    else if (c === "}") { d--; if (d === 0) return i; }
  }
  return -1;
}

/** Index of the first unescaped `%` in a line (handles `\\%` properly), or -1. */
function commentStart(line: string): number {
  let bs = 0;
  for (let i = 0; i < line.length; i++) {
    if (line[i] === "\\") bs++;
    else if (line[i] === "%" && bs % 2 === 0) return i;
    else bs = 0;
  }
  return -1;
}

function build(view: EditorView): DecorationSet {
  const items: { from: number; to: number; deco: Decoration }[] = [];
  const macroVer = index.version;
  for (const { from, to } of view.visibleRanges) {
    const text = view.state.sliceDoc(from, to);
    // comments + build a same-length masked string with comment bodies replaced by spaces
    const lines = text.split("\n");
    const maskedLines: string[] = [];
    let off = from;
    for (const l of lines) {
      const ci = commentStart(l);
      if (ci >= 0) {
        items.push({ from: off + ci, to: off + l.length, deco: Decoration.mark({ class: "cm-vis-comment" }) });
        maskedLines.push(l.slice(0, ci) + " ".repeat(l.length - ci));
      } else {
        maskedLines.push(l);
      }
      off += l.length + 1;
    }
    const codeText = maskedLines.join("\n");
    // commands with one braced argument
    const re = /\\(part|chapter|section|subsection|subsubsection|paragraph|textbf|textit|emph|underline|texttt|textsc|title|caption|footnote)\*?(\[[^\]]*\])?\{/g;
    let m: RegExpExecArray | null;
    while ((m = re.exec(codeText))) {
      const open = m.index + m[0].length - 1;
      const close = matchBrace(codeText, open);
      if (close < 0) continue;
      const a = from + m.index, b = from + open + 1, c = from + close, d = from + close + 1;
      const cls = HEAD[m[1]] ?? INLINE[m[1]];
      if (HEAD[m[1]]) {
        const line = view.state.doc.lineAt(a);
        items.push({ from: line.from, to: line.from, deco: Decoration.line({ class: `cm-vis-headline ${cls}` }) });
      }
      if (b < c) items.push({ from: b, to: c, deco: Decoration.mark({ class: cls }) });
      if (!cursorTouches(view, a, d) && !["caption", "footnote", "title"].includes(m[1])) {
        items.push({ from: a, to: b, deco: hide });
        items.push({ from: c, to: d, deco: hide });
      }
    }
    // \item
    const itemRe = /\\item(\[[^\]]*\])?\s?/g;
    while ((m = itemRe.exec(codeText))) {
      const a = from + m.index, b = a + m[0].length;
      if (!cursorTouches(view, a, b)) {
        items.push({ from: a, to: b, deco: Decoration.replace({ widget: new BulletWidget(m[1] ? m[1].slice(1, -1) + " " : "• ") }) });
      }
    }
    // \cite / \ref chips
    const refRe = /\\(cite[a-z]*|parencite|textcite|autocite|ref|eqref|autoref|cref|Cref|label)\*?\{([^}]*)\}/g;
    while ((m = refRe.exec(codeText))) {
      const a = from + m.index, b = a + m[0].length;
      items.push({ from: a, to: b, deco: Decoration.mark({ class: m[1] === "label" ? "cm-vis-label" : "cm-vis-chip" }) });
    }
    // inline math $...$
    for (let li = 0, lo = from; li < lines.length; lo += lines[li].length + 1, li++) {
      const l = lines[li];
      let start = -1;
      for (let i = 0; i < l.length; i++) {
        if (l[i] === "\\") { i++; continue; }
        if (l[i] === "%") break;
        if (l[i] === "$") {
          if (l[i + 1] === "$") { i++; start = -1; continue; }
          if (start < 0) start = i;
          else {
            const a = lo + start, b = lo + i + 1;
            if (!cursorTouches(view, a, b) && i > start + 1) {
              items.push({ from: a, to: b, deco: Decoration.replace({ widget: new MathWidget(l.slice(start + 1, i), macroVer) }) });
            }
            start = -1;
          }
        }
      }
    }
  }
  items.sort((x, y) => x.from - y.from || (x.deco.startSide ?? 0) - (y.deco.startSide ?? 0));
  const b = new RangeSetBuilder<Decoration>();
  let lastTo = -1;
  for (const it of items) {
    // drop overlapping replace decorations (RangeSetBuilder needs sorted, and replaces must not overlap)
    const isReplace = (it.deco as any).spec?.widget !== undefined || it.deco === hide;
    if (isReplace && it.from < lastTo) continue;
    try {
      b.add(it.from, it.to, it.deco);
      if (isReplace) lastTo = it.to;
    } catch {
      /* out of order: skip */
    }
  }
  return b.finish();
}

export const visualMode = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    private ver = index.version;
    private onIdx: () => void;
    constructor(view: EditorView) {
      this.decorations = build(view);
      this.onIdx = () => {
        if (this.ver !== index.version) {
          this.ver = index.version;
          this.decorations = build(view);
          view.requestMeasure();
        }
      };
      window.addEventListener("vt-index-updated", this.onIdx);
    }
    update(u: ViewUpdate) {
      if (u.docChanged || u.viewportChanged || u.selectionSet || this.ver !== index.version) {
        this.ver = index.version;
        this.decorations = build(u.view);
      }
    }
    destroy() {
      window.removeEventListener("vt-index-updated", this.onIdx);
    }
  },
  { decorations: (v) => v.decorations },
);
