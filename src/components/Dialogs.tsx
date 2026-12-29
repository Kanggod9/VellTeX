import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { CheckCircle2, AlertTriangle, Info, Cloud, GitBranch, FileArchive, Package, Image as ImageIcon } from "lucide-react";
import { useStore, ENGINE_LABEL, type Dialog as D } from "../store";
import { api, errMsg, type CompatReport, type ProjectSandbox, type SandboxChoice, type TemplateInfo, type WordCount } from "../api";
import { Dialog, fmtBytes } from "./ui";
import { getActiveView, insertText } from "../editor/commands";
import { index } from "../editor/projectIndex";
import SetupDialog, { SandboxMode, SandboxModeHint, useSetupAutoPrompt } from "./SetupDialog";
import { EXE, keychain, joinPath, kbd, IS_MAC, cloudFolderLabels } from "../platform";
import { SPELL_DIALECTS, dialectLabel } from "../settings";
import { AgentSettings } from "../../agent/webview/AgentUi";
import { UpdateSettings } from "./Updates";
import { useUpdates } from "../updates";
import { LiveCollabCard, JoinDialog, DeletionsDialog } from "./LivePanel";
import { collabReadOnly, readOnlyMessage } from "../collab";
import { currentLocale, LANGUAGES, resolveLocale, t, tk, tn, tx } from "../i18n";

export default function Dialogs() {
  const dialog = useStore((s) => s.dialog);
  const setDialog = useStore((s) => s.setDialog);
  useSetupAutoPrompt();
  if (!dialog) return null;
  const close = () => setDialog(null);
  switch (dialog.kind) {
    case "settings": return <SettingsDialog tab={dialog.tab} onClose={close} />;
    case "wordcount": return <WordCountDialog onClose={close} />;
    case "newProject": return <NewProjectDialog onClose={close} />;
    case "templates": return <TemplatesDialog onClose={close} />;
    case "compat": return <CompatDialog onClose={close} />;
    case "share": return <ShareDialog onClose={close} />;
    case "join": return <JoinDialog onClose={close} />;
    case "collabDeletions": return <DeletionsDialog onClose={close} />;
    case "insertTable": return <InsertTableDialog onClose={close} />;
    case "insertFigure": return <InsertFigureDialog onClose={close} />;
    case "shortcuts": return <ShortcutsDialog onClose={close} />;
    case "about": return <AboutDialog onClose={close} />;
    case "missingPackage": return <MissingPackageDialog file={dialog.file} onClose={close} />;
    case "prompt": return <PromptDialog d={dialog} onClose={close} />;
    case "confirm": return <ConfirmDialog d={dialog} onClose={close} />;
    case "report": return <ReportDialog d={dialog} onClose={close} />;
    case "setup": return <SetupDialog focus={dialog.focus} onClose={close} />;
  }
}

/** Run `fn` with the latest props/state when the component unmounts (e.g. the dialog closed with Esc,
 *  where React never fires onBlur), so edits in progress are still saved. */
function useCommitOnUnmount(fn: () => void) {
  const ref = useRef(fn);
  ref.current = fn;
  useEffect(() => () => ref.current(), []);
}

function LinesTextarea({ values, rows, onCommit }: { values: string[]; rows: number; onCommit: (lines: string[]) => void }) {
  const joined = values.join("\n");
  const [text, setText] = useState(joined);
  useEffect(() => { setText(joined); }, [joined]);
  const commit = () => {
    const next = Array.from(new Set(text.split(/\r?\n/).map((x) => x.trim()).filter(Boolean)));
    if (next.join("\n") !== joined) onCommit(next);
  };
  useCommitOnUnmount(commit);
  return <textarea className="input" rows={rows} value={text} onChange={(e) => setText(e.target.value)} onBlur={commit} />;
}

/**
 * Text setting that keeps its own value while typing and saves on blur, Enter or dialog close.
 * (Saving on every keystroke round-trips through the backend; the field lags and drops characters.)
 */
function TextSetting({ value, onCommit, placeholder }: { value: string; onCommit: (v: string) => void; placeholder?: string }) {
  const [v, setV] = useState(value);
  useEffect(() => { setV(value); }, [value]);
  const commit = () => { if (v !== value) onCommit(v); };
  useCommitOnUnmount(commit);
  return <input className="input" placeholder={placeholder} value={v} onChange={(e) => setV(e.target.value)} onBlur={commit} onKeyDown={(e) => { if (e.key === "Enter") commit(); }} />;
}

/** Number setting: saved on blur/Enter/close; empty or out-of-range input reverts instead of saving 0. */
function NumberSetting({ value, onCommit, min, max, step }: { value: number; onCommit: (v: number) => void; min?: number; max?: number; step?: number }) {
  const [v, setV] = useState(String(value));
  useEffect(() => { setV(String(value)); }, [value]);
  const parse = () => {
    const n = Number(v);
    if (!v.trim() || !Number.isFinite(n) || (min !== undefined && n < min) || (max !== undefined && n > max)) return null;
    return n;
  };
  const commit = () => {
    const n = parse();
    if (n === null) setV(String(value));
    else if (n !== value) onCommit(n);
  };
  useCommitOnUnmount(() => { const n = parse(); if (n !== null && n !== value) onCommit(n); });
  return <input className="input" type="number" min={min} max={max} step={step} value={v} onChange={(e) => setV(e.target.value)} onBlur={commit} onKeyDown={(e) => { if (e.key === "Enter") commit(); }} />;
}

function PromptDialog({ d, onClose }: { d: Extract<D, { kind: "prompt" }>; onClose: () => void }) {
  const [v, setV] = useState(d.value);
  const ok = () => { onClose(); if (v.trim()) d.onOk(v); };
  return (
    <Dialog title={d.title} onClose={onClose} footer={<><button className="btn" onClick={onClose}>{t("Cancel")}</button><button className="btn primary" onClick={ok}>{d.okText ?? t("OK")}</button></>}>
      <div className="col">
        <label className="muted small">{d.label}</label>
        <input className="input" autoFocus value={v} onChange={(e) => setV(e.target.value)} onKeyDown={(e) => e.key === "Enter" && ok()} onFocus={(e) => e.target.select()} />
      </div>
    </Dialog>
  );
}

function ConfirmDialog({ d, onClose }: { d: Extract<D, { kind: "confirm" }>; onClose: () => void }) {
  return (
    <Dialog title={d.title} onClose={onClose} footer={<><button className="btn" onClick={onClose}>{t("Cancel")}</button><button className={`btn ${d.danger ? "danger" : "primary"}`} autoFocus onClick={() => { onClose(); d.onOk(); }}>{d.okText ?? t("OK")}</button></>}>
      <p style={{ margin: 0 }}>{d.message}</p>
    </Dialog>
  );
}

/** A short report with a list of notes (e.g. what a Word conversion could not carry over). */
function ReportDialog({ d, onClose }: { d: Extract<D, { kind: "report" }>; onClose: () => void }) {
  return (
    <Dialog title={d.title} onClose={onClose} footer={<button className="btn primary" autoFocus onClick={onClose}>{t("OK")}</button>}>
      <p style={{ marginTop: 0 }}>{d.intro}</p>
      {d.items.length > 0 && (
        <ul className="report-list" style={{ margin: 0, paddingLeft: 20, maxHeight: "50vh", overflow: "auto", userSelect: "text" }}>
          {d.items.map((x, i) => <li key={i} style={{ marginBottom: 4 }}>{x}</li>)}
        </ul>
      )}
    </Dialog>
  );
}

