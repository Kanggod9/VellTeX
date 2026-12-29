// Global application state (zustand) and the main workflows: open project, edit/save, compile.
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  api, errMsg, type CompileOptions, type CompileResult, type EnvInfo, type FileNode, type ProjectInfo,
} from "./api";
import { defaultSettings, withDefaults, type Settings } from "./settings";
import { docs, flushDoc, flushAll, isDirty, anyDirty, closeDoc, closeAllDocs, reloadDocFromDisk, currentText, replaceDocText } from "./docs";
import { attachCollab, collabApi, collabReadOnly, collabText, detachCollab, editShared, flushCollab, heldFile, isCollabActive, isCollabFile, samePath, useCollab } from "./collab";
import { clearIndex, reindexFromDisk, treeHasAll } from "./editor/projectIndex";
import { t } from "./i18n";

/** A compile stage from the backend ("pdfLaTeX (pass 2)", "makeindex"), in the interface language. */
const stageText = (stage: string) => {
  if (stage === "docker-permission") return t("Docker asks to share the folder: answer in its window");
  const m = /^(.*) \(pass (\d+)\)$/.exec(stage);
  return m ? t("{tool} (pass {n})", { tool: m[1], n: m[2] }) : stage;
};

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
  | { kind: "join" }
  | { kind: "collabDeletions" }
  | { kind: "insertTable" }
  | { kind: "insertFigure" }
  | { kind: "shortcuts" }
  | { kind: "about" }
  | { kind: "missingPackage"; file: string }
  | { kind: "prompt"; title: string; label: string; value: string; onOk: (v: string) => void; okText?: string }
  | { kind: "confirm"; title: string; message: string; onOk: () => void; danger?: boolean; okText?: string }
  | { kind: "report"; title: string; intro: string; items: string[] }
  | { kind: "setup"; focus?: "tex" | "pandoc" | "docker" };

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
  /** A jump request for the editor; with `len`, those characters from `col` on are selected. */
  gotoTarget: { file: string; line: number; col?: number; len?: number; tick: number } | null;
  cloud: { provider: string | null; conflicts: string[]; otherEditor: { user: string; host: string } | null } | null;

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
  openFile: (file: string, line?: number, col?: number, len?: number) => Promise<void>;
  closeFile: (file: string) => Promise<void>;
  markDirty: () => void;
  saveAll: () => Promise<void>;

  runCompile: (opts?: Partial<CompileOptions> & { auto?: boolean }) => Promise<CompileResult | undefined>;
  scheduleAutoCompile: () => void;
  stopCompile: () => Promise<void>;
  syncToPdf: (file: string, line: number) => Promise<void>;
}

/** Bind the open project to its live-collaboration session, if it is shared or joined. */
async function bindCollab(path: string): Promise<boolean> {
  const get = useStore.getState;
  return attachCollab(path, {
    filesWritten: (paths) => {
      if (get().project?.path !== path) return;
      // A file new to this computer joins the tree (the folder watcher does it too, a moment
      // later); for the others only the contents are new.
      if (!treeHasAll(get().tree, paths)) get().refreshTree();
      reindexFromDisk(path, paths);
      get().scheduleAutoCompile();
    },
    remoteEdit: () => {
      if (get().project?.path === path) get().scheduleAutoCompile();
    },
    fileShared: (file) => {
      if (get().project?.path !== path) return;
      const d = docs.get(file);
      const yt = collabText(path, file);
      if (!d || !yt || d.collabBound === yt) return;
      // The tab was opened (e.g. right after New File / Rename) before Rust ingested it into Y.Doc.
      // Preserve any local edits typed in the unbound state, then rebind the editor to Y.Text.
      const local = d.state ? d.state.doc.toString() : d.text;
      if (!collabReadOnly() && local !== yt.toString()) {
        try {
          editShared(path, file, [{ from: 0, to: yt.length, insert: local }]);
        } catch {
          // Read-only race: fall back to shared text.
        }
      }
      replaceDocText(file, yt.toString());
    },
    readOnlyChanged: (readOnly) => {
      if (get().project?.path !== path) return;
      if (readOnly) {
        // Start again from the shared document: edits typed just before the change were refused.
        rebindCollab()
          .then(() => get().toast(t("You are now a read-only member of this shared project."), "info"))
          .catch((e) => get().toast(t("Live collaboration: {error}", { error: errMsg(e) }), "error"));
      } else {
        rebuildCollabEditors();
        get().toast(t("You can edit this shared project again."), "success");
      }
    },
    notShared: (files) => {
      if (get().project?.path !== path) return;
      for (const f of files) get().toast(t("{file} is not shared: the project already has {shared}, which differs only in letter case or accents.", f), "info");
    },
    wiped: (detail) => {
      if (get().project?.path !== path) return;
      discardProject(path).then(() => get().setDialog({ kind: "report", title: t("Removed from the project"), intro: detail, items: [] }));
    },
  });
}

