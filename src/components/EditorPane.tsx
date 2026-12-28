import { useEffect, useMemo, useRef, useState } from "react";
import { EditorView } from "@codemirror/view";
import { EditorState } from "@codemirror/state";
import { diagnosticCount, nextDiagnostic } from "@codemirror/lint";
import { undo, redo } from "@codemirror/commands";
import { closeSearchPanel, openSearchPanel, searchPanelOpen } from "@codemirror/search";
import {
  X, Undo2, Redo2, Bold, Italic, Sigma, Omega, Link, Quote, Image as ImageIcon, Table, List, ListOrdered,
  Search as SearchIcon, ArrowRight, Heading, MessageSquarePlus, Hash,
} from "lucide-react";
import { useStore } from "../store";
import { api, errMsg } from "../api";
import { docs, docText, loadDoc, scheduleSave, isDirty, onDocReplaced, setActiveDocFile } from "../docs";
import { buildExtensions, editorPhrases, phrasesC, reconfigureAll } from "../editor/setup";
import { clearFlash } from "../editor/flash";
import { setActiveView, setActiveViewFile, wrapCommand, insertSnippet, wrapEnvironment, gotoLine, currentLine } from "../editor/commands";
import { setLintFile, requestRelint } from "../editor/lint";
import { scheduleFileIndex, rebuildIndex, treeKey } from "../editor/projectIndex";
import { MenuButton } from "./ui";
import SymbolPalette from "./SymbolPalette";
import HistoryView from "./HistoryView";
import { kbd } from "../platform";
import { dialectLabel, effectiveDialect } from "../settings";
import { collabText, collabExtension, collabUndo, collabReadOnly, readOnlyExtension, setAwarenessFile } from "../collab";
import { t, tn, useLocale } from "../i18n";

const BINARY_EXT = /\.(png|jpe?g|gif|bmp|svg|webp|pdf|eps|tiff?|zip|gz|ttf|otf|woff2?)$/i;

