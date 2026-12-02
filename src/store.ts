// Global application state (zustand) and the main workflows: open project, edit/save, compile.
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  api, errMsg, type CompileOptions, type CompileResult, type EnvInfo, type FileNode, type ProjectInfo,
} from "./api";
import { defaultSettings, withDefaults, type Settings } from "./settings";
import { docs, flushDoc, flushAll, isDirty, closeDoc, reloadDocFromDisk } from "./docs";
import { clearIndex } from "./editor/projectIndex";

function setWindowTitle(title: string) {
  document.title = title;
  try {
    getCurrentWindow().setTitle(title).catch(() => {});
  } catch {
    // Non-Tauri browser preview
  }
}

export type SidePanel = "files" | "search" | "git" | "ai" | "packages" | "cite" | null;
export type Dialog =
  | null
  | { kind: "settings"; tab?: string }
  | { kind: "wordcount" }
  | { kind: "newProject"; mode?: string }
  | { kind: "templates" }
  | { kind: "compat" }
  | { kind: "share" }
  | { kind: "insertTable" }
  | { kind: "insertFigure" }
  | { kind: "shortcuts" }
  | { kind: "about" }
  | { kind: "missingPackage"; file: string }
  | { kind: "prompt"; title: string; label: string; value: string; onOk: (v: string) => void; okText?: string }
  | { kind: "confirm"; title: string; message: string; onOk: () => void; danger?: boolean; okText?: string }
  | { kind: "report"; title: string; intro: string; items: string[] }
  | { kind: "setup"; focus?: "tex" | "pandoc" };

export interface Toast { id: number; kind: "info" | "error" | "success"; text: string }

export interface CompileState {
  running: boolean;
  stage: string;
  result: CompileResult | null;
  pdfData: ArrayBuffer | null;
  pdfPath: string | null;
  pdfVersion: number;
  pending: boolean;
  lastStart: number;
  preambleCache: string;
  compiledDirtyTick: number;
}

interface Store {
  env: EnvInfo | null;
  settings: Settings;
  settingsLoaded: boolean;
  view: "dashboard" | "editor";
  project: ProjectInfo | null;
  tree: FileNode | null;
  openFiles: string[];
  activeFile: string | null;
  dirtyTick: number;
  sidePanel: SidePanel;
  rightView: "pdf" | "logs";
  showHistory: boolean;
  showSymbols: boolean;
  dialog: Dialog;
  toasts: Toast[];
  compile: CompileState;
  includeOnly: string[] | null;
  syncTarget: { rects: { page: number; x: number; y: number; w: number; h: number }[]; tick: number } | null;
  gotoTarget: { file: string; line: number; col?: number; tick: number } | null;
  cloud: { provider: string | null; conflicts: string[]; otherEditor: string | null } | null;

  init: () => Promise<void>;
  setSettings: (patch: Partial<Settings> | Record<string, any>) => Promise<void>;
  toast: (text: string, kind?: Toast["kind"]) => void;
  setDialog: (d: Dialog) => void;
  setSidePanel: (p: SidePanel) => void;
  setRightView: (v: "pdf" | "logs") => void;
  setIncludeOnly: (files: string[] | null) => void;

  openProject: (path: string) => Promise<void>;
  closeProject: () => Promise<void>;
  refreshTree: () => Promise<void>;
  updateMeta: (patch: Partial<ProjectInfo["meta"]>) => Promise<void>;
  openFile: (file: string, line?: number, col?: number) => Promise<void>;
  closeFile: (file: string) => void;
  markDirty: () => void;
  saveAll: () => Promise<void>;

  runCompile: (opts?: Partial<CompileOptions> & { auto?: boolean }) => Promise<void>;
  scheduleAutoCompile: () => void;
  stopCompile: () => Promise<void>;
  syncToPdf: (file: string, line: number) => Promise<void>;
}

let toastId = 1;
let autoTimer: number | undefined;
let listenersReady = false;
let compileSeq = 0;