/** Close a shared project whose copy the host had deleted: unsaved changes are dropped and
 *  nothing is written to its folder (VellTeX deletes it a moment later). */
function discardProject(path: string) {
  const { getState: get, setState: set } = useStore;
  return changeProject(async () => {
    if (get().project?.path !== path) return;
    window.clearTimeout(autoTimer);
    ++compileSeq;
    await api.cancelCompile(path).catch(() => {});
    closeAllDocs();
    clearIndex();
    setWindowTitle("VellTeX");
    set({
      project: null, view: "dashboard", openFiles: [], activeFile: null, tree: null, cloud: null,
      dialog: null, showHistory: false, includeOnly: null, syncTarget: null, gotoTarget: null,
      compile: { running: false, stage: "", result: null, pdfData: null, pdfPath: null, pdfVersion: 0, pending: false, lastStart: 0, preambleCache: "off", compiledDirtyTick: -1 },
    });
    await api.closeProject(path).catch(() => {});
  });
}

/** Rebuild the editors of open shared files (e.g. to apply or lift read-only). */
export function rebuildCollabEditors() {
  const p = useStore.getState().project;
  if (!p) return;
  for (const f of [...docs.keys()]) {
    if (!isCollabFile(p.path, f)) continue;
    const t = currentText(f);
    if (t !== null) replaceDocText(f, t);
  }
}

/** After sharing starts or stops: rebind the session and rebuild open editors (bound to the
 *  shared text, or back to plain files). */
export async function rebindCollab(): Promise<void> {
  const p = useStore.getState().project;
  if (!p) return;
  await useStore.getState().saveAll();
  const snapshots = new Map<string, string>();
  for (const f of [...docs.keys()]) {
    const t = currentText(f);
    if (t !== null) snapshots.set(f, t);
  }
  await bindCollab(p.path);
  for (const f of [...docs.keys()]) {
    const t = currentText(f) ?? snapshots.get(f) ?? null;
    if (t !== null) replaceDocText(f, t);
  }
}

/** Stop sharing or leave a shared project cleanly, preserving background tabs' latest shared text
 *  and always rebinding open editors even if stopping fails. */
export async function stopCollabAndRebind(): Promise<void> {
  const p = useStore.getState().project;
  if (!p) return;
  await useStore.getState().saveAll();
  await flushCollab().catch(() => {});
  const snapshots = new Map<string, string>();
  for (const f of [...docs.keys()]) {
    const t = currentText(f);
    if (t !== null) snapshots.set(f, t);
  }
  detachCollab();
  try {
    await collabApi.stop(p.path, true);
  } finally {
    await bindCollab(p.path).catch(() => {});
    for (const [f, text] of snapshots) {
      if (docs.has(f)) replaceDocText(f, collabText(p.path, f)?.toString() ?? text);
    }
  }
}

/** Pause live collaboration when its project is closed (it resumes when the project is opened). */
async function leaveCollab(path: string) {
  if (!isCollabActive(path)) return;
  await flushCollab().catch(() => {});
  detachCollab();
  await collabApi.stop(path, false).catch(() => {});
}

let toastId = 1;
let autoTimer: number | undefined;
let listenersReady = false;
let compileSeq = 0;

