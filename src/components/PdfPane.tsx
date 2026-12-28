import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  RefreshCw, ChevronDown, Download, Moon, Sun, ChevronUp, ZoomIn, ZoomOut, ArrowLeft, FileWarning, Square, Maximize2, Search, X,
  ShieldCheck } from "lucide-react";
import { useStore, ENGINE_LABEL } from "../store";
import { api, errMsg } from "../api";
import { PdfViewer, type ZoomMode } from "../pdf/viewer";
import { MenuButton, type MenuItem } from "./ui";
import LogsPanel from "./LogsPanel";
import { getActiveView, getActiveViewFile, currentLine } from "../editor/commands";
import { currentSource, currentText, loadDoc } from "../docs";
import { extractIncludes } from "../editor/latex";
import { findWordInSource } from "../pdf/sourceWord";
import { IS_MAC, kbd } from "../platform";
import { t, tn, tx } from "../i18n";

export default function PdfPane() {
  const s = useStore();
  const { compile, project, settings, rightView } = s;
  const scrollRef = useRef<HTMLDivElement>(null);
  const viewerRef = useRef<PdfViewer | null>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const [page, setPage] = useState({ cur: 0, total: 0 });
  const [scale, setScale] = useState(1);
  const [pageInput, setPageInput] = useState<string | null>(null);
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findState, setFindState] = useState({ cur: 0, total: 0 });
  const [includes, setIncludes] = useState<readonly string[]>([]);

  useEffect(() => {
    if (!scrollRef.current) return;
    const v = new PdfViewer(scrollRef.current);
    v.zoom = parseZoom(settings.pdf.zoom);
    v.dark = settings.pdf.darkMode;
    v.onPageChange = (cur, total) => setPage({ cur, total });
    v.onScaleChange = (sc) => setScale(sc);
    v.onSearchChange = (cur, total) => setFindState({ cur, total });
    let dblSeq = 0;
    v.onDoubleClick = async (pg, x, y, word) => {
      const seq = ++dblSeq;
      const st = useStore.getState();
      const r = st.compile.result;
      if (!st.project || !r?.synctex) return;
      const project = st.project.path;
      try {
        const loc = await api.synctexInverse(project, r.synctex, r.texCwd, pg, x, y);
        if (seq !== dblSeq || useStore.getState().project?.path !== project) return;
        if (loc && loc.inProject) {
          // SyncTeX gives the line; the double-clicked word pins down the column.
          let spot = null;
          if (word) {
            try {
              const d = await loadDoc(project, loc.file);
              if (seq !== dblSeq) return;
              const srcText = (currentText(loc.file) ?? d.text).replace(/\r\n?/g, "\n");
              spot = findWordInSource(srcText, loc.line, word);
            } catch { /* the file cannot be read: jump to the line */ }
          }
          if (seq !== dblSeq || useStore.getState().project?.path !== project) return;
          if (spot) st.openFile(loc.file, spot.line, spot.col, spot.len);
          else st.openFile(loc.file, loc.line);
        } else if (loc) st.toast(t("That text comes from {place} (outside the project).", { place: `${loc.file}:${loc.line}` }));
      } catch (e) { st.toast(errMsg(e), "error"); }
    };
    viewerRef.current = v;
    const ro = new ResizeObserver(() => v.relayout());
    ro.observe(scrollRef.current);
    return () => { ro.disconnect(); v.destroy(); viewerRef.current = null; };
  }, []);

  // Focus as the bar mounts. A delayed select() can select the first
  // character the user has already entered, losing it on the next key.
  const focusOnOpen = useRef(false);
  const openFind = useCallback(() => {
    const input = searchInputRef.current;
    focusOnOpen.current = !input;
    useStore.getState().setRightView("pdf");
    setFindOpen(true);
    input?.focus();
    input?.select();
  }, []);
  useLayoutEffect(() => {
    const input = searchInputRef.current;
    if (!input || !focusOnOpen.current) return;
    focusOnOpen.current = false;
    input.focus();
    input.select();
  }, [findOpen, rightView]);

  // Keyboard shortcut Ctrl+Shift+P to find inside the PDF.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "p") {
        e.preventDefault();
        openFind();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [openFind]);

  // Debounced in-PDF search.
  useEffect(() => {
    if (!findOpen) return;
    const t = window.setTimeout(() => {
      viewerRef.current?.search(findQuery).catch(() => {});
    }, 150);
    return () => window.clearTimeout(t);
  }, [findQuery, findOpen]);

  // Discover \include{...} chapters from the main file for Focus Mode (\includeonly).
  useEffect(() => {
    if (!project) return;
    const main = project.meta.mainFile;
    const update = (next: readonly string[]) => {
      setIncludes((prev) => prev.length === next.length && prev.every((s, i) => s === next[i]) ? prev : next);
    };
    const openTxt = currentSource(main);
    if (openTxt !== null) {
      update(extractIncludes(openTxt));
      return;
    }
    let cancelled = false;
    api.readText(project.path, main).then((txt) => {
      if (!cancelled) update(extractIncludes(txt));
    }).catch(() => { if (!cancelled) update([]); });
    return () => { cancelled = true; };
  }, [project?.path, project?.meta.mainFile, s.dirtyTick]);

  useEffect(() => {
    const v = viewerRef.current;
    if (v && compile.pdfData) v.load(compile.pdfData).catch((e) => s.toast(t("PDF display error: {error}", { error: errMsg(e) }), "error"));
    if (v && !compile.pdfData) v.clear();
  }, [compile.pdfVersion, project?.path]);

  useEffect(() => { viewerRef.current?.setDark(settings.pdf.darkMode); }, [settings.pdf.darkMode]);

  const sync = s.syncTarget;
  useEffect(() => {
    if (sync) viewerRef.current?.highlight(sync.rects, settings.pdf.highlightMs);
  }, [sync?.tick]);

  if (!project) return null;
  const r = compile.result;
  const meta = project.meta;
  const setZoom = (z: ZoomMode) => {
    viewerRef.current?.setZoom(z);
    s.setSettings({ pdf: { zoom: String(z) } });
  };
  const closeFind = () => {
    setFindOpen(false);
    setFindQuery("");
    viewerRef.current?.search("").catch(() => {});
  };
  const toggleFocusChapter = (ch: string) => {
    const cur = s.includeOnly ?? [];
    const next = cur.includes(ch) ? cur.filter((x) => x !== ch) : [...cur, ch];
    const resolved = next.length ? next : null;
    s.setIncludeOnly(resolved);
    s.runCompile({ includeOnly: resolved });
  };

  const compileMenu: MenuItem[] = [
    { heading: t("Auto compile") },
    { label: t("On"), checked: settings.compile.autoCompile, onClick: () => s.setSettings({ compile: { autoCompile: true } }) },
    { label: t("Off"), checked: !settings.compile.autoCompile, onClick: () => s.setSettings({ compile: { autoCompile: false } }) },
    { heading: t("Compile mode") },
    { label: t("Normal"), checked: !settings.compile.draftAuto, onClick: () => s.setSettings({ compile: { draftAuto: false } }) },
    { label: t("Fast [draft] for auto-compile"), checked: settings.compile.draftAuto, onClick: () => s.setSettings({ compile: { draftAuto: true } }) },
    { heading: t("Compile error handling") },
    { label: t("Stop on first error"), checked: settings.compile.haltOnError, onClick: () => s.setSettings({ compile: { haltOnError: true } }) },
    { label: t("Try to compile despite errors"), checked: !settings.compile.haltOnError, onClick: () => s.setSettings({ compile: { haltOnError: false } }) },
    { heading: t("Compiler") },
    ...["pdflatex", "xelatex", "lualatex", "latex"].map((e) => ({ label: ENGINE_LABEL[e], checked: meta.engine === e, onClick: () => s.updateMeta({ engine: e }).then(() => s.runCompile()) })),
    { heading: t("Focus mode (\\includeonly)") },
    ...(includes.length > 0
      ? [
          { label: t("All chapters"), checked: !s.includeOnly, onClick: () => { s.setIncludeOnly(null); s.runCompile({ includeOnly: null }); } },
          ...includes.map((ch) => ({
            label: ch,
            checked: !!s.includeOnly?.includes(ch),
            onClick: () => toggleFocusChapter(ch),
          })),
        ]
      : [{ label: t("No \\include{…} chapters in main file"), disabled: true }]),
    { divider: true },
    { label: t("Precompiled preamble cache"), checked: settings.compile.fastPreamble, onClick: () => s.setSettings({ compile: { fastPreamble: !settings.compile.fastPreamble } }) },
    { label: t("Recompile from scratch"), onClick: () => s.runCompile({ clean: true }) },
    { label: t("Clear cached files"), onClick: () => api.cleanBuild(project.path).then(() => s.toast(t("Build cache cleared."), "success")) },
    { label: t("Stop compilation"), keys: "Ctrl+.", disabled: !compile.running, onClick: () => s.stopCompile() },
  ];

  const errors = r?.errors ?? 0;
  const warnings = r?.warnings ?? 0;
  const stale = r && (r.status === "failure" || r.status === "timeout") && compile.pdfData;

  return (
    <div className="pdf-pane">
      <div className="pdf-toolbar">
        <div className={`recompile ${compile.running ? "running" : ""}`}>
          <button onClick={() => (compile.running ? s.stopCompile() : s.runCompile())} title={compile.running ? kbd(t("Stop (Ctrl+.)")) : kbd(t("Recompile (Ctrl+Enter)"))}>
            {compile.running ? <><span className="spinner" /> <span className="label">{compile.stage || t("Compiling…")}</span></> : <><RefreshCw size={15} /> <span className="label">{t("Recompile")}</span></>}
          </button>
          <MenuButton className="dd" label={<ChevronDown size={15} />} items={compileMenu} />
        </div>
        <button
          className={`btn ghost small ${rightView === "logs" ? "active" : ""}`}
          title={t("Logs and output files")}
          onClick={() => s.setRightView(rightView === "logs" ? "pdf" : "logs")}
        >
          <FileWarning size={15} />
          {errors > 0 && <span className="badge error">{errors}</span>}
          {warnings > 0 && <span className="badge warning">{warnings}</span>}
          {r && errors === 0 && warnings === 0 && <span className="muted tb-optional">{t("Logs")}</span>}
        </button>
        <button className="btn ghost icon small" title={t("Download PDF")} disabled={!compile.pdfPath} onClick={async () => {
          const dest = await saveDialog({ defaultPath: `${meta.name}.pdf`, filters: [{ name: "PDF", extensions: ["pdf"] }] });
          if (dest && compile.pdfPath) api.copyFileOut(compile.pdfPath, dest).then(() => s.toast(t("PDF saved."), "success")).catch((e) => s.toast(errMsg(e), "error"));
        }}><Download size={15} /></button>
        {/* Optional: the editor toolbar has the same button. */}
        <button className="btn ghost icon small tb-optional" title={kbd(t("Show current editor line in PDF (Ctrl+Alt+→)"))} onClick={() => {
          const v = getActiveView();
          const vf = getActiveViewFile();
          if (!v || !vf) return;
          s.syncToPdf(vf, currentLine(v.state));
        }}><ArrowLeft size={15} style={{ transform: "rotate(180deg)" }} /></button>
        <button
          className={`btn ghost icon small ${findOpen ? "active" : ""}`}
          title={kbd(t("Find in PDF (Ctrl+Shift+P)"))}
          disabled={!compile.pdfData}
          onClick={() => {
            if (findOpen) closeFind();
            else openFind();
          }}
        ><Search size={14} /></button>
        {s.includeOnly && (
          <span className="chip" style={{ color: "var(--accent)", cursor: "pointer" }} title={t("Focus mode active ({command}) — click to compile all chapters", { command: `\\includeonly{${s.includeOnly.join(",")}}` })} onClick={() => { s.setIncludeOnly(null); s.runCompile({ includeOnly: null }); }}>
            {t("Focus:")} {s.includeOnly.length === 1 ? s.includeOnly[0] : tn("{n} chapter", "{n} chapters", s.includeOnly.length)} ×
          </span>
        )}
        <div className="grow" />
        {r?.sandbox && !compile.running && <span className="faint" style={{ display: "inline-flex" }} title={t("Compiled in the sandbox")}><ShieldCheck size={14} /></span>}
        {r && !compile.running && (
          <span className="faint small tb-optional" title={r.passes.map((p) => `${p.label}: ${p.ms} ms`).join("\n") + `\n${t("preamble cache: {state}", { state: r.preambleCache })}`}>
            {(r.durationMs / 1000).toFixed(2)}s{r.preambleCache === "used" ? " ⚡" : ""}
          </span>
        )}
        <button className="btn ghost icon small" title={settings.pdf.darkMode ? t("Normal PDF colours") : t("Dark PDF")} onClick={() => s.setSettings({ pdf: { darkMode: !settings.pdf.darkMode } })}>{settings.pdf.darkMode ? <Sun size={15} /> : <Moon size={15} />}</button>
        <button className="btn ghost icon small" title={t("Previous page")} onClick={() => viewerRef.current?.goToPage(page.cur - 1)}><ChevronUp size={15} /></button>
        <button className="btn ghost icon small" title={t("Next page")} onClick={() => viewerRef.current?.goToPage(page.cur + 1)}><ChevronDown size={15} /></button>
        <input
          className="input"
          style={{ width: 42, height: 26, textAlign: "center", padding: 0 }}
          value={pageInput !== null ? pageInput : String(page.cur || "")}
          onFocus={() => setPageInput(String(page.cur || ""))}
          onChange={(e) => setPageInput(e.target.value.replace(/\D/g, ""))}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              const n = Number(pageInput);
              if (n >= 1) viewerRef.current?.goToPage(n);
              setPageInput(null);
            } else if (e.key === "Escape") {
              setPageInput(null);
            }
          }}
          onBlur={() => setPageInput(null)}
        />
        <span className="muted small" style={{ whiteSpace: "nowrap" }}>/ {page.total}</span>
        <button className="btn ghost icon small" title={t("Zoom out")} onClick={() => setZoom(Math.max(0.25, scale / 1.15))}><ZoomOut size={15} /></button>
        <MenuButton className="btn ghost small" align="right" label={`${Math.round(scale * 100)}%`} items={[
          { label: t("Fit to width"), onClick: () => setZoom("page-width") },
          { label: t("Fit to page"), onClick: () => setZoom("page-fit") },
          { divider: true },
          ...[0.5, 0.75, 1, 1.25, 1.5, 2, 3].map((z) => ({ label: `${z * 100}%`, onClick: () => setZoom(z) })),
        ]} />
        <button className="btn ghost icon small" title={t("Zoom in")} onClick={() => setZoom(Math.min(5, scale * 1.15))}><ZoomIn size={15} /></button>
        <button className="btn ghost icon small" title={t("Fit width")} onClick={() => setZoom("page-width")}><Maximize2 size={14} /></button>
      </div>
      {findOpen && rightView !== "logs" && (
        <div className="pdf-findbar">
          <Search size={14} className="muted" />
          <input
            ref={searchInputRef}
            className="input"
            style={{ height: 24, width: 220 }}
            placeholder={t("Find in PDF…")}
            value={findQuery}
            onChange={(e) => setFindQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") { e.preventDefault(); viewerRef.current?.nextMatch(e.shiftKey ? -1 : 1); }
              else if (e.key === "Escape") { e.preventDefault(); closeFind(); }
            }}
          />
          <span className="small muted" style={{ minWidth: 56 }}>
            {findQuery.trim() ? (findState.total ? `${findState.cur} / ${findState.total}` : t("No match")) : ""}
          </span>
          <button className="btn ghost icon small" title={kbd(t("Previous match (Shift+Enter)"))} disabled={!findState.total} onClick={() => viewerRef.current?.nextMatch(-1)}><ChevronUp size={14} /></button>
          <button className="btn ghost icon small" title={t("Next match (Enter)")} disabled={!findState.total} onClick={() => viewerRef.current?.nextMatch(1)}><ChevronDown size={14} /></button>
          <button className="btn ghost icon small" title={t("Close (Esc)")} onClick={closeFind}><X size={14} /></button>
        </div>
      )}
      <div style={{ flex: 1, position: "relative", display: rightView === "logs" ? "none" : "flex", flexDirection: "column", minHeight: 0 }}>
        {compile.running && <div className="pdf-progress" />}
        {stale && <div className="stale-banner" onClick={() => s.setRightView("logs")}>{t("This compile failed — showing the last successful PDF. Click to see why.")}</div>}
        <div className="pdf-scroll" ref={scrollRef} style={{ display: compile.pdfData ? undefined : "none" }} />
        {!compile.pdfData && (
          <div className="pdf-empty">
            {compile.running ? (
              <><span className="spinner" /><div>{compile.stage || t("Compiling…")}</div></>
            ) : r ? (
              <>
                <FileWarning size={36} color="var(--danger)" />
                <div style={{ fontSize: 15, fontWeight: 600 }}>{t("No PDF was produced.")}</div>
                <div className="muted">{errors > 0 ? tn("{n} error stopped the compile.", "{n} errors stopped the compile.", errors) : r.consoleTail.split("\n").slice(-3).join(" ")}</div>
                <button className="btn primary" onClick={() => s.setRightView("logs")}>{t("View logs and suggested fixes")}</button>
              </>
            ) : (
              <>
                <div className="muted">{tx("Press {keys} or Recompile to build the PDF.", { keys: <><span className="kbd">{IS_MAC ? "⌘" : "Ctrl"}</span>+<span className="kbd">{IS_MAC ? "↩" : "Enter"}</span></> })}</div>
                {!s.env?.tex && s.env && <button className="btn" onClick={() => s.setDialog({ kind: "setup", focus: "tex" })}><Square size={14} /> {t("Set up a TeX distribution")}</button>}
              </>
            )}
          </div>
        )}
      </div>
      {rightView === "logs" && <LogsPanel />}
    </div>
  );
}

function parseZoom(z: string): ZoomMode {
  if (z === "page-width" || z === "page-fit") return z;
  const n = Number(z);
  return Number.isFinite(n) && n > 0 ? n : "page-width";
}
