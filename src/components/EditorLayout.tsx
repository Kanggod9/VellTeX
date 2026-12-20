import { useEffect, useRef, useState } from "react";
import { LiveChip } from "./LivePanel";
import { save as saveDialog, open as openDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  Files, Search, GitBranch, Sparkles, Package, BookMarked, Settings as Gear, HelpCircle, History as HistoryIcon,
  Columns2, Share2, PanelLeft, FileText, Home,
} from "lucide-react";
import { undo, redo, selectAll } from "@codemirror/commands";
import { openSearchPanel } from "@codemirror/search";
import { useStore } from "../store";
import { api, errMsg } from "../api";
import { MenuButton, Splitter, type MenuItem } from "./ui";
import { pickFile, pickSavePath } from "../fileDialogs";
import { FilesPanel } from "./FileTree";
import EditorPane from "./EditorPane";
import PdfPane from "./PdfPane";
import SearchPanel from "./SearchPanel";
import GitPanel from "./GitPanel";
import AiPanel from "./AiPanel";
import PackagesPanel from "./PackagesPanel";
import CitePanel from "./CitePanel";
import { getActiveView, getActiveViewFile, wrapCommand, insertSnippet, wrapEnvironment } from "../editor/commands";
import { collabReadOnly, collabUndo } from "../collab";
import { kbd } from "../platform";
import { t, tn } from "../i18n";