export default function EditorPane({ dark }: { dark: boolean }) {
  const s = useStore();
  const { project, openFiles, activeFile, settings, showHistory, showSymbols } = s;
  const host = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const fileRef = useRef<string | null>(null);
  const darkRef = useRef(dark);
  darkRef.current = dark;
  const [loading, setLoading] = useState(false);
  const [cursor, setCursor] = useState({ line: 1, col: 1, sel: 0 });
  const [lintCount, setLintCount] = useState(0);
  const [imgUrl, setImgUrl] = useState<string | null>(null);

  const hooks = {
    onChange: () => {
      const f = fileRef.current;
      const p = useStore.getState().project;
      if (!f || !p) return;
      const d = docs.get(f);
      if (d && viewRef.current) d.state = viewRef.current.state;
      useStore.getState().markDirty();
      // Labels/citations/macros for completions: re-index this file shortly after typing stops
      // (independent of autosave, which Ctrl+S or a tab close can pre-empt).
      scheduleFileIndex(f, () => {
        const state = docs.get(f)?.state;
        return state && docText(state.doc);
      }, 800);
      scheduleSave(p.path, f, useStore.getState().settings.editor.autoSaveMs, () => {
        useStore.getState().markDirty();
        useStore.getState().scheduleAutoCompile();
      });
    },
    onCompile: () => useStore.getState().runCompile(),
    onSave: () => useStore.getState().runCompile(),
    onSyncForward: () => syncForward(),
    onCursor: () => {
      const v = viewRef.current;
      if (!v) return;
      const head = v.state.selection.main.head;
      const line = v.state.doc.lineAt(head);
      setCursor({ line: line.number, col: head - line.from + 1, sel: Math.abs(v.state.selection.main.to - v.state.selection.main.from) });
      window.dispatchEvent(new CustomEvent("vt-cursor-line", { detail: line.number }));
      setLintCount(diagnosticCount(v.state));
    },
    onDiagnostics: (count: number) => setLintCount(count),
  };
  const hooksRef = useRef(hooks);
  hooksRef.current = hooks;
  const stableHooks = {
    onChange: () => hooksRef.current.onChange(),
    onCompile: () => hooksRef.current.onCompile(),
    onSave: () => hooksRef.current.onSave(),
    onSyncForward: () => hooksRef.current.onSyncForward(),
    onCursor: () => hooksRef.current.onCursor(),
    onDiagnostics: (count: number) => hooksRef.current.onDiagnostics(count),
  };

  const makeState = (text: string) => EditorState.create({ doc: text, extensions: buildExtensions(useStore.getState().settings, darkRef.current, stableHooks) });
  /** The editor state of a document: bound to the shared text when the project is shared. */
  const makeDocState = (file: string, text: string) => {
    const p = useStore.getState().project;
    const yt = p ? collabText(p.path, file) : null;
    const d = docs.get(file);
    if (!yt) {
      if (d) d.collabBound = undefined;
      return makeState(text);
    }
    const shared = yt.toString();
    if (d) {
      d.text = shared;
      d.savedText = shared;
      d.collabBound = yt;
    }
    return EditorState.create({
      doc: shared,
      extensions: [
        buildExtensions(useStore.getState().settings, darkRef.current, stableHooks),
        collabExtension(file, yt),
        // Read-only members: selectable and copyable, never editable.
        collabReadOnly() ? readOnlyExtension : [],
      ],
    });
  };

  // Create the single EditorView.
  useEffect(() => {
    if (!host.current) return;
    const view = new EditorView({ state: makeState(""), parent: host.current });
    viewRef.current = view;
    // A fresh view shows no document yet: never let its empty state be saved into a doc.
    fileRef.current = null;
    setActiveView(view);
    return () => {
      const f = fileRef.current;
      if (f && docs.get(f)) docs.get(f)!.state = view.state;
      fileRef.current = null;
      view.destroy();
      viewRef.current = null;
      setActiveView(null);
      setActiveDocFile(null);
    };
  }, []);

  // Switch documents.
  useEffect(() => {
    const view = viewRef.current;
    if (!view || !project) return;
    const prev = fileRef.current;
    clearFlash(view);
    if (prev && docs.get(prev)) docs.get(prev)!.state = view.state;
    fileRef.current = null; // until the next document is actually in the view
    setActiveViewFile(null);
    setActiveDocFile(null);
    if (!activeFile) {
      setLintFile(null);
      setLoading(false);
      view.setState(makeState(""));
      return;
    }
    if (BINARY_EXT.test(activeFile)) {
      setLintFile(null);
      setLoading(false);
      view.setState(makeState(""));
      return;
    }
    let cancelled = false;
    setLoading(true);
    loadDoc(project.path, activeFile)
      .then((d) => {
        if (cancelled) return;
        // A shared file always starts from the shared text: a stored state may have missed
        // collaborators' edits made while another tab was active.
        const p = useStore.getState().project;
        if (!d.state || (p && collabText(p.path, activeFile))) d.state = makeDocState(activeFile, d.text);
        fileRef.current = activeFile;
        setLintFile(activeFile);
        view.setState(d.state);
        setActiveViewFile(activeFile);
        setActiveDocFile(activeFile);
        reconfigureAll(view, useStore.getState().settings, darkRef.current);
        const g = useStore.getState().gotoTarget;
        if (g && g.file === activeFile) {
          gotoLine(view, g.line, g.col, g.len);
          useStore.setState({ gotoTarget: null });
        }
        view.focus();
        hooksRef.current.onCursor();
      })
      .catch((e) => {
        if (cancelled) return;
        setLintFile(null);
        view.setState(makeState(""));
        useStore.getState().toast(t("Cannot open {file}: {error}", { file: activeFile, error: errMsg(e) }), "error");
      })
      .finally(() => !cancelled && setLoading(false));
    return () => { cancelled = true; };
  }, [activeFile, project?.path]);

  // Tell collaborators which file is open here (and clear on unmount).
  useEffect(() => { setAwarenessFile(activeFile ?? null); }, [activeFile, project?.path]);
  useEffect(() => () => setAwarenessFile(null), []);

  // Jump requests for the already-open file (log entries, search hits, SyncTeX).
  const gotoTarget = s.gotoTarget;
  useEffect(() => {
    const v = viewRef.current;
    if (v && gotoTarget && gotoTarget.file === fileRef.current) {
      gotoLine(v, gotoTarget.line, gotoTarget.col, gotoTarget.len);
      useStore.setState({ gotoTarget: null });
    }
  }, [gotoTarget?.tick]);

  // Live settings / theme changes.
  useEffect(() => {
    const v = viewRef.current;
    if (v) reconfigureAll(v, settings, dark);
  }, [settings.editor, dark]);

  // The editor's own texts (find panel…) follow the interface language.
  const locale = useLocale();
  useEffect(() => {
    const v = viewRef.current;
    if (!v) return;
    v.dispatch({ effects: phrasesC.reconfigure(editorPhrases()) });
    // CodeMirror's SearchPanel captures phrases only in its constructor; recreate it if already open.
    if (searchPanelOpen(v.state)) {
      const prevFocus = document.activeElement as HTMLElement | null;
      closeSearchPanel(v);
      openSearchPanel(v);
      if (prevFocus && prevFocus.isConnected && !v.dom.contains(prevFocus)) prevFocus.focus();
    }
  }, [locale]);

  // Re-lint after a compile (to show compile errors inline) and when app, language or project lint settings change.
  const result = s.compile.result;
  const meta = s.project?.meta;
  useEffect(() => {
    const v = viewRef.current;
    if (v) requestRelint(v);
  }, [result, settings.lint, meta?.spellLanguage, meta?.spellLanguageChosen, meta?.dictionary, locale]);

  // External reload of a clean document.
  useEffect(() => { const un = onDocReplaced((f) => {
    const v = viewRef.current;
    const d = docs.get(f);
    if (!v || !d) return;
    d.state = makeDocState(f, d.text);
    if (fileRef.current === f) {
      const head = Math.min(v.state.selection.main.head, d.state.doc.length);
      v.setState(d.state);
      v.dispatch({ selection: { anchor: head } });
    }
  }); return () => { un(); }; }, []);

  // Project index for completions: rebuilt when files are added, removed or renamed (a file whose
  // content changed on disk is re-indexed on its own, see reindexFromDisk).
  const files = useMemo(() => treeKey(s.tree), [s.tree]);
  useEffect(() => {
    if (project && s.tree) rebuildIndex(project.path, s.tree);
  }, [project?.path, files]);

  // Forward SyncTeX requests from elsewhere (menu, after-compile option).
  useEffect(() => {
    const fn = () => syncForward();
    window.addEventListener("vt-sync-forward", fn);
    return () => window.removeEventListener("vt-sync-forward", fn);
  }, []);

  // Image / binary preview.
  useEffect(() => {
    let cancelled = false;
    let url: string | null = null;
    if (project && activeFile && BINARY_EXT.test(activeFile) && /\.(png|jpe?g|gif|bmp|svg|webp)$/i.test(activeFile)) {
      api.readBinary(project.path, activeFile).then((buf) => {
        if (cancelled) return;
        const type = /\.svg$/i.test(activeFile) ? "image/svg+xml" : "image/" + activeFile.split(".").pop()?.toLowerCase();
        url = URL.createObjectURL(new Blob([buf], { type }));
        setImgUrl(url);
      }).catch(() => { if (!cancelled) setImgUrl(null); });
    } else setImgUrl(null);
    return () => {
      cancelled = true;
      if (url) URL.revokeObjectURL(url);
    };
  }, [activeFile, project?.path]);

  function syncForward() {
    const v = viewRef.current;
    const f = fileRef.current;
    if (!v || !f) return;
    useStore.getState().syncToPdf(f, currentLine(v.state));
  }

  const closeTab = (file: string) => s.closeFile(file).catch(() => {}); // closeFile shows the save error
  const v = () => viewRef.current!;
  const isBinary = activeFile ? BINARY_EXT.test(activeFile) : false;
  const visual = settings.editor.visual;

  return (
    <div className="editor-pane">
      <div className="tabs">
        {openFiles.map((f) => (
          <div key={f} className={`tab ${f === activeFile ? "active" : ""}`} onClick={() => s.openFile(f)} title={f} onMouseDown={(e) => { if (e.button === 1) { e.preventDefault(); closeTab(f); } }}>
            <span className="tname">{f.split("/").pop()}</span>
            {isDirty(f) ? <span className="dirty" title={t("Unsaved (autosaves in a moment)")} /> : null}
            <span className="x" onClick={(e) => { e.stopPropagation(); closeTab(f); }}><X size={13} /></span>
          </div>
        ))}
      </div>
      {!showHistory && !isBinary && !!activeFile && (
        <div className="toolbar">
          <button className="btn ghost icon" title={kbd(t("Undo (Ctrl+Z)"))} onClick={() => { if (!(project && activeFile && collabUndo(project.path, activeFile))) undo(v()); }}><Undo2 size={16} /></button>
          <button className="btn ghost icon" title={kbd(t("Redo (Ctrl+Y)"))} onClick={() => { if (!(project && activeFile && collabUndo(project.path, activeFile, true))) redo(v()); }}><Redo2 size={16} /></button>
          <div className="sep" />
          <MenuButton className="btn ghost small" title={t("Section level")} label={<><Heading size={15} /></>} items={[
            ["part", t("Part")], ["chapter", t("Chapter")], ["section", t("Section")], ["subsection", t("Subsection")], ["subsubsection", t("Subsubsection")], ["paragraph", t("Paragraph")],
          ].map(([c, l]) => ({ label: l, onClick: () => wrapCommand(v(), c) }))} />
          <button className="btn ghost icon" title={kbd(t("Bold (Ctrl+B)"))} onClick={() => wrapCommand(v(), "textbf")}><Bold size={16} /></button>
          <button className="btn ghost icon" title={kbd(t("Italic (Ctrl+I)"))} onClick={() => wrapCommand(v(), "textit")}><Italic size={16} /></button>
          <div className="sep" />
          <button className="btn ghost icon" title={t("Inline math")} onClick={() => insertSnippet(v(), "$${1:${SELECTION}}$")}><Sigma size={16} /></button>
          <button className={`btn ghost icon ${showSymbols ? "active" : ""}`} title={t("Symbol palette")} onClick={() => useStore.setState({ showSymbols: !showSymbols })}><Omega size={16} /></button>
          <div className="sep" />
          <button className="btn ghost icon" title={t("Link")} onClick={() => insertSnippet(v(), "\\href{${1:https://}}{${2:${SELECTION}}}")}><Link size={16} /></button>
          <button className="btn ghost icon" title={t("Cross-reference")} onClick={() => insertSnippet(v(), "\\ref{${1}}")}><Hash size={16} /></button>
          <button className="btn ghost icon" title={t("Citation")} onClick={() => insertSnippet(v(), "\\cite{${1}}")}><Quote size={16} /></button>
          <button className="btn ghost icon" title={t("Insert figure")} onClick={() => s.setDialog({ kind: "insertFigure" })}><ImageIcon size={16} /></button>
          <button className="btn ghost icon" title={t("Insert table")} onClick={() => s.setDialog({ kind: "insertTable" })}><Table size={16} /></button>
          <button className="btn ghost icon" title={t("Bulleted list")} onClick={() => wrapEnvironment(v(), "itemize", true)}><List size={16} /></button>
          <button className="btn ghost icon" title={t("Numbered list")} onClick={() => wrapEnvironment(v(), "enumerate", true)}><ListOrdered size={16} /></button>
          <button className="btn ghost icon" title={t("Add a % TODO comment")} onClick={() => insertSnippet(v(), "% TODO: ${1}")}><MessageSquarePlus size={16} /></button>
          <div className="grow" />
          <div className="seg" title={t("Code editor or visual (rich text) editor")}>
            <button className={!visual ? "on" : ""} onClick={() => s.setSettings({ editor: { visual: false } })}>{t("Code")}</button>
            <button className={visual ? "on" : ""} onClick={() => s.setSettings({ editor: { visual: true } })}>{t("Visual")}</button>
          </div>
          <button className="btn ghost icon" title={kbd(t("Find / replace (Ctrl+F)"))} onClick={() => openSearchPanel(v())}><SearchIcon size={16} /></button>
          <button className="btn ghost icon" title={kbd(t("Show this line in the PDF (Ctrl+Alt+→)"))} onClick={() => syncForward()}><ArrowRight size={16} /></button>
        </div>
      )}
      {showHistory ? <HistoryView /> : null}
      <div className="cm-host" style={{ display: showHistory || isBinary || !activeFile ? "none" : undefined }} ref={host}>
        {loading && <div className="pdf-progress" />}
      </div>
      {!showHistory && !activeFile && (
        <div className="empty muted">{t("Select a file from the project tree to edit.")}</div>
      )}
      {isBinary && !showHistory && (
        <div className="binary-view">
          {imgUrl ? <img src={imgUrl} alt={activeFile ?? ""} /> : <div className="muted">{t("{file} — binary file (preview not available)", { file: activeFile ?? "" })}</div>}
        </div>
      )}
      {showSymbols && !showHistory && !isBinary && !!activeFile && <SymbolPalette onInsert={(cmd) => insertSnippet(v(), cmd)} />}
      <div className="statusbar">
        <span className="item">{activeFile ?? t("No file")}</span>
        {!isBinary && <span className="item">{t("Ln {line}, Col {col}", { line: cursor.line, col: cursor.col })}{cursor.sel ? ` ${t("({n} selected)", { n: cursor.sel })}` : ""}</span>}
        <div className="grow" />
        {lintCount > 0 && (
          <span
            className="item click"
            title={t("Spelling, grammar and LaTeX issues in this file (click or press F8 to jump)")}
            onClick={() => { const x = viewRef.current; if (x) { nextDiagnostic(x); x.focus(); } }}
          >
            {tn("{n} issue", "{n} issues", lintCount)}
          </span>
        )}
        <span className="item click" onClick={() => s.setDialog({ kind: "wordcount" })}>{t("Word count")}</span>
        <span className="item" title={t("Spell-check language: {language}", { language: dialectLabel(effectiveDialect(project?.meta, settings.lint.dialect)) })}>
          {((d) => (d === "en" ? "en (US/UK)" : d))(effectiveDialect(project?.meta, settings.lint.dialect))}
        </span>
        <span className="item">{s.settings.compile.autoCompile ? t("Auto-compile on") : t("Auto-compile off")}</span>
      </div>
    </div>
  );
}