// The backend watches one project at a time. A second open/close must wait until the
// previous transition has committed its documents and finished changing the watcher.
let transition = Promise.resolve();
let metaChain: Promise<void> = Promise.resolve();
let gotoSeq = 1;
let syncSeq = 1;
function changeProject(action: () => Promise<void>) {
  const next = transition.then(action);
  transition = next.catch(() => {});
  return next;
}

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
      await getCurrentWindow().onCloseRequested(async event => {
        try {
          await get().saveAll();
        } catch {
          event.preventDefault();
        }
      });
      await listen<{ project: string; stage: string }>("compile-progress", (e) => {
        if (e.payload.project === get().project?.path) set((s) => ({ compile: { ...s.compile, stage: stageText(e.payload.stage) } }));
      });
      await listen<{ root: string; paths: string[] }>("fs-changed", async (e) => {
        const p = get().project;
        // The same folder may be spelled differently (the watcher keeps the spelling it started with).
        if (!p || !samePath(e.payload.root, p.path)) return;
        await get().refreshTree();
        if (get().project?.path !== p.path) return;
        reindexFromDisk(p.path, e.payload.paths);
        let reloaded = false;
        for (const f of e.payload.paths) {
          if (get().project?.path !== p.path) return;
          if (docs.has(f)) {
            // Shared files are written by the collaboration backend from the shared document,
            // which the editor already shows.
            if (isCollabFile(p.path, f)) continue;
            if (isDirty(f)) {
              get().toast(t("{file} changed on disk (e.g. by Git or cloud sync) while you have unsaved edits. Your version is kept; check History to compare.", { file: f }), "error");
            } else {
              try {
                if (await reloadDocFromDisk(p.path, f)) reloaded = true;
              } catch {
                // File may have been deleted or become temporarily unreadable externally; continue batch.
              }
            }
          }
        }
        if (reloaded && get().project?.path === p.path) {
          get().markDirty();
          get().toast(t("Files updated from disk."), "info");
          get().scheduleAutoCompile();
        }
      });
      await listen<{ project?: string; ok: boolean; ms: number | null }>("preamble-cache", (e) => {
        if (!e.payload.project || e.payload.project === get().project?.path) {
          set((s) => ({ compile: { ...s.compile, preambleCache: e.payload.ok ? "ready" : "incompatible" } }));
        }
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

  openProject: (path) => changeProject(async () => {
    try {
      const prev = get().project;
      const normP = (x: string) => x.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
      if (prev && normP(prev.path) === normP(path)) return;
      window.clearTimeout(autoTimer);
      if (prev) {
        await get().saveAll();
        await api.cancelCompile(prev.path).catch(() => {});
        await leaveCollab(prev.path);
        await api.closeProject(prev.path).catch(() => {});
      }
      let info: ProjectInfo;
      try {
        info = await api.openProject(path);
        // The old editor is still interactive while the new folder is opening.
        if (prev) await get().saveAll();
      } catch (error) {
        if (prev) {
          await api.openProject(prev.path).catch(() => {});
          await bindCollab(prev.path).catch(() => {});
          rebuildCollabEditors();
        }
        throw error;
      }
      window.clearTimeout(autoTimer);
      ++compileSeq;
      closeAllDocs();
      clearIndex();
      set({
        project: info, view: "editor", openFiles: [], activeFile: null, tree: null, showHistory: false,
        includeOnly: null, cloud: null, syncTarget: null, gotoTarget: null,
        compile: { running: false, stage: "", result: null, pdfData: null, pdfPath: null, pdfVersion: 0, pending: false, lastStart: 0, preambleCache: "off", compiledDirtyTick: -1 },
      });
      setWindowTitle(`${info.meta.name} — VellTeX`);
      // A shared or joined project reconnects to its collaborators.
      await bindCollab(info.path).catch((e) => get().toast(t("Live collaboration: {error}", { error: errMsg(e) }), "error"));
      // Files deleted here while VellTeX was closed still exist for collaborators: ask what to do.
      if (useCollab.getState().status?.pendingDeletions.length && !get().dialog) set({ dialog: { kind: "collabDeletions" } });
      await get().refreshTree();
      if (get().project?.path !== info.path) return;
      await get().openFile(info.meta.mainFile);
      get().runCompile();
      api.cloudStatus(info.path).then((c) =>
        get().project?.path === info.path && set({ cloud: { provider: c.provider, conflicts: c.conflicts, otherEditor: c.otherEditor ? { user: c.otherEditor.user, host: c.otherEditor.host } : null } }),
      ).catch(() => {});
    } catch (e) {
      get().toast(errMsg(e), "error");
    }
  }),

  closeProject: () => changeProject(async () => {
    window.clearTimeout(autoTimer);
    await get().saveAll();
    await get().stopCompile();
    const p = get().project;
    await get().saveAll();
    window.clearTimeout(autoTimer);
    closeAllDocs();
    clearIndex();
    setWindowTitle("VellTeX");
    if (p) await leaveCollab(p.path);
    set({
      project: null, view: "dashboard", openFiles: [], activeFile: null, tree: null, cloud: null,
      dialog: null, showHistory: false, includeOnly: null, syncTarget: null, gotoTarget: null,
      compile: { running: false, stage: "", result: null, pdfData: null, pdfPath: null, pdfVersion: 0, pending: false, lastStart: 0, preambleCache: "off", compiledDirtyTick: -1 },
    });
    if (p) await api.closeProject(p.path);
  }),

  refreshTree: async () => {
    const p = get().project;
    if (!p) return;
    try {
      const tree = await api.fileTree(p.path);
      if (get().project?.path === p.path) set({ tree });
    } catch (e) {
      get().toast(errMsg(e), "error");
    }
  },

  updateMeta: (patch) => {
    const run = metaChain.catch(() => {}).then(async () => {
      const p = get().project;
      if (!p) return;
      const info = await api.updateProjectMeta(p.path, { ...p.meta, ...patch });
      if (get().project?.path === p.path) {
        set({ project: info });
        if (patch.name !== undefined) setWindowTitle(`${info.meta.name} — VellTeX`);
      }
    });
    metaChain = run;
    return run;
  },

  openFile: async (file, line, col, len) => {
    const p = get().project;
    if (!p) return;
    set((s) => ({
      openFiles: s.openFiles.includes(file) ? s.openFiles : [...s.openFiles, file],
      activeFile: file,
      showHistory: false,
      gotoTarget: line ? { file, line, col, len, tick: ++gotoSeq } : null,
    }));
  },

  closeFile: async (file) => {
    const p = get().project;
    const doc = docs.get(file);
    if (p && doc) {
      do {
        try {
          await flushDoc(p.path, file);
        } catch (e) {
          get().toast(t("Save failed: {error}", { error: errMsg(e) }), "error");
          throw e;
        }
        if (docs.get(file) !== doc || get().project?.path !== p.path) return;
      } while (isDirty(file));
    }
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
      const dirty = anyDirty();
      await flushAll(p.path);
      await flushCollab();
      if (dirty) set((s) => ({ dirtyTick: s.dirtyTick + 1 }));
    } catch (e) {
      get().toast(t("Save failed: {error}", { error: errMsg(e) }), "error");
      throw e;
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
    const my = ++compileSeq;
    window.clearTimeout(autoTimer);
    set((s) => ({ compile: { ...s.compile, running: true, pending: false, stage: t("Saving…"), lastStart: Date.now() } }));
    try {
      await get().saveAll();
    } catch {
      if (my === compileSeq) set((s) => ({ compile: { ...s.compile, running: false, pending: false, stage: "" } }));
      return;
    }
    if (my !== compileSeq || get().project?.path !== project.path) return;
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
    set((s) => ({ compile: { ...s.compile, pending: false, stage: t("Starting…") } }));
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
        try {
          pdfData = await api.readPdf(result.pdf);
          pdfPath = result.pdf;
          pdfVersion += 1;
        } catch (error) {
          if (my === compileSeq) get().toast(errMsg(error), "error");
        }
        if (my !== compileSeq || get().project?.path !== project.path) return;
      }
      set((s) => ({
        compile: { ...s.compile, running: false, stage: "", result, pdfData, pdfPath, pdfVersion, preambleCache: result.preambleCache, compiledDirtyTick: compiledTick },
        rightView: result.status === "failure" && !pdfData ? "logs" : s.rightView,
      }));
      // A shared file deleted here while VellTeX was closed is a decision to make (restore it or
      // delete it for everyone), not a package to install; and no dialog the user has open is replaced.
      const held = useCollab.getState().status?.pendingDeletions ?? [];
      const missing = result.entries.find((e) => e.missingFile && !heldFile(e.missingFile, held));
      // Packages are installed into the TeX Live of this computer, which would not help the sandbox.
      if (missing?.missingFile && result.status === "failure" && !result.sandbox && !get().dialog) {
        get().setDialog({ kind: "missingPackage", file: missing.missingFile });
      }
      if (settings.compile.syncAfterCompile && get().activeFile) {
        // forward sync is triggered by the editor (it knows the cursor line)
        window.dispatchEvent(new CustomEvent("vt-sync-forward"));
      }
      return result;
    } catch (e) {
      if (my !== compileSeq) return;
      set((s) => ({ compile: { ...s.compile, running: false, stage: "" } }));
      get().toast(errMsg(e), "error");
      // The sandbox is not set up: show what is missing (after an explicit compile only).
      if (/^Sandbox: .*Accessories/s.test(errMsg(e)) && !opts?.auto && !get().dialog) get().setDialog({ kind: "setup", focus: "docker" });
      return undefined;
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
    window.clearTimeout(autoTimer);
    const stopping = ++compileSeq;
    try {
      await api.cancelCompile(p.path);
    } finally {
      if (stopping === compileSeq) set((s) => ({ compile: { ...s.compile, running: false, stage: "", pending: false } }));
    }
  },

  syncToPdf: async (file, line) => {
    const { project, compile } = get();
    const r = compile.result;
    if (!project || !r?.synctex) return;
    const projPath = project.path;
    try {
      const rects = await api.synctexForward(projPath, r.synctex, r.texCwd, file, line);
      if (get().project?.path !== projPath) return;
      if (rects.length) set({ syncTarget: { rects, tick: ++syncSeq } });
    } catch (e) {
      get().toast(errMsg(e), "error");
    }
  },
}));

export const ENGINE_LABEL: Record<string, string> = { pdflatex: "pdfLaTeX", xelatex: "XeLaTeX", lualatex: "LuaLaTeX", latex: "LaTeX (DVI)" };
