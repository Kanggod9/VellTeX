// Builds the CodeMirror extension set. Settings-dependent parts live in compartments so they can be
// reconfigured live without recreating documents (undo history is preserved).
import { Compartment, EditorState, type Extension } from "@codemirror/state";
import {
  EditorView, keymap, lineNumbers, highlightActiveLineGutter, highlightSpecialChars, drawSelection, dropCursor,
  rectangularSelection, crosshairCursor, highlightActiveLine,
} from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab, toggleComment } from "@codemirror/commands";
import { searchKeymap, highlightSelectionMatches, search } from "@codemirror/search";
import { closeBrackets, closeBracketsKeymap, completionKeymap } from "@codemirror/autocomplete";
import { foldGutter, foldKeymap, indentOnInput, bracketMatching, indentUnit } from "@codemirror/language";
import { diagnosticCount, lintKeymap } from "@codemirror/lint";
import { vim } from "@replit/codemirror-vim";
import { latex } from "./latex";
import { latexCompletion } from "./completions";
import { latexLinter } from "./lint";
import { mathPreview } from "./mathPreview";
import { visualMode } from "./visual";
import { wrapCommand } from "./commands";
import { flashField } from "./flash";
import type { Settings } from "../settings";
import { t } from "../i18n";

export const themeC = new Compartment();
export const langC = new Compartment();
export const keymapC = new Compartment();
export const wrapC = new Compartment();
export const gutterC = new Compartment();
export const completionC = new Compartment();
export const bracketsC = new Compartment();
export const mathC = new Compartment();
export const visualC = new Compartment();
export const lintC = new Compartment();
export const indentC = new Compartment();
export const activeLineC = new Compartment();
/** CodeMirror's own texts (find panel, lint panel), in the interface language: see `editorPhrases`. */
export const phrasesC = new Compartment();

/** CodeMirror's built-in phrases, translated. "$" stands for a number. */
export function editorPhrases(): Extension {
  return EditorState.phrases.of({
    "Find": t("Find"),
    "Replace": t("Replace"),
    "next": t("next"),
    "previous": t("previous"),
    "all": t("all"),
    "match case": t("match case"),
    "regexp": t("regexp"),
    "by word": t("by word"),
    "replace": t("replace"),
    "replace all": t("replace all"),
    "close": t("close"),
    "current match": t("current match"),
    "on line": t("on line"),
    "replaced $ matches": t("replaced $ matches"),
    "replaced match on line $": t("replaced match on line $"),
    "Go to line": t("Go to line"),
    "go": t("go"),
    "Diagnostics": t("Diagnostics"),
    "No diagnostics": t("No diagnostics"),
    "Completions": t("Completions"),
    "Selection deleted": t("Selection deleted"),
    "Control character": t("Control character"),
  });
}

export interface EditorHooks {
  onChange: () => void;
  onCompile: () => void;
  onSave: () => void;
  onSyncForward: () => void;
  onCursor: () => void;
  onDiagnostics?: (count: number) => void;
}

function editorTheme(s: Settings["editor"], dark: boolean): Extension {
  return [
    EditorView.theme(
      {
        "&": { height: "100%", fontSize: `${s.fontSize}px`, backgroundColor: "var(--editor-bg)", color: "var(--editor-fg)" },
        ".cm-scroller": { fontFamily: s.fontFamily, lineHeight: String(s.lineHeight), overflow: "auto" },
        ".cm-content": { caretColor: "var(--accent)", paddingBottom: "40vh" },
        ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--accent)", borderLeftWidth: "2px" },
        "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection": { backgroundColor: "var(--selection) !important" },
        ".cm-gutters": { backgroundColor: "var(--gutter-bg)", color: "var(--muted)", border: "none" },
        ".cm-activeLine": { backgroundColor: "var(--active-line)" },
        ".cm-activeLineGutter": { backgroundColor: "var(--active-line)", color: "var(--fg)" },
        ".cm-foldPlaceholder": { backgroundColor: "var(--panel-2)", border: "1px solid var(--border)", color: "var(--muted)", padding: "0 6px" },
        ".cm-tooltip": { backgroundColor: "var(--panel)", color: "var(--fg)", border: "1px solid var(--border)", borderRadius: "6px", boxShadow: "var(--shadow)" },
        ".cm-tooltip-autocomplete > ul > li[aria-selected]": { backgroundColor: "var(--accent-soft)", color: "var(--fg)" },
        ".cm-completionDetail": { color: "var(--muted)", fontStyle: "normal", marginLeft: "1em" },
        ".cm-panels": { backgroundColor: "var(--panel)", color: "var(--fg)", borderColor: "var(--border)" },
        ".cm-searchMatch": { backgroundColor: "rgba(255, 200, 0, 0.25)", outline: "1px solid rgba(255,200,0,0.5)" },
        ".cm-searchMatch-selected": { backgroundColor: "rgba(255, 140, 0, 0.45)" },
        ".cm-selectionMatch": { backgroundColor: "var(--selection-match)" },
        ".cm-matchingBracket": { backgroundColor: "var(--bracket-match)", outline: "1px solid var(--accent)" },
      },
      { dark },
    ),
  ];
}

