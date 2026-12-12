// Formatting / insertion commands used by the toolbar, menus and keyboard shortcuts.
import { EditorSelection, type EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { flashRange } from "./flash";
import { isVimEnabled } from "./setup";
import { snippet } from "@codemirror/autocomplete";

let activeView: EditorView | null = null;
let activeViewFile: string | null = null;
export function setActiveView(v: EditorView | null) {
  activeView = v;
  if (!v) activeViewFile = null;
}
export function getActiveView() {
  return activeView;
}
/** The file whose document is currently in the active view (null while switching or loading). */
export function setActiveViewFile(file: string | null) {
  activeViewFile = file;
}
export function getActiveViewFile() {
  return activeViewFile;
}

/** Resolve with the shared editor view once it really shows `file` (it loads asynchronously after a tab switch). */
export async function viewForFile(file: string, timeoutMs = 3000): Promise<EditorView | null> {
  const end = Date.now() + timeoutMs;
  while (Date.now() < end) {
    if (activeView && activeViewFile === file) return activeView;
    await new Promise((r) => window.setTimeout(r, 30));
  }
  return null;
}

/** Wrap each selection in `\cmd{…}`; toggles off when already wrapped. */
export function wrapCommand(view: EditorView, cmd: string): boolean {
  const { state } = view;
  const open = `\\${cmd}{`;
  const tr = state.changeByRange((range) => {
    const before = state.sliceDoc(Math.max(0, range.from - open.length), range.from);
    const after = state.sliceDoc(range.to, range.to + 1);
    if (before === open && after === "}") {
      return {
        changes: [{ from: range.from - open.length, to: range.from }, { from: range.to, to: range.to + 1 }],
        range: EditorSelection.range(range.from - open.length, range.to - open.length),
      };
    }
    return {
      changes: [{ from: range.from, insert: open }, { from: range.to, insert: "}" }],
      range: EditorSelection.range(range.from + open.length, range.to + open.length),
    };
  });
  view.dispatch(state.update(tr, { scrollIntoView: true, userEvent: "input" }));
  view.focus();
  return true;
}

export function insertSnippet(view: EditorView, template: string) {
  const r = view.state.selection.main;
  const sel = view.state.sliceDoc(r.from, r.to);
  // CodeMirror's Snippet.parse only recognizes `\{` / `\}` escapes (and strips them back to `{` / `}`);
  // escaping `{` and `}` prevents `${...}`/`#{...}` expansion and preserves literal `\{` in LaTeX.
  const escaped = sel.replace(/[{}]/g, "\\$&");
  const t = template.replace("${SELECTION}", () => escaped);
  snippet(t)(view, { label: "" }, r.from, r.to);
  view.focus();
}

export function insertText(view: EditorView, text: string) {
  const r = view.state.selection.main;
  view.dispatch({ changes: { from: r.from, to: r.to, insert: text }, selection: { anchor: r.from + text.length }, scrollIntoView: true });
  view.focus();
}

/** Wrap the selected lines in an environment. */
export function wrapEnvironment(view: EditorView, env: string, itemize = false) {
  const { state } = view;
  const r = state.selection.main;
  const fromLine = state.doc.lineAt(r.from);
  const toLine = state.doc.lineAt(r.to);
  const indent = /^\s*/.exec(fromLine.text)?.[0] ?? "";
  const body = state.sliceDoc(fromLine.from, toLine.to);
  const lines = r.empty ? [""] : body.split("\n");
  const inner = lines.map((l) => `${indent}  ${itemize ? "\\item " : ""}${l.trimStart()}`).join("\n");
  const text = `${indent}\\begin{${env}}\n${inner}\n${indent}\\end{${env}}`;
  const cursor = fromLine.from + indent.length + `\\begin{${env}}\n`.length + indent.length + 2 + (itemize ? 6 : 0) + (r.empty ? 0 : lines[0].trimStart().length);
  view.dispatch({ changes: { from: fromLine.from, to: toLine.to, insert: text }, selection: { anchor: cursor }, scrollIntoView: true });
  view.focus();
}

export function currentLine(state: EditorState): number {
  return state.doc.lineAt(state.selection.main.head).number;
}

/** Moves the cursor to `line`:`col` (1-based line, 0-based column); with `len`, selects that many characters and flashes them. */
export function gotoLine(view: EditorView, line: number, col = 0, len = 0) {
  const l = view.state.doc.line(Math.max(1, Math.min(line, view.state.doc.lines)));
  const pos = Math.min(l.to, l.from + Math.max(0, col));
  if (len > 0) {
    const end = Math.min(view.state.doc.length, pos + len);
    // In Vim mode, an external non-empty selection forces Visual mode; keep a collapsed cursor and highlight with flash.
    const selection = isVimEnabled(view.state) ? { anchor: pos } : { anchor: pos, head: end };
    // Centre the word itself: a one-line paragraph can be taller than the editor.
    view.dispatch({ selection, effects: EditorView.scrollIntoView(pos, { y: "center" }) });
    view.focus();
    flashRange(view, pos, end);
    return;
  }
  view.dispatch({ selection: { anchor: pos }, scrollIntoView: true, effects: [] });
  view.focus();
  const stateAfter = view.state;
  // center the line (only if the editor state has not changed before the next frame)
  requestAnimationFrame(() => {
    if (!view.dom.isConnected || view.state !== stateAfter || pos > view.state.doc.length) return;
    const block = view.lineBlockAt(pos);
    const scroller = view.scrollDOM;
    scroller.scrollTop = Math.max(0, block.top - scroller.clientHeight / 2 + block.height / 2);
  });
}