export default function EditorLayout({ dark }: { dark: boolean }) {
  const s = useStore();
  const { project, settings, sidePanel } = s;
  const [sideW, setSideW] = useState(settings.layout.sidebarWidth);
  const [ratio, setRatio] = useState(settings.layout.editorRatio);
  const sideWRef = useRef(sideW);
  const ratioRef = useRef(ratio);
  sideWRef.current = sideW;
  ratioRef.current = ratio;
  const mode = settings.layout.mode;
  const workRef = useRef<HTMLDivElement>(null);

  // Global shortcuts that work outside the editor too.
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      // The editor's own keymap already handled it (Ctrl+Enter / Ctrl+S): don't run it twice.
      if (e.defaultPrevented) return;
      const mod = e.ctrlKey || e.metaKey;
      if (mod && e.key === "Enter") { e.preventDefault(); s.runCompile(); }
      else if (mod && e.key.toLowerCase() === "s") { e.preventDefault(); s.runCompile(); }
      else if (mod && e.shiftKey && e.key.toLowerCase() === "f") { e.preventDefault(); s.setSidePanel("search"); }
      else if (mod && e.key === ",") { e.preventDefault(); s.setDialog({ kind: "settings" }); }
      else if (mod && e.key === ".") { e.preventDefault(); s.stopCompile(); }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);

  // Heartbeat for the cloud-folder "someone else is editing" lock.
  useEffect(() => {
    if (!project) return;
    const timer = window.setInterval(() => {
      api.cloudStatus(project.path).then((c) =>
        useStore.getState().project?.path === project.path && useStore.setState({ cloud: { provider: c.provider, conflicts: c.conflicts, otherEditor: c.otherEditor ? { user: c.otherEditor.user, host: c.otherEditor.host } : null } }),
      ).catch(() => {});
    }, 60_000);
    return () => window.clearInterval(timer);
  }, [project?.path]);

  if (!project) return null;
  const backToProjects = () => s.closeProject().catch(e => s.toast(errMsg(e), "error"));
  const v = () => (getActiveViewFile() && !s.showHistory ? getActiveView() : null);
  const readOnly = collabReadOnly();
  const setLayout = (m: "split" | "editor" | "pdf") => s.setSettings({ layout: { mode: m } });

  const fileMenu: MenuItem[] = [
    { label: t("New file…"), disabled: readOnly, onClick: () => window.dispatchEvent(new CustomEvent("vt-new-file")) },
    { label: t("Upload files…"), disabled: readOnly, onClick: async () => {
      const files = await openDialog({ multiple: true, title: t("Add files to the project") });
      if (!files) return;
      try { await api.importPaths(project.path, "", (Array.isArray(files) ? files : [files]) as string[]); s.refreshTree(); } catch (e) { s.toast(errMsg(e), "error"); }
    } },
    { label: t("Import Word document as a .tex file…"), disabled: readOnly, onClick: async () => {
      const f = await pickFile({ title: t("Import a Word document into this project"), filters: [{ name: t("Word document"), extensions: ["docx", "docm"] }] });
      if (!f) return;
      s.toast(t("Converting the Word document to LaTeX…"));
      try {
        const { file, report } = await api.docxImportInto(project.path, f);
        await s.refreshTree();
        await s.openFile(file);
        s.setDialog({ kind: "report", title: t("Word document imported"), intro: t("Converted with {converter} into {file}.", { converter: report.converter, file }), items: report.warnings });
      } catch (e) { s.toast(errMsg(e), "error"); }
    } },
    { divider: true },
    { label: t("Download PDF…"), disabled: !s.compile.pdfPath, onClick: async () => {
      const dest = await saveDialog({ defaultPath: `${project.meta.name}.pdf`, filters: [{ name: "PDF", extensions: ["pdf"] }] });
      if (dest && s.compile.pdfPath) api.copyFileOut(s.compile.pdfPath, dest).then(() => s.toast(t("PDF saved."), "success")).catch((e) => s.toast(errMsg(e), "error"));
    } },
    { label: t("Download source (Overleaf zip)…"), onClick: async () => {
      const dest = await saveDialog({ defaultPath: `${project.meta.name}.zip`, filters: [{ name: "Zip", extensions: ["zip"] }] });
      if (dest) s.saveAll().then(() => api.exportZip(project.path, dest)).then((n) => s.toast(`${tn("Saved {n} file.", "Saved {n} files.", n)} ${t("Upload on Overleaf via New Project → Upload Project.")}`, "success")).catch((e) => s.toast(errMsg(e), "error"));
    } },
    { label: t("Download as Word (.docx)…"), onClick: async () => {
      const dest = await pickSavePath({ defaultPath: `${project.meta.name}.docx`, filters: [{ name: t("Word document"), extensions: ["docx"] }] });
      if (!dest) return;
      try {
        // Reference numbers come from the last compile's .aux files: recompile if missing or edited since last compile.
        const st = useStore.getState();
        const needsCompile = !st.compile.result || st.compile.result.status === "cancelled" || st.dirtyTick !== st.compile.compiledDirtyTick;
        await st.saveAll();
        if (needsCompile) {
          await st.runCompile();
        }
        s.toast(t("Exporting to Word…"));
        const report = await api.docxExport(project.path, dest);
        s.toast(t("Saved {file} ({converter}).", { file: dest.split(/[\\/]/).pop() ?? dest, converter: report.converter }), "success");
        if (report.warnings.length) {
          s.setDialog({ kind: "report", title: t("Word export notes"), intro: t("Exported with {converter}. Some content could not be carried over exactly:", { converter: report.converter }), items: report.warnings });
        }
      } catch (e) { s.toast(errMsg(e), "error"); }
    } },
    { label: t("Check Overleaf compatibility…"), onClick: () => s.setDialog({ kind: "compat" }) },
    { label: t("Save as template…"), onClick: () => s.setDialog({ kind: "prompt", title: t("Save as template"), label: t("Template name"), value: project.meta.name, onOk: (name) => s.saveAll().then(() => api.saveAsTemplate(project.path, name, "My templates", "")).then(() => s.toast(t("Template saved."), "success")).catch((e) => s.toast(errMsg(e), "error")) }) },
    { divider: true },
    { label: t("Word count"), onClick: () => s.setDialog({ kind: "wordcount" }) },
    { label: t("Show project folder"), onClick: () => api.openFolder(project.path).catch((e) => s.toast(errMsg(e), "error")) },
    { label: t("Project settings…"), onClick: () => s.setDialog({ kind: "settings", tab: "project" }) },
    { divider: true },
    { label: t("Back to projects"), onClick: backToProjects },
  ];
  const editMenu: MenuItem[] = [
    { label: t("Undo"), keys: "Ctrl+Z", onClick: () => { const f = getActiveViewFile(); if (f && collabUndo(project.path, f)) return; const x = v(); if (x) undo(x); } },
    { label: t("Redo"), keys: "Ctrl+Y", onClick: () => { const f = getActiveViewFile(); if (f && collabUndo(project.path, f, true)) return; const x = v(); if (x) redo(x); } },
    { divider: true },
    { label: t("Find / replace"), keys: "Ctrl+F", onClick: () => { const x = v(); if (x) openSearchPanel(x); } },
    { label: t("Search the project"), keys: "Ctrl+Shift+F", onClick: () => s.setSidePanel("search") },
    { label: t("Select all"), keys: "Ctrl+A", onClick: () => { const x = v(); if (x) selectAll(x); } },
  ];
  const insertMenu: MenuItem[] = [
    { label: t("Inline math  $…$"), onClick: () => { const x = v(); if (x) insertSnippet(x, "$${1:${SELECTION}}$"); } },
    { label: t("Display math  \\[…\\]"), onClick: () => { const x = v(); if (x) insertSnippet(x, "\\[\n\t${1:${SELECTION}}\n\\]"); } },
    { label: t("Numbered equation"), onClick: () => { const x = v(); if (x) insertSnippet(x, "\\begin{equation}\n\t${1}\n\t\\label{eq:${2}}\n\\end{equation}"); } },
    { divider: true },
    { label: t("Figure…"), onClick: () => s.setDialog({ kind: "insertFigure" }) },
    { label: t("Table…"), onClick: () => s.setDialog({ kind: "insertTable" }) },
    { label: t("Symbol palette"), onClick: () => useStore.setState({ showSymbols: !s.showSymbols }) },
    { divider: true },
    { label: t("Citation (search papers)…"), onClick: () => s.setSidePanel("cite") },
    { label: t("Cross-reference \\ref{}"), onClick: () => { const x = v(); if (x) insertSnippet(x, "\\ref{${1}}"); } },
    { label: t("Link \\href{}{}"), onClick: () => { const x = v(); if (x) insertSnippet(x, "\\href{${1:url}}{${2:${SELECTION}}}"); } },
    { label: t("Footnote"), onClick: () => { const x = v(); if (x) insertSnippet(x, "\\footnote{${1:${SELECTION}}}"); } },
  ];
  const viewMenu: MenuItem[] = [
    { label: t("Editor & PDF"), checked: mode === "split", onClick: () => setLayout("split") },
    { label: t("Editor only"), checked: mode === "editor", onClick: () => setLayout("editor") },
    { label: t("PDF only"), checked: mode === "pdf", onClick: () => setLayout("pdf") },
    { divider: true },
    { label: t("Visual editor (rich text)"), checked: settings.editor.visual, onClick: () => s.setSettings({ editor: { visual: !settings.editor.visual } }) },
    { label: t("Word wrap"), checked: settings.editor.wrap, onClick: () => s.setSettings({ editor: { wrap: !settings.editor.wrap } }) },
    { label: t("Line numbers"), checked: settings.editor.lineNumbers, onClick: () => s.setSettings({ editor: { lineNumbers: !settings.editor.lineNumbers } }) },
    { label: t("Dark PDF"), checked: settings.pdf.darkMode, onClick: () => s.setSettings({ pdf: { darkMode: !settings.pdf.darkMode } }) },
    { divider: true },
    { label: dark ? t("Light theme") : t("Dark theme"), onClick: () => s.setSettings({ theme: dark ? "light" : "dark" }) },
    { label: t("Zoom editor in"), keys: "", onClick: () => s.setSettings({ editor: { fontSize: settings.editor.fontSize + 1 } }) },
    { label: t("Zoom editor out"), onClick: () => s.setSettings({ editor: { fontSize: Math.max(9, settings.editor.fontSize - 1) } }) },
  ];
  const formatMenu: MenuItem[] = [
    { label: t("Bold"), keys: "Ctrl+B", onClick: () => { const x = v(); if (x) wrapCommand(x, "textbf"); } },
    { label: t("Italic"), keys: "Ctrl+I", onClick: () => { const x = v(); if (x) wrapCommand(x, "textit"); } },
    { label: t("Underline"), keys: "Ctrl+U", onClick: () => { const x = v(); if (x) wrapCommand(x, "underline"); } },
    { label: t("Monospace"), onClick: () => { const x = v(); if (x) wrapCommand(x, "texttt"); } },
    { label: t("Emphasis"), onClick: () => { const x = v(); if (x) wrapCommand(x, "emph"); } },
    { divider: true },
    { label: t("Bulleted list"), onClick: () => { const x = v(); if (x) wrapEnvironment(x, "itemize", true); } },
    { label: t("Numbered list"), onClick: () => { const x = v(); if (x) wrapEnvironment(x, "enumerate", true); } },
    { label: t("Center"), onClick: () => { const x = v(); if (x) wrapEnvironment(x, "center"); } },
    { divider: true },
    { label: t("Section"), onClick: () => { const x = v(); if (x) wrapCommand(x, "section"); } },
    { label: t("Subsection"), onClick: () => { const x = v(); if (x) wrapCommand(x, "subsection"); } },
  ];
  const helpMenu: MenuItem[] = [
    { label: t("Keyboard shortcuts"), onClick: () => s.setDialog({ kind: "shortcuts" }) },
    { label: t("LaTeX documentation (Overleaf Learn)"), onClick: () => openUrl("https://www.overleaf.com/learn") },
    { label: t("Find packages on CTAN"), onClick: () => openUrl("https://ctan.org") },
    { divider: true },
    { label: t("Set up TeX Live and Pandoc…"), onClick: () => s.setDialog({ kind: "setup" }) },
    { label: t("About VellTeX"), onClick: () => s.setDialog({ kind: "about" }) },
  ];

  const sidebar = sidePanel && mode !== "pdf";
  const showEditor = mode !== "pdf";
  const showPdf = mode !== "editor";
  const otherEditor = s.cloud?.otherEditor;

  return (
    <div className="app">
      <div className="topbar">
        <div className="logo" onClick={backToProjects} title={t("Back to projects")}>
          <img src="/logo.svg" alt="" />
        </div>
        <MenuButton label={t("File")} items={fileMenu} />
        <MenuButton label={t("Edit")} items={editMenu} />
        <MenuButton label={t("Insert")} items={insertMenu} />
        <MenuButton label={t("View")} items={viewMenu} />
        <MenuButton label={t("Format")} items={formatMenu} />
        <MenuButton label={t("Help")} items={helpMenu} />
        <div className="title" onClick={() => s.setDialog({ kind: "prompt", title: t("Rename project"), label: t("Project name"), value: project.meta.name, onOk: (name) => { if (name.trim()) s.updateMeta({ name: name.trim() }).catch((e) => s.toast(errMsg(e), "error")); } })}>
          {project.meta.name}
          {otherEditor && <span className="chip" style={{ marginLeft: 8, color: "var(--warn)" }}>{t("Also open by {who}", { who: t("{user} on {host}", otherEditor) })}</span>}
          {s.cloud?.conflicts.length ? <span className="chip" style={{ marginLeft: 8, color: "var(--danger)" }} title={s.cloud.conflicts.join("\n")}>{tn("{n} sync conflict file", "{n} sync conflict files", s.cloud.conflicts.length)}</span> : null}
        </div>
        <button className={`btn ghost small ${s.showHistory ? "active" : ""}`} onClick={() => useStore.setState({ showHistory: !s.showHistory })}><HistoryIcon size={15} /> {t("History")}</button>
        <MenuButton className="btn ghost small" align="right" label={<><Columns2 size={15} /> {t("Layout")}</>} items={[
          { label: t("Editor & PDF"), checked: mode === "split", onClick: () => setLayout("split") },
          { label: t("Editor only"), checked: mode === "editor", onClick: () => setLayout("editor") },
          { label: t("PDF only"), checked: mode === "pdf", onClick: () => setLayout("pdf") },
          { divider: true },
          { label: t("Toggle sidebar"), onClick: () => useStore.setState({ sidePanel: sidePanel ? null : "files" }) },
        ]} />
        <LiveChip />
        <button className="btn primary small" onClick={() => s.setDialog({ kind: "share" })}><Share2 size={14} /> {t("Share")}</button>
      </div>
      <div className="workspace" ref={workRef}>
        <div className="rail">
          <button className={sidePanel === "files" ? "active" : ""} title={t("Files & outline")} onClick={() => s.setSidePanel("files")}><Files size={19} /></button>
          <button className={sidePanel === "search" ? "active" : ""} title={kbd(t("Search project (Ctrl+Shift+F)"))} onClick={() => s.setSidePanel("search")}><Search size={19} /></button>
          <button className={sidePanel === "git" ? "active" : ""} title={t("Git / GitHub & cloud sync")} onClick={() => s.setSidePanel("git")}><GitBranch size={19} /></button>
          <button className={sidePanel === "cite" ? "active" : ""} title={t("Citations: search papers, insert BibTeX")} onClick={() => s.setSidePanel("cite")}><BookMarked size={19} /></button>
          <button className={sidePanel === "ai" ? "active" : ""} title={t("AI assistant")} onClick={() => s.setSidePanel("ai")}><Sparkles size={19} /></button>
          <button className={sidePanel === "packages" ? "active" : ""} title={t("TeX packages")} onClick={() => s.setSidePanel("packages")}><Package size={19} /></button>
          <div className="spacer" />
          <button title={t("Projects")} onClick={backToProjects}><Home size={19} /></button>
          <button title={t("Help & shortcuts")} onClick={() => s.setDialog({ kind: "shortcuts" })}><HelpCircle size={19} /></button>
          <button title={kbd(t("Settings (Ctrl+,)"))} onClick={() => s.setDialog({ kind: "settings" })}><Gear size={19} /></button>
        </div>
        {sidebar && (
          <>
            <div className="sidepanel" style={{ width: sideW }}>
              {sidePanel === "files" && <FilesPanel />}
              {sidePanel === "search" && <SearchPanel />}
              {sidePanel === "git" && <GitPanel />}
              {sidePanel === "ai" && <AiPanel />}
              {sidePanel === "packages" && <PackagesPanel />}
              {sidePanel === "cite" && <CitePanel />}
            </div>
            <Splitter
              onDrag={(dx) => setSideW((w) => {
                const next = Math.max(180, Math.min(640, w + dx));
                sideWRef.current = next;
                return next;
              })}
              onDone={() => s.setSettings({ layout: { sidebarWidth: Math.round(sideWRef.current) } })}
            />
          </>
        )}
        {showEditor && (
          <div style={{ flex: showPdf ? `${ratio} 1 0` : "1 1 0", minWidth: 280, display: "flex" }}>
            <EditorPane dark={dark} />
          </div>
        )}
        {showEditor && showPdf && (
          <Splitter
            onDrag={(dx) => {
              const w = workRef.current?.clientWidth ?? 1000;
              setRatio((r) => {
                const next = Math.max(0.2, Math.min(0.8, r + dx / Math.max(200, w - (sidebar ? sideWRef.current : 0) - 48)));
                ratioRef.current = next;
                return next;
              });
            }}
            onDone={() => s.setSettings({ layout: { editorRatio: Number(ratioRef.current.toFixed(3)) } })}
          />
        )}
        {showPdf && (
          <div style={{ flex: showEditor ? `${1 - ratio} 1 0` : "1 1 0", minWidth: 280, display: "flex" }}>
            <PdfPane />
          </div>
        )}
      </div>
    </div>
  );
}

export { PanelLeft, FileText };