export function settingsExtensions(settings: Settings, dark: boolean) {
  const s = settings.editor;
  return {
    theme: [editorTheme(s, dark)],
    lang: latex(dark),
    keymap: s.keymap === "vim" ? vim() : [],
    wrap: s.wrap ? EditorView.lineWrapping : [],
    gutter: s.lineNumbers ? [lineNumbers(), highlightActiveLineGutter(), foldGutter()] : [foldGutter()],
    completion: s.autocomplete ? latexCompletion() : [],
    brackets: s.autoCloseBrackets ? [closeBrackets(), EditorState.languageData.of(() => [{ closeBrackets: { brackets: ["(", "[", "{", "$"], before: ")]}:;>$" } }])] : [],
    math: mathPreview(s.mathPreview),
    visual: s.visual ? visualMode : [],
    lint: latexLinter(),
    indent: indentUnit.of(" ".repeat(Math.max(1, Math.min(8, s.indentUnit)))),
    activeLine: s.highlightActiveLine ? highlightActiveLine() : [],
  };
}

export function buildExtensions(settings: Settings, dark: boolean, hooks: EditorHooks): Extension[] {
  const x = settingsExtensions(settings, dark);
  return [
    keymapC.of(x.keymap), // vim must come first
    keymap.of([
      { key: "Mod-s", run: () => { hooks.onSave(); return true; }, preventDefault: true },
      { key: "Mod-Enter", run: () => { hooks.onCompile(); return true; }, preventDefault: true },
      { key: "Mod-b", run: (v) => wrapCommand(v, "textbf"), preventDefault: true },
      { key: "Mod-i", run: (v) => wrapCommand(v, "textit"), preventDefault: true },
      { key: "Mod-u", run: (v) => wrapCommand(v, "underline"), preventDefault: true },
      { key: "Mod-/", run: toggleComment, preventDefault: true },
      { key: "Mod-Alt-ArrowRight", run: () => { hooks.onSyncForward(); return true; }, preventDefault: true },
    ]),
    gutterC.of(x.gutter),
    highlightSpecialChars(),
    history(),
    drawSelection(),
    dropCursor(),
    EditorState.allowMultipleSelections.of(true),
    indentOnInput(),
    bracketMatching(),
    rectangularSelection(),
    crosshairCursor(),
    highlightSelectionMatches(),
    flashField,
    search({ top: true }),
    phrasesC.of(editorPhrases()),
    activeLineC.of(x.activeLine),
    langC.of(x.lang),
    themeC.of(x.theme),
    wrapC.of(x.wrap),
    completionC.of(x.completion),
    bracketsC.of(x.brackets),
    mathC.of(x.math),
    visualC.of(x.visual),
    lintC.of(x.lint),
    indentC.of(x.indent),
    keymap.of([...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap, ...completionKeymap, ...lintKeymap, indentWithTab]),
    EditorView.updateListener.of((u) => {
      if (u.docChanged) hooks.onChange();
      if (u.selectionSet || u.docChanged) hooks.onCursor();
      if (hooks.onDiagnostics) {
        const next = diagnosticCount(u.state);
        if (next !== diagnosticCount(u.startState)) hooks.onDiagnostics(next);
      }
    }),
    EditorView.contentAttributes.of({ spellcheck: "false", autocorrect: "off", autocapitalize: "off" }),
  ];
}

export function isVimEnabled(state: EditorState): boolean {
  const cur = keymapC.get(state);
  return !!cur && (!Array.isArray(cur) || cur.length > 0);
}

export function reconfigureAll(view: EditorView, settings: Settings, dark: boolean) {
  const x = settingsExtensions(settings, dark);
  const effects = [
    themeC.reconfigure(x.theme),
    langC.reconfigure(x.lang),
    wrapC.reconfigure(x.wrap),
    gutterC.reconfigure(x.gutter),
    completionC.reconfigure(x.completion),
    bracketsC.reconfigure(x.brackets),
    mathC.reconfigure(x.math),
    visualC.reconfigure(x.visual),
    indentC.reconfigure(x.indent),
    activeLineC.reconfigure(x.activeLine),
    phrasesC.reconfigure(editorPhrases()),
  ];
  const wantVim = settings.editor.keymap === "vim";
  if (isVimEnabled(view.state) !== wantVim) {
    effects.push(keymapC.reconfigure(x.keymap));
  }
  view.dispatch({ effects });
}