/** Settings → Word (.docx): which converter to use and where Pandoc is. */
function DocxSettings() {
  const s = useStore();
  const d = s.settings.docx;
  const [info, setInfo] = useState<{ pandocPath: string | null; pandocVersion: string | null } | null>(null);
  useEffect(() => {
    let alive = true;
    setInfo(null);
    api.docxTools()
      .then((res) => { if (alive) setInfo(res); })
      .catch(() => { if (alive) setInfo({ pandocPath: null, pandocVersion: null }); });
    return () => { alive = false; };
  }, [d.pandocPath]);
  return (
    <div className="form-grid">
      <label>{t("Converter")}</label>
      <select className="select" value={d.converter} onChange={(e) => s.setSettings({ docx: { converter: e.target.value } })}>
        <option value="auto">{t("Automatic: Pandoc when available, otherwise built-in")}</option>
        <option value="pandoc">Pandoc</option>
        <option value="builtin">{t("Built-in (no external tools)")}</option>
      </select>
      <label>Pandoc</label>
      <div className="small">
        {info === null ? <span className="spinner" /> : info.pandocPath && info.pandocVersion
          ? <><CheckCircle2 size={13} color="var(--accent)" /> {info.pandocVersion} <span className="faint mono">{info.pandocPath}</span></>
          : info.pandocPath
            ? <><AlertTriangle size={13} color="var(--warn)" /> {tx("Found at {path}, but it did not respond to {flag}. Word import and export will use the built-in converter.", { path: <span className="faint mono">{info.pandocPath}</span>, flag: <code>--version</code> })}</>
            : <><AlertTriangle size={13} color="var(--warn)" /> {t("Not found. Word import and export use the built-in converter.")}{" "}
                <button className="btn small" onClick={() => s.setDialog({ kind: "setup", focus: "pandoc" })}>{t("Install Pandoc…")}</button></>}
      </div>
      <label>{t("Pandoc location")}</label>
      <div className="row">
        <div className="grow"><TextSetting placeholder={t("Auto-detect (bundled copy, PATH, Program Files)")} value={d.pandocPath} onCommit={(v) => s.setSettings({ docx: { pandocPath: v.trim() } })} /></div>
        <button className="btn" onClick={async () => {
          const f = await openDialog({ title: t("Locate {file}", { file: `pandoc${EXE}` }), ...(EXE ? { filters: [{ name: "Pandoc", extensions: ["exe"] }] } : {}) });
          if (typeof f === "string") s.setSettings({ docx: { pandocPath: f } });
        }}>{t("Browse…")}</button>
      </div>
      <div />
      <div className="hint-text">
        {t("Pandoc (open source, pandoc.org) gives the most faithful results: Word equations become LaTeX math and back, and citations are formatted from your .bib files. The built-in converter needs no other software and handles text, headings, lists, tables, images, footnotes, links, equations and numbered citations. Export fills in figure, table and section numbers from the last compile and converts PDF figures to images, so compile before exporting.")}
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ settings

function SettingsDialog({ tab, onClose }: { tab?: string; onClose: () => void }) {
  const s = useStore();
  const st = s.settings;
  const [cur, setCur] = useState(tab ?? (s.project ? "editor" : "general"));
  useEffect(() => { if (tab) setCur(tab); }, [tab]);
  const set = s.setSettings;
  const tabs: [string, string][] = [
    ["general", t("General")], ["editor", t("Editor")], ["compile", t("Compiler")], ["lint", t("Spelling & checks")], ["pdf", t("PDF viewer")],
    ["ai", t("AI assistant")], ["agents", t("AI agents")], ["docx", t("Word (.docx)")], ["tex", t("TeX distribution")], ["updates", t("Updates")], ...(s.project ? [["project", t("This project")]] as [string, string][] : []),
  ];
  return (
    <Dialog title={t("Settings")} onClose={onClose} size="wide">
      <div className="settings" style={{ margin: "-16px -18px", height: "calc(100% + 32px)" }}>
        <div className="snav">{tabs.map(([k, l]) => <div key={k} className={cur === k ? "on" : ""} onClick={() => setCur(k)}>{l}</div>)}</div>
        <div className="sbody">
          {cur === "general" && <GeneralSettings />}
          {cur === "agents" && <AgentSettings />}
          {cur === "editor" && (
            <div className="form-grid">
              <label>{t("Theme")}</label>
              <select className="select" value={st.theme} onChange={(e) => set({ theme: e.target.value })}><option value="dark">{t("Dark")}</option><option value="light">{t("Light")}</option><option value="system">{t("Follow system")}</option></select>
              <label>{t("Font size")}</label>
              <NumberSetting min={9} max={32} value={st.editor.fontSize} onCommit={(n) => set({ editor: { fontSize: n } })} />
              <label>{t("Font family")}</label>
              <TextSetting value={st.editor.fontFamily} onCommit={(v) => set({ editor: { fontFamily: v } })} />
              <label>{t("Line height")}</label>
              <NumberSetting step={0.05} min={1} max={2.5} value={st.editor.lineHeight} onCommit={(n) => set({ editor: { lineHeight: n } })} />
              <label>{t("Keybindings")}</label>
              <select className="select" value={st.editor.keymap} onChange={(e) => set({ editor: { keymap: e.target.value } })}><option value="default">{t("Default")}</option><option value="vim">Vim</option></select>
              <label>{t("Math preview")}</label>
              <select className="select" value={st.editor.mathPreview} onChange={(e) => set({ editor: { mathPreview: e.target.value } })}><option value="cursor">{t("While the cursor is in math (instant)")}</option><option value="hover">{t("On mouse hover")}</option><option value="off">{t("Off")}</option></select>
              <label>{t("Indent width")}</label>
              <NumberSetting min={1} max={8} value={st.editor.indentUnit} onCommit={(n) => set({ editor: { indentUnit: n } })} />
              <label>{t("Autosave delay (ms)")}</label>
              <NumberSetting min={200} max={60000} step={100} value={st.editor.autoSaveMs} onCommit={(n) => set({ editor: { autoSaveMs: n } })} />
              <label>{t("Options")}</label>
              <div className="col">
                <label className="check"><input type="checkbox" checked={st.editor.autocomplete} onChange={(e) => set({ editor: { autocomplete: e.target.checked } })} /> {t("Auto-complete commands, environments, \\ref and \\cite keys")}</label>
                <label className="check"><input type="checkbox" checked={st.editor.autoCloseBrackets} onChange={(e) => set({ editor: { autoCloseBrackets: e.target.checked } })} /> {t("Auto-close brackets and $")}</label>
                <label className="check"><input type="checkbox" checked={st.editor.wrap} onChange={(e) => set({ editor: { wrap: e.target.checked } })} /> {t("Wrap long lines")}</label>
                <label className="check"><input type="checkbox" checked={st.editor.lineNumbers} onChange={(e) => set({ editor: { lineNumbers: e.target.checked } })} /> {t("Line numbers")}</label>
                <label className="check"><input type="checkbox" checked={st.editor.highlightActiveLine} onChange={(e) => set({ editor: { highlightActiveLine: e.target.checked } })} /> {t("Highlight the current line")}</label>
                <label className="check"><input type="checkbox" checked={st.editor.visual} onChange={(e) => set({ editor: { visual: e.target.checked } })} /> {t("Visual (rich text) mode")}</label>
              </div>
            </div>
          )}
          {cur === "compile" && (
            <div className="form-grid">
              <label>{t("Auto-compile")}</label>
              <label className="check"><input type="checkbox" checked={st.compile.autoCompile} onChange={(e) => set({ compile: { autoCompile: e.target.checked } })} /> {t("Recompile automatically when I stop typing (uses your own CPU — no limits)")}</label>
              <label>{t("Delay after typing (ms)")}</label>
              <NumberSetting min={200} max={60000} step={100} value={st.compile.autoDelayMs} onCommit={(n) => set({ compile: { autoDelayMs: n } })} />
              <label>{t("On errors")}</label>
              <select className="select" value={st.compile.haltOnError ? "halt" : "continue"} onChange={(e) => set({ compile: { haltOnError: e.target.value === "halt" } })}>
                <option value="continue">{t("Try to compile despite errors")}</option><option value="halt">{t("Stop on the first error")}</option>
              </select>
              <label>{t("Precompiled preamble")}</label>
              <label className="check"><input type="checkbox" checked={st.compile.fastPreamble} onChange={(e) => set({ compile: { fastPreamble: e.target.checked } })} /> {t("Cache the preamble as a format file (pdfLaTeX; much faster recompiles)")}</label>
              <label>{t("Fast draft for auto-compile")}</label>
              <label className="check"><input type="checkbox" checked={st.compile.draftAuto} onChange={(e) => set({ compile: { draftAuto: e.target.checked } })} /> {t("Single pass, images as boxes while typing (full compile on Recompile)")}</label>
              <label>{t("Max passes")}</label>
              <NumberSetting min={1} max={10} value={st.compile.maxPasses} onCommit={(n) => set({ compile: { maxPasses: n } })} />
              <label>{t("Timeout (seconds)")}</label>
              <NumberSetting min={10} max={3600} value={st.compile.timeoutSecs} onCommit={(n) => set({ compile: { timeoutSecs: n } })} />
              <label>{t("After compiling")}</label>
              <label className="check"><input type="checkbox" checked={st.compile.syncAfterCompile} onChange={(e) => set({ compile: { syncAfterCompile: e.target.checked } })} /> {t("Scroll the PDF to the cursor position")}</label>
              <div />
              <div className="hint-text">{t("GPU: TeX itself is a single-threaded CPU program and cannot run on a GPU. VellTeX uses the GPU for PDF rendering and the UI (WebView2 GPU rasterization), and speeds compilation up with a cached preamble, smart reruns and out-of-tree builds.")}</div>
            </div>
          )}
          {cur === "lint" && (
            <div className="form-grid">
              <label>{t("Checks while typing")}</label>
              <div className="col">
                <label className="check"><input type="checkbox" checked={st.lint.spelling} onChange={(e) => set({ lint: { spelling: e.target.checked } })} /> {t("Spelling (offline)")}</label>
                <label className="check"><input type="checkbox" checked={st.lint.grammar} onChange={(e) => set({ lint: { grammar: e.target.checked } })} /> {t("Grammar & style (offline, Harper)")}</label>
                <label className="check"><input type="checkbox" checked={st.lint.structure} onChange={(e) => set({ lint: { structure: e.target.checked } })} /> {t("LaTeX structure (braces, environments, math, quotes…)")}</label>
              </div>
              <label>{t("Language")}</label>
              <select className="select" value={st.lint.dialect} onChange={(e) => set({ lint: { dialect: e.target.value } })}>
                {SPELL_DIALECTS.map(([k]) => <option key={k} value={k}>{dialectLabel(k)}</option>)}
              </select>
              <div className="small faint" style={{ gridColumn: "2" }}>
                {t("Scientific terms, common abbreviations and units are built in, and the names and title words of each project's bibliography (.bib files, thebibliography) are accepted automatically.")}
              </div>
              <label>{t("Personal dictionary")}</label>
              <LinesTextarea rows={6} values={st.lint.userWords} onCommit={(userWords) => set({ lint: { userWords } })} />
              <label>{t("Ignored rules")}</label>
              <LinesTextarea rows={3} values={st.lint.disabledRules} onCommit={(disabledRules) => set({ lint: { disabledRules } })} />
            </div>
          )}
          {cur === "pdf" && (
            <div className="form-grid">
              <label>{t("Dark PDF")}</label>
              <label className="check"><input type="checkbox" checked={st.pdf.darkMode} onChange={(e) => set({ pdf: { darkMode: e.target.checked } })} /> {t("Invert PDF colours for night work")}</label>
              <label>{t("Default zoom")}</label>
              <select className="select" value={st.pdf.zoom} onChange={(e) => set({ pdf: { zoom: e.target.value } })}>
                <option value="page-width">{t("Fit width")}</option><option value="page-fit">{t("Fit page")}</option><option value="1">100%</option><option value="1.5">150%</option>
              </select>
              <div />
              <div className="hint-text">{kbd(t("Double-click a word in the PDF to select it in the source (SyncTeX). Use → in the editor toolbar (Ctrl+Alt+→) to jump from the source to the PDF."))}</div>
            </div>
          )}
          {cur === "ai" && <AiSettings />}
          {cur === "docx" && <DocxSettings />}
          {cur === "tex" && <TexSettings />}
          {cur === "project" && <ProjectSettings />}
          {cur === "updates" && <UpdateSettings />}
        </div>
      </div>
    </Dialog>
  );
}

function GeneralSettings() {
  const s = useStore();
  const current = s.settings.projectsRoot || s.env?.projectsRoot || "";
  const [rootInput, setRootInput] = useState(current);
  useEffect(() => { setRootInput(current); }, [current]);
  const commitRoot = async (val: string) => {
    const trimmed = val.trim();
    if (!trimmed || trimmed === s.settings.projectsRoot) return;
    await s.setSettings({ projectsRoot: trimmed });
    api.envInfo().then((env) => useStore.setState({ env }));
    window.dispatchEvent(new Event("vt-projects-changed"));
  };
  const systemLanguage = LANGUAGES.find((l) => l.code === resolveLocale("system"))?.name ?? "English";
  const selectedLang = LANGUAGES.some((l) => l.code === s.settings.language) ? s.settings.language : "system";
  return (
    <div className="form-grid">
      <label>{t("Interface language")}</label>
      <select className="select" value={selectedLang} onChange={(e) => s.setSettings({ language: e.target.value })}>
        <option value="system">{t("System default ({language})", { language: systemLanguage })}</option>
        {LANGUAGES.map((l) => <option key={l.code} value={l.code} lang={l.code}>{l.name}</option>)}
      </select>
      <label>{t("Projects folder")}</label>
      <div className="row">
        <input
          className="input grow"
          value={rootInput}
          onChange={(e) => setRootInput(e.target.value)}
          onBlur={() => commitRoot(rootInput)}
          onKeyDown={(e) => e.key === "Enter" && commitRoot(rootInput)}
        />
        <button className="btn" onClick={async () => { const d = await openDialog({ directory: true }); if (d) { setRootInput(d as string); await commitRoot(d as string); } }}>{t("Browse…")}</button>
      </div>
      <div />
      <div className="hint-text">{t("Put this inside OneDrive, Google Drive or Dropbox to sync every project automatically.")}</div>
      {s.env?.cloud.length ? (
        <>
          <label>{t("Detected cloud folders")}</label>
          <div className="col">
            {s.env.cloud.map((c) => (
              <div key={c.path} className="row">
                <Cloud size={14} /> <b>{c.provider}</b> <span className="faint grow">{c.path}</span>
                <button className="btn small" onClick={() => { s.setSettings({ projectsRoot: joinPath(c.path, "VellTeX Projects") }).then(() => { api.envInfo().then((env) => useStore.setState({ env })); window.dispatchEvent(new Event("vt-projects-changed")); }); }}>{t("Use")}</button>
              </div>
            ))}
          </div>
        </>
      ) : null}
      <label>{t("Build cache")}</label>
      <div className="row"><span className="faint grow small">{s.env?.buildRoot}</span><button className="btn small" onClick={() => s.env && api.openFolder(s.env.buildRoot).catch((e) => s.toast(errMsg(e), "error"))}>{t("Open")}</button></div>
    </div>
  );
}

/** Models offered per cloud provider: [id, label]. Ollama takes any local model name. */
const AI_MODELS: Record<string, [string, string][] | undefined> = {
  anthropic: [
    ["claude-opus-5-5", "Claude Opus 5.5 (default)"],
    ["claude-sonnet-5-5", "Claude Sonnet 5.5 (cheaper)"],
    ["claude-haiku-5-5", "Claude Haiku 5.5 (fastest, cheapest)"],
    ["claude-fable-5-2", "Claude Fable 5.2 (most capable)"],
  ],
  gemini: [
    ["gemini-4-neon", "Gemini 4 Neon (default: frontier intelligence, fast)"],
    ["gemini-4-carbon", "Gemini 4 Carbon (most capable reasoning)"],
    ["gemini-4-argon", "Gemini 4 Argon (efficient reasoning)"],
    ["gemini-4-hydrogen", "Gemini 4 Hydrogen (fastest, cheapest, free tier)"],
  ],
};
const DEFAULT_MODEL: Record<string, string> = { anthropic: "claude-opus-5-5", gemini: "gemini-4-neon", ollama: "llama3.1" };
const GEMINI_THREE_LEVEL_MODELS = new Set(["gemini-4-carbon", "gemini-4-argon"]);

function AiSettings() {
  const s = useStore();
  const a = s.settings.ai;
  const [key, setKey] = useState("");
  const [has, setHas] = useState<boolean | null>(null);
  const [keyChanges, setKeyChanges] = useState(0);
  const cloud = a.provider === "anthropic" || a.provider === "gemini";
  useEffect(() => {
    let alive = true;
    setKey("");
    setHas(null);
    if (cloud) {
      api.aiHasKey(a.provider)
        .then((ok) => { if (alive) setHas(ok); })
        .catch(() => { if (alive) setHas(false); });
    }
    return () => { alive = false; };
  }, [a.provider, cloud, keyChanges]);
  const models = AI_MODELS[a.provider];
  const validGeminiModel = a.provider === "gemini" && models?.some(([id]) => id === a.model) ? a.model : (DEFAULT_MODEL.gemini);
  const selectedModel = a.provider === "gemini" ? validGeminiModel : a.model;
  const allowXHigh = a.provider !== "gemini" || !GEMINI_THREE_LEVEL_MODELS.has(selectedModel);
  const effectiveEffort = !allowXHigh && (a.effort === "xhigh" || a.effort === "max") ? "high" : a.effort;
  const trimmedKey = key.trim();
  return (
    <div className="form-grid">
      <label>{t("Enable")}</label>
      <label className="check"><input type="checkbox" checked={a.enabled} onChange={(e) => s.setSettings({ ai: { enabled: e.target.checked } })} /> {t("AI assistant, \"Ask AI\" on errors, writing actions")}</label>
      <label>{t("Provider")}</label>
      <select
        className="select"
        value={a.provider}
        onChange={(e) => {
          const p = e.target.value;
          s.setSettings({ ai: { provider: p, model: DEFAULT_MODEL[p] ?? "", ...(p !== "ollama" ? { baseUrl: "" } : {}) } });
        }}
      >
        <option value="anthropic">{t("Anthropic Claude (cloud)")}</option>
        <option value="gemini">{t("Google Gemini (cloud)")}</option>
        <option value="ollama">{t("Local model via Ollama (offline, private)")}</option>
      </select>
      <label>{t("Model")}</label>
      {models ? (
        <select
          className="select"
          value={selectedModel}
          onChange={(e) => {
            const nextModel = e.target.value;
            const patch: Record<string, string> = { model: nextModel };
            if (a.provider === "gemini" && GEMINI_THREE_LEVEL_MODELS.has(nextModel) && (a.effort === "xhigh" || a.effort === "max")) {
              patch.effort = "high";
            }
            s.setSettings({ ai: patch });
          }}
        >
          {a.provider !== "gemini" && !models.some(([id]) => id === a.model) && <option value={a.model}>{a.model || t("(choose a model)")}</option>}
          {models.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
        </select>
      ) : (
        <TextSetting value={a.model} onCommit={(v) => s.setSettings({ ai: { model: v } })} />
      )}
      {cloud && (
        <>
          <label>{a.provider === "gemini" ? t("Thinking level") : t("Effort")}</label>
          <select className="select" value={effectiveEffort} onChange={(e) => s.setSettings({ ai: { effort: e.target.value } })}>
            <option value="low">{t("Low (fast)")}</option>
            <option value="medium">{t("Medium")}</option>
            <option value="high">{t("High")}</option>
            {allowXHigh && <option value="xhigh">{t("Extra high")}</option>}
          </select>
          {a.provider === "gemini" && (
            <>
              <div />
              <div className="hint-text">
                {allowXHigh
                  ? t("Supports Low, Medium, High and Extra high thinking levels.")
                  : t("Gemini 4 Carbon and Argon support Low, Medium and High thinking levels.")}
              </div>
            </>
          )}
          <label>{t("API key")}</label>
          <div className="row">
            <input className="input grow" type="password" placeholder={has ? t("•••••••• (key available)") : a.provider === "gemini" ? "AIza…" : "sk-ant-…"} value={key} onChange={(e) => setKey(e.target.value)} />
            <button
              className="btn"
              onClick={() =>
                api.aiSetKey(a.provider, trimmedKey)
                  .then(() => {
                    setKey("");
                    setKeyChanges(n => n + 1);
                    window.dispatchEvent(new Event("vt-ai-key-changed"));
                    s.toast(trimmedKey ? t("API key saved securely.") : t("Stored API key removed."), "success");
                  })
                  .catch((err) => s.toast(errMsg(err), "error"))
              }
            >
              {trimmedKey ? t("Save") : t("Remove")}
            </button>
          </div>
          <div />
          <div className="hint-text">
            {t("The key is stored in {keychain}, never in plain files, and is only sent to the provider's official HTTPS endpoint.", { keychain: keychain() })}{" "}
            {a.provider === "gemini"
              ? <>{t("Get one at aistudio.google.com (Gemini 4 Hydrogen has a free tier; Argon, Neon and Carbon need a paid plan).")}</>
              : <>{t("Get one at console.anthropic.com. Requests use server-side refusal fallback where the model supports it.")}</>}
          </div>
        </>
      )}
      {a.provider === "ollama" && (
        <>
          <label>{t("Server URL")}</label>
          <TextSetting placeholder="http://localhost:11434" value={a.baseUrl} onCommit={(v) => s.setSettings({ ai: { baseUrl: v } })} />
          <div />
          <div className="hint-text">{tx("Runs entirely on this PC (and can use your GPU). Install Ollama, then e.g. {cmd}.", { cmd: <code>ollama pull llama3.1</code> })}</div>
        </>
      )}
    </div>
  );
}

function TexSettings() {
  const s = useStore();
  const tex = s.env?.tex;
  const [bin, setBin] = useState(s.settings.tex.binDir);
  return (
    <div className="col" style={{ gap: 14 }}>
      {tex ? (
        <div className="env-card">
          <div className="row"><CheckCircle2 size={16} color="var(--accent)" /><b>{tex.name}</b>{tex.bundled && <span className="chip">{t("bundled")}</span>}</div>
          <div className="small faint" style={{ marginTop: 4 }}>{tex.versionLine}</div>
          <div className="small" style={{ marginTop: 6, overflowWrap: "anywhere" }}>{tex.binDir}</div>
          <div className="small muted" style={{ marginTop: 6 }}>{t("Tools: {list}", { list: Object.keys(tex.tools).join(", ") })}</div>
        </div>
      ) : (
        <div className="env-card">
          <div className="row"><AlertTriangle size={16} color="var(--warn)" /><b>{t("No TeX distribution found")}</b></div>
          <p className="small">{t("Install TeX Live (recommended, same as Overleaf) with one click, install it yourself, or point VellTeX at an existing installation.")}</p>
          <div className="row">
            <button className="btn primary" onClick={() => s.setDialog({ kind: "setup", focus: "tex" })}>{t("Install TeX Live…")}</button>
          </div>
        </div>
      )}
      <div className="row">
        <button className="btn" onClick={() => s.setDialog({ kind: "setup", focus: "tex" })}>{t("Install / detect…")}</button>
        <span className="small faint">{t("One-click TeX Live and Pandoc setup, or instructions for installing them yourself.")}</span>
      </div>
      <div className="form-grid">
        <label>{t("Compile in the sandbox")}</label>
        <div className="col" style={{ gap: 6 }}>
          <div className="row"><SandboxMode /><button className="btn" onClick={() => s.setDialog({ kind: "setup", focus: "docker" })}>{t("Accessories…")}</button></div>
          <SandboxModeHint />
        </div>
        <label>{t("Custom bin folder")}</label>
        <div className="row">
          <input className="input grow" placeholder={t("e.g. C:\\texlive\\2026\\bin\\windows (leave empty to auto-detect)")} value={bin} onChange={(e) => setBin(e.target.value)} />
          <button className="btn" onClick={async () => { const d = await openDialog({ directory: true }); if (d) setBin(d as string); }}>{t("Browse…")}</button>
        </div>
        <div />
        <div className="row">
          <button className="btn primary" onClick={async () => { await s.setSettings({ tex: { binDir: bin } }); const env = await api.envInfo(true); useStore.setState({ env }); s.toast(env.tex ? t("Using {name}", { name: env.tex.name }) : t("No TeX found there."), env.tex ? "success" : "error"); }}>{t("Detect again")}</button>
        </div>
      </div>
    </div>
  );
}

/** Where this project compiles. The backend keeps the decision outside the project's folder (src-tauri/src/trust.rs). */
function ProjectSandboxRow({ path }: { path: string }) {
  const toast = useStore((s) => s.toast);
  const [st, setSt] = useState<ProjectSandbox | null>(null);
  useEffect(() => {
    let alive = true;
    api.sandboxProject(path).then((r) => { if (alive) setSt(r); }).catch((e) => toast(errMsg(e), "error"));
    return () => { alive = false; };
  }, [path]);
  const follows = st?.mode === "always" || !st?.choice;
  return (
    <>
      <label>{t("Compile in")}</label>
      <select
        className="select"
        disabled={!st || st.mode === "always"}
        value={follows ? "" : st!.choice!}
        onChange={(e) => api.sandboxSetProject(path, (e.target.value || null) as SandboxChoice | null).then(setSt).catch((err) => toast(errMsg(err), "error"))}
      >
        <option value="">{follows && st ? t("Same as app setting ({value})", { value: st.decision.sandbox ? t("Sandbox (Docker)") : t("This computer") }) : t("Same as app setting")}</option>
        <option value="sandbox">{t("Sandbox (Docker)")}</option>
        <option value="local">{t("This computer (I trust this project)")}</option>
      </select>
    </>
  );
}

function ProjectSettings() {
  const s = useStore();
  const p = s.project;
  if (!p) return null;
  const texFiles = index.texFiles.length ? index.texFiles : [p.meta.mainFile];
  const saveMeta = (patch: Partial<typeof p.meta>) => s.updateMeta(patch).catch((e) => s.toast(errMsg(e), "error"));
  return (
    <div className="form-grid">
      <label>{t("Project name")}</label>
      <TextSetting value={p.meta.name} onCommit={(v) => { if (v.trim() && v.trim() !== p.meta.name) saveMeta({ name: v.trim() }); }} />
      <label>{t("Main document")}</label>
      <select className="select" value={p.meta.mainFile} onChange={(e) => saveMeta({ mainFile: e.target.value })}>{texFiles.map((f) => <option key={f}>{f}</option>)}</select>
      <label>{t("Compiler")}</label>
      <select className="select" value={p.meta.engine} onChange={(e) => saveMeta({ engine: e.target.value })}>
        {Object.entries(ENGINE_LABEL).map(([k, l]) => <option key={k} value={k}>{l}</option>)}
      </select>
      <label>{t("Bibliography tool")}</label>
      <select className="select" value={p.meta.bibTool} onChange={(e) => saveMeta({ bibTool: e.target.value })}>
        <option value="auto">{t("Automatic (detect BibTeX / Biber)")}</option><option value="bibtex">BibTeX</option><option value="biber">Biber</option><option value="none">{t("None")}</option>
      </select>
      <label>{t("Spell-check language")}</label>
      <select
        className="select"
        value={p.meta.spellLanguageChosen ? p.meta.spellLanguage : ""}
        onChange={(e) => saveMeta(e.target.value ? { spellLanguage: e.target.value, spellLanguageChosen: true } : { spellLanguage: "", spellLanguageChosen: false })}
      >
        <option value="">{t("Same as app setting ({value})", { value: dialectLabel(s.settings.lint.dialect) })}</option>
        {SPELL_DIALECTS.map(([k]) => <option key={k} value={k}>{dialectLabel(k)}</option>)}
      </select>
      <ProjectSandboxRow path={p.path} />
      <label>{t("Shell escape")}</label>
      <label className="check"><input type="checkbox" checked={p.meta.shellEscape} onChange={(e) => saveMeta({ shellEscape: e.target.checked })} /> {t("Allow -shell-escape (needed for minted, svg; Overleaf enables it)")}</label>
      <label>{t("Project dictionary")}</label>
      <LinesTextarea rows={4} values={p.meta.dictionary} onCommit={(dictionary) => saveMeta({ dictionary })} />
      <label>{t("Tags")}</label>
      <TextSetting value={p.meta.tags.join(", ")} onCommit={(v) => saveMeta({ tags: v.split(",").map((x) => x.trim()).filter(Boolean) })} />
    </div>
  );
}

// ------------------------------------------------------------------ word count

function WordCountDialog({ onClose }: { onClose: () => void }) {
  const { project, toast } = useStore();
  const [wc, setWc] = useState<WordCount | null>(null);
  useEffect(() => {
    if (!project) return;
    let alive = true;
    useStore.getState().saveAll()
      .catch(() => {})
      .then(() => api.wordCount(project.path, project.meta.mainFile))
      .then((res) => { if (alive) setWc(res); })
      .catch((e) => {
        if (!alive) return;
        toast(errMsg(e), "error");
        onClose();
      });
    return () => { alive = false; };
  }, []);
  return (
    <Dialog title={t("Word count")} onClose={onClose} footer={<button className="btn" onClick={onClose}>{t("Close")}</button>}>
      {!wc ? <div className="empty"><span className="spinner" /></div> : (
        <div className="col">
          <div className="form-grid" style={{ gridTemplateColumns: "1fr auto" }}>
            <b>{t("Total words")}</b><b style={{ fontSize: 18 }}>{(wc.words + wc.headerWords + wc.captionWords).toLocaleString(currentLocale())}</b>
            <span>{t("Words in text")}</span><span>{wc.words.toLocaleString(currentLocale())}</span>
            <span>{t("Words in headers")}</span><span>{wc.headerWords.toLocaleString(currentLocale())}</span>
            <span>{t("Words in captions")}</span><span>{wc.captionWords.toLocaleString(currentLocale())}</span>
            <span>{t("Headers / floats")}</span><span>{wc.headers} / {wc.floats}</span>
            <span>{t("Math (inline / display)")}</span><span>{wc.mathInline} / {wc.mathDisplay}</span>
            <span>{t("Characters")}</span><span>{wc.characters.toLocaleString(currentLocale())}</span>
          </div>
          {wc.sections.length > 0 && (
            <div style={{ maxHeight: 260, overflow: "auto", border: "1px solid var(--border)", borderRadius: 8 }}>
              {wc.sections.map((sec, i) => (
                <div key={i} className="row small" style={{ padding: "4px 10px", paddingLeft: 10 + sec.level * 12 }}>
                  <span className="grow">{sec.title}</span><span className="muted">{sec.words}</span>
                </div>
              ))}
            </div>
          )}
          <div className="faint small">{t("Counted files: {list}", { list: wc.files.join(", ") })}</div>
        </div>
      )}
    </Dialog>
  );
}

// ------------------------------------------------------------------ new project / templates

function NewProjectDialog({ onClose }: { onClose: () => void }) {
  const { openProject, toast } = useStore();
  const [name, setName] = useState(() => t("Untitled Project"));
  const create = async () => {
    onClose();
    try { const p = await api.createProject(name, "blank"); window.dispatchEvent(new Event("vt-projects-changed")); openProject(p.path); } catch (e) { toast(errMsg(e), "error"); }
  };
  return (
    <Dialog title={t("New blank project")} onClose={onClose} footer={<><button className="btn" onClick={onClose}>{t("Cancel")}</button><button className="btn primary" onClick={create}>{t("Create")}</button></>}>
      <input className="input" style={{ width: "100%" }} autoFocus value={name} onChange={(e) => setName(e.target.value)} onFocus={(e) => e.target.select()} onKeyDown={(e) => e.key === "Enter" && create()} />
    </Dialog>
  );
}

function TemplatesDialog({ onClose }: { onClose: () => void }) {
  const { openProject, toast } = useStore();
  const [list, setList] = useState<TemplateInfo[]>([]);
  const [cat, setCat] = useState("All");
  const [sel, setSel] = useState<TemplateInfo | null>(null);
  const [name, setName] = useState("");
  const [q, setQ] = useState("");
  const load = () => api.listTemplates().then(setList).catch((e) => toast(errMsg(e), "error"));
  useEffect(() => { load(); }, []);
  const cats = useMemo(() => ["All", ...Array.from(new Set(list.map((t) => t.category))).sort()], [list]);
  const shown = list.filter((t) => (cat === "All" || t.category === cat) && (!q || `${t.name} ${t.description} ${t.tags.join(" ")}`.toLowerCase().includes(q.toLowerCase())));
  const create = async (tpl: TemplateInfo | null = sel) => {
    if (!tpl) return;
    onClose();
    try {
      const p = await api.createProject(name || tpl.name, tpl.id);
      window.dispatchEvent(new Event("vt-projects-changed"));
      openProject(p.path);
    } catch (e) { toast(errMsg(e), "error"); }
  };
  return (
    <Dialog title={t("New project from a template")} onClose={onClose} size="wide" footer={
      <>
        <button className="btn" onClick={async () => {
          const f = await openDialog({ filters: [{ name: t("Template zip (e.g. downloaded from Overleaf's gallery)"), extensions: ["zip"] }] });
          if (f) api.importTemplateZip(f as string).then(() => { toast(t("Template imported into My templates."), "success"); load(); }).catch((e) => toast(errMsg(e), "error"));
        }}><FileArchive size={14} /> {t("Import template zip…")}</button>
        <div className="grow" />
        <input className="input" style={{ width: 260 }} placeholder={sel ? t("Project name ({template})", { template: sel.name }) : t("Project name")} value={name} onChange={(e) => setName(e.target.value)} />
        <button className="btn primary" disabled={!sel} onClick={() => create()}>{t("Create project")}</button>
      </>
    }>
      <div className="row" style={{ marginBottom: 12, flexWrap: "wrap" }}>
        <input className="input" style={{ width: 220 }} placeholder={t("Search templates…")} value={q} onChange={(e) => setQ(e.target.value)} />
        <div className="seg" style={{ flexWrap: "wrap" }}>{cats.map((c) => <button key={c} className={cat === c ? "on" : ""} onClick={() => setCat(c)}>{c === "All" ? t("All") : c}</button>)}</div>
      </div>
      <div className="tpl-grid">
        {shown.map((tp) => (
          <div key={tp.path} className={`tpl-card ${sel?.path === tp.path ? "sel" : ""}`} onClick={() => setSel(tp)} onDoubleClick={() => { setSel(tp); create(tp); }}>
            <div className="tn">{tp.name}</div>
            <div className="td">{tp.description}</div>
            <div className="row small"><span className="chip">{tp.category}</span><span className="chip">{ENGINE_LABEL[tp.engine] ?? tp.engine}</span>{tp.user && <span className="chip">{t("mine")}</span>}</div>
          </div>
        ))}
      </div>
      <p className="faint small" style={{ marginTop: 14 }}>{t("Publisher templates from Overleaf's gallery (e.g. MDPI, Springer Nature, Optica): download the template's zip, then use \"Import template zip\" or Projects → Import Overleaf / zip. Custom .cls files inside the zip are used automatically.")}</p>
    </Dialog>
  );
}

// ------------------------------------------------------------------ Overleaf compat / share

function CompatDialog({ onClose }: { onClose: () => void }) {
  const { project, toast } = useStore();
  const [r, setR] = useState<CompatReport | null>(null);
  useEffect(() => {
    if (!project) return;
    let alive = true;
    useStore.getState().saveAll()
      .catch(() => {})
      .then(() => api.compatCheck(project.path))
      .then((res) => { if (alive) setR(res); })
      .catch((e) => { if (alive) toast(errMsg(e), "error"); });
    return () => { alive = false; };
  }, []);
  return (
    <Dialog title={t("Overleaf compatibility check")} onClose={onClose} size="medium" footer={
      <>
        <button className="btn" onClick={async () => {
          const dest = await saveDialog({ defaultPath: `${project?.meta.name}.zip`, filters: [{ name: "Zip", extensions: ["zip"] }] });
          if (dest && project) useStore.getState().saveAll().then(() => api.exportZip(project.path, dest)).then((n) => toast(tn("Saved {n} file.", "Saved {n} files.", n), "success")).catch(e => toast(errMsg(e), "error"));
        }}><FileArchive size={14} /> {t("Download Overleaf zip")}</button>
        <button className="btn primary" onClick={onClose}>{t("Done")}</button>
      </>
    }>
      {!r ? <div className="empty"><span className="spinner" /></div> : (
        <div className="col">
          <div className="row small muted">{tx("{files} · {size} · Overleaf compiler setting: {compiler} · main document: {main}", { files: tn("{n} file", "{n} files", r.fileCount), size: fmtBytes(r.totalBytes), compiler: <b>{r.overleafCompilerSetting}</b>, main: <b>{r.mainFile}</b> })}</div>
          {r.issues.filter((i) => i.severity !== "info").length === 0 && <div className="row"><CheckCircle2 color="var(--accent)" size={18} /> <b>{t("No problems found — this project should compile on Overleaf as-is.")}</b></div>}
          {r.issues.map((i, k) => (
            <div key={k} className={`issue ${i.severity}`}>
              <div className="row">{i.severity === "error" ? <AlertTriangle size={14} color="var(--danger)" /> : i.severity === "warning" ? <AlertTriangle size={14} color="var(--warn)" /> : <Info size={14} color="var(--info)" />}<b>{i.message}</b></div>
              {i.file && <div className="small mono" style={{ color: "var(--accent)", cursor: "pointer" }} onClick={() => { onClose(); useStore.getState().openFile(i.file!, i.line ?? undefined); }}>{i.file}{i.line ? `:${i.line}` : ""}</div>}
              <div className="small muted">{i.fix}</div>
            </div>
          ))}
        </div>
      )}
    </Dialog>
  );
}

function ShareDialog({ onClose }: { onClose: () => void }) {
  const s = useStore();
  const p = s.project;
  const clouds = s.env?.cloud ?? [];
  const cloudLabels = cloudFolderLabels(clouds);
  const [cloudPath, setCloudPath] = useState<string | null>(null);
  if (!p) return null;
  const targetIdx = Math.max(0, clouds.findIndex((c) => c.path === cloudPath));
  const target = clouds[targetIdx];
  const targetLabel = cloudLabels[targetIdx];
  const copyToCloud = () => {
    if (!target) return;
    const dest = joinPath(target.path, "VellTeX Projects");
    s.setDialog({
      kind: "confirm", title: t("Copy the project to {provider}?", { provider: targetLabel }), okText: t("Copy"),
      message: t("A copy of “{name}” will be created in {folder} and opened. The original stays where it is.", { name: p.meta.name, folder: dest }),
      onOk: async () => {
        try { await s.saveAll(); const np = await api.moveProjectTo(p.path, dest, true); await s.closeProject(); s.openProject(np.path); } catch (e) { s.toast(errMsg(e), "error"); }
      },
    });
  };
  return (
    <Dialog title={t("Share & collaborate")} onClose={onClose} size="medium" footer={<button className="btn primary" onClick={onClose}>{t("Close")}</button>}>
      <div className="col" style={{ gap: 16 }}>
        <LiveCollabCard onClose={onClose} />
        <div className="env-card">
          <div className="row"><GitBranch size={16} /><b>{t("Git / GitHub")}</b>{p.isGit && <span className="chip">{t("enabled")}</span>}</div>
          <p className="small muted">{t("Version control with commits, pull/push and conflict resolution. Works with GitHub, GitLab, and Overleaf's Git integration (Overleaf premium: Menu → Integrations → Git gives a URL you can add as a remote).")}</p>
          <button className="btn" onClick={() => { onClose(); useStore.setState({ sidePanel: "git" }); }}>{t("Open the Git panel")}</button>
        </div>
        <div className="env-card">
          <div className="row"><Cloud size={16} /><b>{t("Cloud folder (OneDrive, Google Drive, Dropbox)")}</b>{s.cloud?.provider && <span className="chip">{s.cloud.provider}</span>}</div>
          <p className="small muted">{t("Share the folder with collaborators in your cloud app. VellTeX reloads files changed by sync, warns when someone else has the project open, and flags sync conflict copies.")}</p>
          {target ? (
            <div className="col" style={{ gap: 6 }}>
              {clouds.length > 1 && (
                <div className="row" style={{ flexWrap: "wrap" }}>
                  <label htmlFor="share-cloud-folder">{t("Cloud folder")}</label>
                  <select id="share-cloud-folder" className="select grow" value={target.path} onChange={(e) => setCloudPath(e.target.value)}>
                    {clouds.map((c, i) => <option key={c.path} value={c.path}>{cloudLabels[i]}</option>)}
                  </select>
                </div>
              )}
              <div className="small faint mono">{target.path}</div>
              <div className="row">
                <button className="btn" title={target.path} onClick={copyToCloud}>{t("Copy to {provider}", { provider: targetLabel })}</button>
              </div>
            </div>
          ) : (
            <span className="faint small">{t("No cloud sync folders detected on this PC.")}</span>
          )}
        </div>
        <div className="env-card">
          <div className="row"><FileArchive size={16} /><b>Overleaf</b></div>
          <p className="small muted">{t("Projects are plain folders, so they move to and from Overleaf unchanged. Download an Overleaf-ready zip (sources only) and upload it there, or import any Overleaf zip here.")}</p>
          <div className="row">
            <button className="btn" onClick={() => s.setDialog({ kind: "compat" })}>{t("Check compatibility & download zip")}</button>
            <button className="btn ghost" onClick={() => openUrl("https://www.overleaf.com/project")}>{t("Open Overleaf")}</button>
          </div>
        </div>
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ insert dialogs

function InsertTableDialog({ onClose }: { onClose: () => void }) {
  const [rows, setRows] = useState(3);
  const [cols, setCols] = useState(3);
  const [rowsText, setRowsText] = useState("3");
  const [colsText, setColsText] = useState("3");
  const [cells, setCells] = useState<string[][]>(() => Array.from({ length: 3 }, () => Array(3).fill("")));
  const [caption, setCaption] = useState("Caption");
  const [label, setLabel] = useState("tab:");
  const [align, setAlign] = useState("c");
  const [paste, setPaste] = useState("");
  const resize = (r: number, c: number) => {
    const cr = Math.max(1, Math.min(60, Math.floor(r)));
    const cc = Math.max(1, Math.min(20, Math.floor(c)));
    setRows(cr); setCols(cc);
    setRowsText(String(cr)); setColsText(String(cc));
    setCells((old) => Array.from({ length: cr }, (_, i) => Array.from({ length: cc }, (_, j) => old[i]?.[j] ?? "")));
  };
  const fromPaste = (t: string) => {
    setPaste(t);
    const lines = t.trim().split(/\r?\n/).filter(Boolean).slice(0, 60);
    if (!lines.length) return;
    const sep = lines[0].includes("\t") ? "\t" : lines[0].includes(";") ? ";" : ",";
    const data = lines.map((l) => l.split(sep).map((x) => x.trim()));
    const c = Math.max(1, Math.min(20, Math.max(...data.map((r) => r.length))));
    setRows(data.length); setCols(c);
    setRowsText(String(data.length)); setColsText(String(c));
    setCells(data.map((r) => Array.from({ length: c }, (_, j) => r[j] ?? "")));
  };
  const esc = (x: string) =>
    x
      .replace(/\\/g, "\\textbackslash{}")
      .replace(/([&%#_{}$])/g, "\\$1")
      .replace(/~/g, "\\textasciitilde{}")
      .replace(/\^/g, "\\textasciicircum{}");
  const insert = () => {
    if (collabReadOnly()) {
      useStore.getState().toast(readOnlyMessage(), "error");
      return onClose();
    }
    const v = getActiveView();
    if (!v) return onClose();
    const safeCols = Math.max(1, Math.min(20, cols));
    const body = cells.map((r, i) => "\t\t" + r.map(esc).join(" & ") + " \\\\" + (i === 0 ? "\n\t\t\\midrule" : "")).join("\n");
    const tex = `\\begin{table}[htbp]\n\t\\centering\n\t\\caption{${caption}}\n\t\\label{${label}}\n\t\\begin{tabular}{${align.repeat(safeCols)}}\n\t\t\\toprule\n${body}\n\t\t\\bottomrule\n\t\\end{tabular}\n\\end{table}\n`;
    const r = v.state.selection.main;
    v.dispatch({ changes: { from: r.from, to: r.to, insert: tex.replace(/\t/g, "  ") } });
    v.focus();
    onClose();
    useStore.getState().toast(t("Table inserted (uses booktabs — add \\usepackage{booktabs} if needed)."), "success");
  };
  return (
    <Dialog title={t("Insert table")} onClose={onClose} size="medium" footer={<><button className="btn" onClick={onClose}>{t("Cancel")}</button><button className="btn primary" onClick={insert}>{t("Insert")}</button></>}>
      <div className="col">
        <div className="row">
          <label>{t("Rows")}</label>
          <input
            className="input"
            type="number"
            min={1}
            max={60}
            style={{ width: 70 }}
            value={rowsText}
            onChange={(e) => {
              const raw = e.target.value;
              setRowsText(raw);
              const n = Number(raw);
              if (raw.trim() !== "" && Number.isFinite(n) && n >= 1) resize(n, cols);
            }}
            onBlur={() => setRowsText(String(rows))}
          />
          <label>{t("Columns")}</label>
          <input
            className="input"
            type="number"
            min={1}
            max={20}
            style={{ width: 70 }}
            value={colsText}
            onChange={(e) => {
              const raw = e.target.value;
              setColsText(raw);
              const n = Number(raw);
              if (raw.trim() !== "" && Number.isFinite(n) && n >= 1) resize(rows, n);
            }}
            onBlur={() => setColsText(String(cols))}
          />
          <label>{t("Alignment")}</label>
          <select className="select" value={align} onChange={(e) => setAlign(e.target.value)}><option value="l">{t("Left")}</option><option value="c">{t("Center")}</option><option value="r">{t("Right")}</option></select>
        </div>
        <textarea className="input" rows={2} placeholder={t("…or paste data from Excel / CSV here")} value={paste} onChange={(e) => fromPaste(e.target.value)} />
        <div style={{ maxHeight: 260, overflow: "auto" }}>
          <table className="table-editor" style={{ borderCollapse: "collapse", width: "100%" }}>
            <tbody>
              {cells.map((r, i) => (
                <tr key={i}>{r.map((c, j) => <td key={j}><input value={c} placeholder={i === 0 ? "Header" : ""} onChange={(e) => setCells((old) => old.map((rr, ii) => rr.map((cc, jj) => (ii === i && jj === j ? e.target.value : cc))))} /></td>)}</tr>
              ))}
            </tbody>
          </table>
        </div>
        <div className="row">
          <label>{t("Caption")}</label><input className="input grow" value={caption} onChange={(e) => setCaption(e.target.value)} />
          <label>{t("Label")}</label><input className="input" style={{ width: 160 }} value={label} onChange={(e) => setLabel(e.target.value)} />
        </div>
      </div>
    </Dialog>
  );
}

function InsertFigureDialog({ onClose }: { onClose: () => void }) {
  const s = useStore();
  const [, setIdxTick] = useState(0);
  const [file, setFile] = useState(index.images[0] ?? "");
  const [width, setWidth] = useState("0.8");
  const [caption, setCaption] = useState("Caption");
  const [label, setLabel] = useState("fig:");
  useEffect(() => {
    const fn = () => setIdxTick((t) => t + 1);
    window.addEventListener("vt-index-updated", fn);
    return () => window.removeEventListener("vt-index-updated", fn);
  }, []);
  const options = file && !index.images.includes(file) ? [file, ...index.images] : index.images;
  const effectiveFile = file || options[0] || "";
  const upload = async () => {
    if (collabReadOnly()) {
      s.toast(readOnlyMessage(), "error");
      return;
    }
    const f = await openDialog({ filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "pdf", "eps", "svg"] }] });
    if (!f || !s.project) return;
    try {
      const added = await api.importPaths(s.project.path, "figures", [f as string]);
      await s.refreshTree();
      if (added[0]) {
        setFile(added[0]);
        const base = added[0].split("/").pop()!.replace(/\.[^.]+$/, "");
        setLabel(`fig:${base}`);
      }
    } catch (e) { s.toast(errMsg(e), "error"); }
  };
  const insert = () => {
    if (collabReadOnly()) {
      s.toast(readOnlyMessage(), "error");
      return onClose();
    }
    const v = getActiveView();
    if (v && effectiveFile) {
      insertText(
        v,
        `\\begin{figure}[htbp]\n  \\centering\n  \\includegraphics[width=${width}\\linewidth]{${effectiveFile}}\n  \\caption{${caption}}\n  \\label{${label}}\n\\end{figure}\n`,
      );
    }
    onClose();
  };
  return (
    <Dialog title={t("Insert figure")} onClose={onClose} footer={<><button className="btn" onClick={onClose}>{t("Cancel")}</button><button className="btn primary" disabled={!effectiveFile} onClick={insert}>{t("Insert")}</button></>}>
      <div className="form-grid" style={{ gridTemplateColumns: "110px 1fr" }}>
        <label>{t("Image")}</label>
        <div className="row">
          <select className="select grow" value={effectiveFile} onChange={(e) => setFile(e.target.value)}>
            {!options.length && <option value="">{t("(no images in the project)")}</option>}
            {options.map((i) => <option key={i}>{i}</option>)}
          </select>
          <button className="btn" onClick={upload}><ImageIcon size={14} /> {t("Upload…")}</button>
        </div>
        <label>{t("Width")}</label>
        <select className="select" value={width} onChange={(e) => setWidth(e.target.value)}>{["0.3", "0.5", "0.6", "0.7", "0.8", "0.9", "1"].map((w) => <option key={w} value={w}>{t("{percent}% of the line width", { percent: Math.round(Number(w) * 100) })}</option>)}</select>
        <label>{t("Caption")}</label><input className="input" value={caption} onChange={(e) => setCaption(e.target.value)} />
        <label>{t("Label")}</label><input className="input" value={label} onChange={(e) => setLabel(e.target.value)} />
      </div>
    </Dialog>
  );
}

function MissingPackageDialog({ file, onClose }: { file: string; onClose: () => void }) {
  const s = useStore();
  const [pkgs, setPkgs] = useState<string[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const aliveRef = useRef(true);
  useEffect(() => {
    aliveRef.current = true;
    return () => { aliveRef.current = false; };
  }, []);
  useEffect(() => {
    let cancelled = false;
    setPkgs(null);
    setErr("");
    api.pkgProvides(file)
      .then((res) => { if (!cancelled) setPkgs(res); })
      .catch((e) => { if (!cancelled) { setErr(errMsg(e)); setPkgs([]); } });
    return () => { cancelled = true; };
  }, [file]);
  const install = async (name: string) => {
    setBusy(true);
    try {
      await api.pkgInstall([name]);
      s.toast(t("Installed {name}. Recompiling…", { name }), "success");
      if (aliveRef.current) onClose();
      s.runCompile();
    } catch (e) {
      if (aliveRef.current) setErr(errMsg(e));
    } finally {
      if (aliveRef.current) setBusy(false);
    }
  };
  return (
    <Dialog title={<><Package size={16} /> {t("Missing file: {file}", { file })}</>} onClose={onClose} footer={<button className="btn" onClick={onClose}>{t("Close")}</button>}>
      <div className="col">
        <p style={{ margin: 0 }}>{tx("LaTeX could not find {file}.", { file: <b className="mono">{file}</b> })}</p>
        {pkgs === null ? <span className="spinner" /> : pkgs.length ? (
          <>
            <div className="small muted">{t("It is provided by:")}</div>
            {pkgs.map((p) => <div key={p} className="row"><b className="grow">{p}</b><button className="btn primary small" disabled={busy} onClick={() => install(p)}>{busy ? <span className="spinner" /> : t("Install")}</button></div>)}
          </>
        ) : (
          <div className="small muted">{t("No package in the TeX Live repository provides this file. If it is a journal or university class/style file, download it and use Packages → Into project (keeps the project Overleaf-compatible).")}</div>
        )}
        {err && <div className="small" style={{ color: "var(--danger)", whiteSpace: "pre-wrap" }}>{err}</div>}
        <button className="btn small" onClick={() => { onClose(); useStore.setState({ sidePanel: "packages" }); }}>{t("Open the package manager")}</button>
      </div>
    </Dialog>
  );
}

function ShortcutsDialog({ onClose }: { onClose: () => void }) {
  // Written with Ctrl and converted by kbd() on macOS (Ctrl → ⌘); entries that differ on macOS are explicit.
  // Both columns are translated where shown: the key column only has words in a few entries.
  const rows: [string, string][] = ([
    ["Ctrl+Enter", tk("Recompile")], ["Ctrl+S", tk("Save & recompile")], ["Ctrl+.", tk("Stop compiling")], ["Ctrl+B / Ctrl+I / Ctrl+U", tk("Bold / italic / underline")],
    ["Ctrl+/", tk("Toggle comment")], ["Ctrl+F", tk("Find & replace in file")], ["Ctrl+Shift+F", tk("Search the project")], ["Ctrl+Shift+P", tk("Find in PDF")],
    [IS_MAC ? "⌃Space" : "Ctrl+Space", tk("Autocomplete")],
    ["Ctrl+Alt+→", tk("Show the cursor position in the PDF")], [tk("Double-click a word in the PDF"), tk("Select that word in the source")],
    [IS_MAC ? tk("⌘ + scroll, or pinch") : tk("Ctrl+Mouse wheel on PDF"), tk("Zoom PDF")],
    [IS_MAC ? "⌥⌘[ / ⌥⌘]" : "Ctrl+Shift+[ / ]", tk("Fold / unfold")], ["Ctrl+Click", tk("Add a cursor")], ["F8", tk("Next problem")], ["Ctrl+,", tk("Settings")],
  ] as [string, string][]).map(([k, d]) => [kbd(t(k)), t(d)]);
  return (
    <Dialog title={t("Keyboard shortcuts")} onClose={onClose} footer={<button className="btn" onClick={onClose}>{t("Close")}</button>}>
      <div className="form-grid" style={{ gridTemplateColumns: "220px 1fr" }}>
        {rows.map(([k, d]) => <Fragment key={k}><span><span className="kbd">{k}</span></span><span>{d}</span></Fragment>)}
      </div>
    </Dialog>
  );
}

function AboutDialog({ onClose }: { onClose: () => void }) {
  const env = useStore((s) => s.env);
  const setDialog = useStore((s) => s.setDialog);
  return (
    <Dialog title={t("About VellTeX")} onClose={onClose} footer={<><button className="btn" onClick={() => { setDialog({ kind: "settings", tab: "updates" }); void useUpdates.getState().check(false); }}>{t("Check for updates…")}</button><button className="btn" onClick={onClose}>{t("Close")}</button></>}>
      <div className="col">
        <div className="row"><img src="/logo.svg" width={40} alt="" /><div><b style={{ fontSize: 16 }}>VellTeX {env?.appVersion}</b><div className="muted small">{t("A fast, local, Overleaf-compatible LaTeX editor. Rust + Tauri.")}</div><div className="faint small">Copyright © 2026 VellTeX contributors · {t("MIT License")} · <a href="#" onClick={(e) => { e.preventDefault(); openUrl("https://github.com/Kanggod9/VellTeX"); }}>github.com/Kanggod9/VellTeX</a></div></div></div>
        <div className="small">{t("TeX:")} {env?.tex?.versionLine ?? t("not found")}</div>
        <div className="small faint">{t("Editor: CodeMirror 6 · PDF: pdf.js · Math preview: KaTeX · Grammar: Harper")}</div>
      </div>
    </Dialog>
  );
}