export const useStore = create<Store>((set, get) => ({
  env: null,
  settings: defaultSettings,
  settingsLoaded: false,
  view: "dashboard",
  project: null,
  tree: null,
  openFiles: [],
  activeFile: null,
  dirtyTick: 0,
  sidePanel: "files",
  rightView: "pdf",
  showHistory: false,
  showSymbols: false,
  dialog: null,
  toasts: [],
  compile: { running: false, stage: "", result: null, pdfData: null, pdfPath: null, pdfVersion: 0, pending: false, lastStart: 0, preambleCache: "off", compiledDirtyTick: -1 },
  includeOnly: null,
  syncTarget: null,
  gotoTarget: null,
  cloud: null,

  init: async () => {
    const stored = await api.getSettings().catch(() => ({}));
    set({ settings: withDefaults(stored), settingsLoaded: true });
    api.envInfo().then((env) => set({ env })).catch((e) => get().toast(errMsg(e), "error"));
    api.warmLinter().catch(() => {});
    if (!listenersReady) {
      listenersReady = true;
      await listen<{ project: string; stage: string }>("compile-progress", (e) => {
        if (e.payload.project === get().project?.path) set((s) => ({ compile: { ...s.compile, stage: e.payload.stage } }));
      });
      await listen<{ root: string; paths: string[] }>("fs-changed", async (e) => {
        const p = get().project;
        if (!p || e.payload.root !== p.path) return;
        await get().refreshTree();
        let reloaded = false;
        for (const f of e.payload.paths) {
          if (docs.has(f)) {
            if (isDirty(f)) {
              get().toast(`${f} changed on disk (e.g. by Git or cloud sync) while you have unsaved edits. Your version is kept; check History to compare.`, "error");
            } else {
              await reloadDocFromDisk(p.path, f);
              reloaded = true;
            }
          }
        }
        if (reloaded) {
          get().toast("Files updated from disk.", "info");
          get().scheduleAutoCompile();
        }
      });
      await listen<{ ok: boolean; ms: number | null }>("preamble-cache", (e) => {
        set((s) => ({ compile: { ...s.compile, preambleCache: e.payload.ok ? "ready" : "incompatible" } }));
      });
    }
  },

  setSettings: async (patch) => {
    const merged = withDefaults(await api.patchSettings(patch));
    set({ settings: merged });
  },

  toast: (text, kind = "info") => {
    const id = toastId++;
    set((s) => ({ toasts: [...s.toasts, { id, kind, text }] }));
    window.setTimeout(() => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })), kind === "error" ? 9000 : 4000);
  },
  setDialog: (dialog) => set({ dialog }),
  setSidePanel: (p) => set((s) => ({ sidePanel: s.sidePanel === p ? null : p })),
  setRightView: (v) => set({ rightView: v }),
  setIncludeOnly: (files) => set({ includeOnly: files && files.length ? files : null }),

  openProject: async (path) => {
    try {
      window.clearTimeout(autoTimer);
      const prev = get().project;
      if (prev && prev.path !== path) {
        await get().saveAll();
        await api.cancelCompile(prev.path).catch(() => {});
        await api.closeProject(prev.path).catch(() => {});
      }
      const info = await api.openProject(path);
      for (const f of [...docs.keys()]) closeDoc(f);
      clearIndex();
      set({
        project: info, view: "editor", openFiles: [], activeFile: null, tree: null, showHistory: false,
        includeOnly: null, cloud: null, syncTarget: null, gotoTarget: null,
        compile: { running: false, stage: "", result: null, pdfData: null, pdfPath: null, pdfVersion: 0, pending: false, lastStart: 0, preambleCache: "off", compiledDirtyTick: -1 },
      });
      setWindowTitle(`${info.meta.name} — VellTeX`);
      await get().refreshTree();
      await get().openFile(info.meta.mainFile);
      get().runCompile();
      api.cloudStatus(info.path).then((c) =>
        set({ cloud: { provider: c.provider, conflicts: c.conflicts, otherEditor: c.otherEditor ? `${c.otherEditor.user} on ${c.otherEditor.host}` : null } }),
      ).catch(() => {});
    } catch (e) {
      get().toast(errMsg(e), "error");
    }
  },

  closeProject: async () => {
    window.clearTimeout(autoTimer);
    await get().saveAll();
    await get().stopCompile();
    const p = get().project;
    if (p) await api.closeProject(p.path).catch(() => {});
    for (const f of [...docs.keys()]) closeDoc(f);
    clearIndex();
    setWindowTitle("VellTeX");
    set({
      project: null, view: "dashboard", openFiles: [], activeFile: null, tree: null, cloud: null,
      showHistory: false, includeOnly: null, syncTarget: null, gotoTarget: null,
      compile: { running: false, stage: "", result: null, pdfData: null, pdfPath: null, pdfVersion: 0, pending: false, lastStart: 0, preambleCache: "off", compiledDirtyTick: -1 },
    });
  },

  refreshTree: async () => {
    const p = get().project;
    if (!p) return;
    try {
      set({ tree: await api.fileTree(p.path) });
    } catch (e) {
      get().toast(errMsg(e), "error");
    }
  },

  updateMeta: async (patch) => {
    const p = get().project;
    if (!p) return;
    const info = await api.updateProjectMeta(p.path, { ...p.meta, ...patch });
    set({ project: info });
  },

  openFile: async (file, line, col) => {
    const p = get().project;
    if (!p) return;
    set((s) => ({
      openFiles: s.openFiles.includes(file) ? s.openFiles : [...s.openFiles, file],
      activeFile: file,
      showHistory: false,
      gotoTarget: line ? { file, line, col, tick: Date.now() } : s.gotoTarget,
    }));
  },

  closeFile: (file) => {
    const p = get().project;
    if (p && isDirty(file)) flushDoc(p.path, file).catch(() => {});
    closeDoc(file);
    set((s) => {
      const openFiles = s.openFiles.filter((f) => f !== file);
      const activeFile = s.activeFile === file ? openFiles[openFiles.length - 1] ?? null : s.activeFile;
      return { openFiles, activeFile };
    });
  },

  markDirty: () => set((s) => ({ dirtyTick: s.dirtyTick + 1 })),

  saveAll: async () => {
    const p = get().project;
    if (!p) return;
    try {
      await flushAll(p.path);
      set((s) => ({ dirtyTick: s.dirtyTick + 1 }));
    } catch (e) {
      get().toast(`Save failed: ${errMsg(e)}`, "error");
    }
  },

  runCompile: async (opts) => {
    const { project, settings } = get();
    if (!project) return;
    const st = get().compile;
    if (st.running) {
      if (opts?.auto) {
        set((s) => ({ compile: { ...s.compile, pending: true } }));
        return;
      }
      // Explicit recompile while one is running: newest request wins (backend cancels the old one).
    }
    await get().saveAll();
    const compiledTick = get().dirtyTick;
    const meta = project.meta;
    const options: CompileOptions = {
      mainFile: meta.mainFile,
      engine: meta.engine,
      bibTool: meta.bibTool || "auto",
      haltOnError: settings.compile.haltOnError,
      draft: opts?.auto ? settings.compile.draftAuto : false,
      shellEscape: meta.shellEscape,
      fastPreamble: settings.compile.fastPreamble,
      includeOnly: get().includeOnly,
      maxPasses: settings.compile.maxPasses,
      timeoutSecs: settings.compile.timeoutSecs,
      clean: false,
      ...opts,
    };
    delete (options as any).auto;
    const my = ++compileSeq;
    set((s) => ({ compile: { ...s.compile, running: true, pending: false, stage: "Starting…", lastStart: Date.now() } }));
    try {
      const result = await api.compile(project.path, options);
      if (get().project?.path !== project.path || my !== compileSeq) return;
      if (result.status === "cancelled") {
        set((s) => ({ compile: { ...s.compile, running: false, stage: "" } }));
        return;
      }
      let pdfData = get().compile.pdfData;
      let pdfPath = get().compile.pdfPath;
      let pdfVersion = get().compile.pdfVersion;
      if (result.pdf) {
        pdfData = await api.readPdf(result.pdf);
        pdfPath = result.pdf;
        pdfVersion += 1;
      }
      set((s) => ({
        compile: { ...s.compile, running: false, stage: "", result, pdfData, pdfPath, pdfVersion, preambleCache: result.preambleCache, compiledDirtyTick: compiledTick },
        rightView: result.status === "failure" && !pdfData ? "logs" : s.rightView,
      }));
      const missing = result.entries.find((e) => e.missingFile);
      if (missing?.missingFile && result.status === "failure") {
        get().setDialog({ kind: "missingPackage", file: missing.missingFile });
      }
      if (settings.compile.syncAfterCompile && get().activeFile) {
        // forward sync is triggered by the editor (it knows the cursor line)
        window.dispatchEvent(new CustomEvent("vt-sync-forward"));
      }
    } catch (e) {
      if (my === compileSeq) set((s) => ({ compile: { ...s.compile, running: false, stage: "" } }));
      get().toast(errMsg(e), "error");
    } finally {
      if (my === compileSeq && get().compile.pending) {
        set((s) => ({ compile: { ...s.compile, pending: false } }));
        get().runCompile({ auto: true });
      }
    }
  },

  scheduleAutoCompile: () => {
    if (!get().settings.compile.autoCompile) return;
    window.clearTimeout(autoTimer);
    autoTimer = window.setTimeout(() => get().runCompile({ auto: true }), get().settings.compile.autoDelayMs);
  },

  stopCompile: async () => {
    const p = get().project;
    if (!p) return;
    await api.cancelCompile(p.path);
    set((s) => ({ compile: { ...s.compile, running: false, stage: "", pending: false } }));
  },

  syncToPdf: async (file, line) => {
    const { project, compile } = get();
    const r = compile.result;
    if (!project || !r?.synctex) return;
    try {
      const rects = await api.synctexForward(project.path, r.synctex, r.texCwd, file, line);
      if (rects.length) set({ syncTarget: { rects, tick: Date.now() } });
    } catch (e) {
      get().toast(errMsg(e), "error");
    }
  },
}));

export const ENGINE_LABEL: Record<string, string> = { pdflatex: "pdfLaTeX", xelatex: "XeLaTeX", lualatex: "LuaLaTeX", latex: "LaTeX (DVI)" };
