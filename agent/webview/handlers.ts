// Implementations of the agent tools (agent/protocol/tools.json) inside the VellTeX window.
//
// Everything goes through the same paths as the user's own actions: edits to open files are
// CodeMirror transactions (undoable, autosaved, kept in local history), compiles run through the
// store's runCompile (the PDF and log views update), navigation moves the real editor and PDF view.
import { EditorSelection, type ChangeSpec } from "@codemirror/state";
import { loadPdf } from "../../src/pdf/document";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { api, errMsg, type CompileResult, type FileNode, type LogEntry, type LogLevel } from "../../src/api";
import { docs, currentText, isDirty, flushDoc, reloadDocFromDisk, waitPendingLoad } from "../../src/docs";
import { getActiveView, getActiveViewFile, gotoLine, viewForFile } from "../../src/editor/commands";
import { undo as cmUndo, redo as cmRedo } from "@codemirror/commands";
import { effectiveDialect } from "../../src/settings";
import { LANGUAGES } from "../../src/i18n";
import { OS } from "../../src/platform";
import { useSetup } from "../../src/components/SetupDialog";
import {
  collabApi, collabText, collabReadOnly, editShared, undoShared, readOnlyMessage, flushCollab, useCollab, setStatus, activitySentence,
  type CollabStatus, type MemberRole, type MemberStatus, type SyncMode, type RelayChoice,
} from "../../src/collab";
import { useStore, rebindCollab, stopCollabAndRebind } from "../../src/store";

type Args = Record<string, any>;
export type Handler = (args: Args) => Promise<unknown>;

const BINARY = /\.(pdf|png|jpe?g|gif|webp|bmp|tiff?|eps|ps|svg|zip|gz|tgz|docx?|xlsx?|pptx?|ttf|otf|woff2?|dvi|xdv|fmt|synctex)$/i;

// read_file returns at most this much per call, so one call cannot fill an agent's context; longer
// reads come back in parts (truncated + nextStartLine). The per-line cap only catches generated or
// minified lines: LaTeX paragraphs written on one line stay whole, so edit_file can still match them.
const READ_MAX_LINES = 2000;
const READ_MAX_CHARS = 100_000;
const READ_MAX_LINE_CHARS = 20_000;

// ------------------------------------------------------------------ helpers

function project() {
  const p = useStore.getState().project;
  if (!p) throw new Error("No project is open. Call list_projects and open_project (or create_project) first.");
  return p;
}

/** Normalize a project-relative path given by an agent. Blocks `.git/` and `.velltex/` internals. */
function rel(file: unknown, what = "file"): string {
  if (typeof file !== "string" || !file.trim()) throw new Error(`${what} is required (a project-relative path such as main.tex)`);
  let f = file.trim().replace(/\\/g, "/");
  const root = useStore.getState().project?.path.replace(/\\/g, "/").replace(/\/+$/, "");
  if (root && f.toLowerCase().startsWith(root.toLowerCase() + "/")) f = f.slice(root.length + 1); // absolute path inside the project
  f = f.replace(/^(\.\/)+/, "").replace(/\/+$/, "");
  if (!f || f === ".") throw new Error(`${what} must name a file or subfolder inside the project`);
  if (/^([a-zA-Z]:|\/)/.test(f)) throw new Error(`${file} is outside the open project; use a project-relative path`);
  const segs = f.split("/");
  if (segs.includes("..")) throw new Error(`${file}: '..' is not allowed`);
  const blocked = segs.find((s) => {
    const lc = s.toLowerCase();
    return lc === ".git" || lc === ".velltex";
  });
  if (blocked) {
    throw new Error(`${file}: access to internal ${blocked}/ directory is not allowed`);
  }
  return f;
}

/** A project of VellTeX's list by absolute folder path or name. */
async function findProject(target: unknown, opts?: { exact?: boolean }) {
  if (typeof target !== "string" || !target.trim()) throw new Error("project is required (a name or folder path from list_projects)");
  const t = target.trim();
  const all = await api.listProjects();
  if (isAbsolute(t)) {
    const hit = all.find((p) => normPath(p.path) === normPath(t));
    if (!hit) throw new Error(`No project ${JSON.stringify(t)} in VellTeX's list; see list_projects.`);
    return hit;
  }
  const lc = t.toLowerCase();
  const exactHits = all.filter((p) => p.meta.name.toLowerCase() === lc);
  if (exactHits.length === 1) return exactHits[0];
  if (exactHits.length > 1) {
    throw new Error(`Multiple projects are named ${JSON.stringify(t)}: ${exactHits.map((p) => p.path).join(", ")}. Pass the exact folder path.`);
  }
  if (opts?.exact) {
    throw new Error(`No project named ${JSON.stringify(t)} in VellTeX's list; pass the exact name or folder path from list_projects.`);
  }
  const subHits = all.filter((p) => p.meta.name.toLowerCase().includes(lc));
  if (subHits.length === 1) return subHits[0];
  if (subHits.length > 1) {
    throw new Error(`Multiple projects match ${JSON.stringify(t)}: ${subHits.map((p) => `${p.meta.name} (${p.path})`).join(", ")}. Pass the exact folder path.`);
  }
  throw new Error(`No project ${JSON.stringify(t)} in VellTeX's list; see list_projects.`);
}

function normPath(p: string): string {
  const s = p.replace(/\\/g, "/").replace(/\/+$/, "");
  return OS === "windows" || /^[a-zA-Z]:/.test(s) ? s.toLowerCase() : s;
}

// Per-file async serialization queue so concurrent edit_file/write_file/add_citation calls never clobber each other.
const fileQueues = new Map<string, Promise<unknown>>();
async function withFileLock<T>(file: string, fn: () => Promise<T>): Promise<T> {
  const key = file.toLowerCase();
  const prev = fileQueues.get(key) ?? Promise.resolve();
  let release!: () => void;
  const gate = new Promise<void>((r) => (release = r));
  const tail = prev.catch(() => {}).then(() => gate);
  fileQueues.set(key, tail);
  await prev.catch(() => {});
  try {
    await waitPendingLoad(file);
    return await fn();
  } finally {
    release();
    if (fileQueues.get(key) === tail) fileQueues.delete(key);
  }
}

function isAbsolute(p: unknown): boolean {
  return typeof p === "string" && /^([a-zA-Z]:[\\/]|\\\\|\/)/.test(p);
}

function absPath(p: unknown, what: string): string {
  if (!isAbsolute(p)) throw new Error(`${what} must be an absolute path`);
  return p as string;
}

async function textOf(file: string): Promise<string> {
  // A shared file's current text is the shared document (with collaborators' edits), which a
  // background tab's copy may lag behind.
  const shared = collabText(project().path, file);
  if (shared) return shared.toString();
  const open = currentText(file);
  if (open !== null) return open;
  return api.readText(project().path, file);
}

/** Refuse changes to the project when it is shared with this member read-only. */
function writable() {
  if (collabReadOnly()) throw new Error(readOnlyMessage());
}

async function exists(file: string): Promise<boolean> {
  if (docs.has(file)) return true;
  try {
    await api.readText(project().path, file);
    return true;
  } catch {
    return false;
  }
}

function flatten(n: FileNode | null, out: FileNode[] = []): FileNode[] {
  if (!n) return out;
  for (const c of n.children ?? []) {
    if (c.isDir) flatten(c, out);
    else out.push(c);
  }
  return out;
}

/** 1-based lines for nondecreasing UTF-16 offsets. Scan each line break only once. */
function lineCounter(text: string) {
  let line = 1;
  let next = text.indexOf("\n");
  return (pos: number) => {
    while (next !== -1 && next < pos) {
      line++;
      next = text.indexOf("\n", next + 1);
    }
    return line;
  };
}

/** Smallest single change turning `a` into `b` (keeps the cursor and scroll position stable). */
function minimalChange(a: string, b: string): { from: number; to: number; insert: string } {
  let p = 0;
  const max = Math.min(a.length, b.length);
  while (p < max && a.charCodeAt(p) === b.charCodeAt(p)) p++;
  let s = 0;
  while (s < max - p && a.charCodeAt(a.length - 1 - s) === b.charCodeAt(b.length - 1 - s)) s++;
  return { from: p, to: a.length - s, insert: b.slice(p, b.length - s) };
}

function applyChangesToString(text: string, changes: { from: number; to: number; insert: string }[]): string {
  // edit_file already sorted and checked for overlaps. Other calls supply one change.
  const parts: string[] = [];
  let from = 0;
  for (const c of changes) {
    parts.push(text.slice(from, c.from), c.insert);
    from = c.to;
  }
  parts.push(text.slice(from));
  return parts.join("");
}

/**
 * Apply changes (positions in the current text) to a file: into the editor when it is open (one
 * undoable transaction), else on disk. Saves immediately so compiles and other tools see it.
 */
async function applyChanges(file: string, changes: { from: number; to: number; insert: string }[], before: string): Promise<string> {
  const p = project();
  writable();
  const after = applyChangesToString(before, changes);
  const view = getActiveView();
  if (collabText(p.path, file) && !(view && getActiveViewFile() === file)) {
    // A shared file not in the editor: change the shared document itself; collaborators get the
    // edit, VellTeX writes the file, and the tab (if any) shows it when it is next opened.
    editShared(p.path, file, changes);
    await flushCollab();
    useStore.getState().scheduleAutoCompile();
    return after;
  }
  const d = docs.get(file);
  if (d) {
    const spec: ChangeSpec[] = changes.map((c) => ({ from: c.from, to: c.to, insert: c.insert }));
    if (view && getActiveViewFile() === file) {
      view.dispatch({ changes: spec, userEvent: "input.agent", scrollIntoView: false });
    } else if (d.state) {
      d.state = d.state.update({ changes: spec, userEvent: "input.agent" }).state;
    } else {
      d.text = after;
    }
    await flushDoc(p.path, file);
    // A shared file is written by the collaboration backend: wait until it has the edit.
    if (collabText(p.path, file)) await flushCollab();
    useStore.getState().markDirty();
  } else {
    const isNew = !(await exists(file));
    await api.writeText(p.path, file, after);
    if (isNew) await useStore.getState().refreshTree();
  }
  useStore.getState().scheduleAutoCompile();
  return after;
}

function hintText(e: LogEntry): string | undefined {
  if (!e.hint) return undefined;
  const fix = e.hint.suggestions[0] ?? e.hint.explanation;
  return `${e.hint.title}: ${fix}`;
}

const LEVEL_ORDER: Record<string, number> = { error: 0, warning: 1, typesetting: 2, info: 3 };

function compileSummary(r: CompileResult, maxEntries = 30, stale = false) {
  const entries = [...r.entries].sort((a, b) => LEVEL_ORDER[a.level] - LEVEL_ORDER[b.level]).slice(0, maxEntries);
  const missing = r.entries.filter((e) => e.missingFile).map((e) => e.missingFile);
  return {
    status: r.status,
    engine: r.engine,
    mainFile: r.mainFile,
    durationMs: r.durationMs,
    passes: r.passes.map((x) => `${x.label} ${x.ms}ms`).join(", "),
    errors: r.errors,
    warnings: r.warnings,
    badBoxes: r.typesetting,
    pdf: r.pdf,
    pages: r.pageCountHint,
    ...(stale ? { note: "The PDF shown is from an earlier successful compile." } : {}),
    ...(missing.length ? { missingFiles: [...new Set(missing)], fix: "Find the package with find_package and install it with install_packages." } : {}),
    entries: entries.map((e) => ({
      level: e.level,
      file: e.file,
      line: e.line,
      message: e.message,
      hint: hintText(e),
    })),
    ...(r.entries.length > entries.length ? { more: `${r.entries.length - entries.length} more entries: use get_diagnostics.` } : {}),
  };
}

// PDF document cache keyed by the ArrayBuffer identity so switching projects (which resets
// `pdfVersion` to 0) can never serve a previous project's PDF, and concurrent callers share one load.
let pdfCache: { data: ArrayBuffer; promise: Promise<PDFDocumentProxy>; task: { destroy(): Promise<void> } } | null = null;
export function clearAgentPdfCache() {
  if (pdfCache) {
    pdfCache.task.destroy().catch(() => {});
    pdfCache = null;
  }
}
useStore.subscribe((s, prev) => {
  if (s.compile.pdfData !== prev.compile.pdfData && pdfCache && pdfCache.data !== s.compile.pdfData) {
    clearAgentPdfCache();
  }
});
async function pdfDoc(): Promise<PDFDocumentProxy> {
  const c = useStore.getState().compile;
  const buf = c.pdfData;
  if (!buf) throw new Error("There is no PDF yet. Call compile first.");
  if (pdfCache?.data === buf) return pdfCache.promise;
  const old = pdfCache;
  const task = loadPdf(buf);
  const entry = { data: buf, promise: task.promise, task };
  pdfCache = entry;
  old?.task.destroy().catch(() => {});
  try {
    return await entry.promise;
  } catch (err) {
    if (pdfCache === entry) pdfCache = null;
    task.destroy().catch(() => {});
    throw err;
  }
}

function lastResult(): CompileResult {
  const r = useStore.getState().compile.result;
  if (!r) throw new Error("Nothing has been compiled yet. Call compile first.");
  return r;
}

function lintOptions() {
  const s = useStore.getState().settings.lint;
  const meta = useStore.getState().project?.meta;
  return {
    structure: s.structure,
    spelling: s.spelling,
    grammar: s.grammar,
    dialect: effectiveDialect(meta, s.dialect),
    userWords: [...s.userWords, ...(meta?.dictionary ?? [])],
    disabledRules: s.disabledRules,
  };
}

function iso(ms: number | null | undefined) {
  return ms ? new Date(ms).toISOString() : null;
}

// ------------------------------------------------------------------ tools

// ------------------------------------------------------------------ live collaboration

const SYNC_MODES: SyncMode[] = ["mesh", "coHosts", "hostOnly"];

function connectionOf(r: RelayChoice): string {
  return r === "public" ? "public relay (n0)" : r === "off" ? "direct only" : `own relay ${r.custom}`;
}

/** The open project's collaboration session, or an error saying how to start one. */
function shared(): CollabStatus {
  project();
  const st = useCollab.getState().status;
  if (!st) throw new Error("The open project is not shared. collab_share starts sharing it; collab_join joins someone else's project.");
  return st;
}

/** The session as agents see it: who is who, who is online and which file each one has open. */
function describeCollab(st: CollabStatus, brief = false) {
  const peers = useCollab.getState().peers;
  const fileOf = new Map(peers.map((x) => [x.id, x.file]));
  const link = st.link.state === "offline" || st.link.state === "removed" ? `${st.link.state}: ${st.link.detail}` : st.link.state;
  const others = peers.filter((x) => x.id !== st.myId).map((x) => ({ name: x.name, openFile: x.file }));
  if (brief) {
    return { role: st.myRole, readOnly: st.myRole === "viewer", link, membersOnline: st.peersOnline, others, pendingDeletions: st.pendingDeletions.length || undefined };
  }
  return {
    shared: true,
    project: st.projectName,
    me: { name: st.myName, role: st.myRole, ...(st.myRole === "coHost" ? { permissions: st.myPerms } : {}) },
    readOnly: st.myRole === "viewer",
    host: st.hostName,
    syncMode: st.mode,
    connection: connectionOf(st.relay),
    link,
    membersOnline: st.peersOnline,
    members: st.members
      ? st.members.map((m) => ({
          name: m.name,
          id: m.shortId,
          role: m.role,
          online: m.id === st.myId ? true : m.online,
          ...(m.id === st.myId ? { me: true, openFile: getActiveViewFile() } : fileOf.has(m.id) ? { openFile: fileOf.get(m.id) } : {}),
          ...(m.role === "coHost" ? { permissions: m.perms } : {}),
        }))
      : "hidden from read-only members",
    ...(st.pendingDeletions.length ? { pendingDeletions: st.pendingDeletions, note: "Files deleted here while VellTeX was closed still exist for collaborators: collab_deletions restores them or deletes them for everyone (ask the user)." } : {}),
    ...(st.myRole === "host" || st.myPerms.roles ? { readOnlyMembersSee: st.viewerPerms } : {}),
    encryption: st.keyExchange,
  };
}

/** A member by name (case-insensitive), short id or id. */
function findMember(st: CollabStatus, who: unknown): MemberStatus {
  if (typeof who !== "string" || !who.trim()) throw new Error("member is required (a name or id from collab_status)");
  if (!st.members) throw new Error("The member list is hidden from read-only members.");
  const w = who.trim().toLowerCase();
  const byId = st.members.find((m) => m.id.toLowerCase() === w || m.shortId.toLowerCase() === w);
  if (byId) return byId;
  const byName = st.members.filter((m) => m.name.toLowerCase() === w);
  if (byName.length === 1) return byName[0];
  if (byName.length > 1) throw new Error(`Several members are called ${who}: give the id instead (${byName.map((m) => m.shortId).join(", ")}).`);
  throw new Error(`No member ${JSON.stringify(who)}; collab_status lists them.`);
}

/** Show a status returned by a collaboration command, and describe it. */
function adopt(st: CollabStatus) {
  setStatus(st);
  return describeCollab(st);
}

export const handlers: Record<string, Handler> = {
  async get_state() {
    const s = useStore.getState();
    const view = getActiveView();
    const vf = getActiveViewFile();
    let cursor: unknown = null;
    if (view && vf) {
      const st = view.state;
      const sel = st.selection.main;
      const head = st.doc.lineAt(sel.head);
      const text = st.sliceDoc(sel.from, sel.to);
      cursor = {
        file: vf,
        line: head.number,
        column: sel.head - head.from + 1,
        selection: sel.empty
          ? null
          : {
              fromLine: st.doc.lineAt(sel.from).number,
              toLine: st.doc.lineAt(sel.to).number,
              text: text.length > 8000 ? text.slice(0, 8000) + "\n[…truncated]" : text,
            },
      };
    }
    const c = s.compile;
    return {
      app: { version: s.env?.appVersion ?? null, os: s.env?.os ?? null },
      tex: s.env ? (s.env.tex ? { name: s.env.tex.name, version: s.env.tex.versionLine } : null) : "checking",
      view: s.view,
      project: s.project
        ? {
            name: s.project.meta.name,
            path: s.project.path,
            mainFile: s.project.meta.mainFile,
            engine: s.project.meta.engine,
            bibTool: s.project.meta.bibTool || "auto",
            git: s.project.isGit,
            cloud: s.project.cloud,
          }
        : null,
      openFiles: s.openFiles,
      activeFile: s.activeFile,
      cursor,
      unsavedFiles: [...docs.keys()].filter(isDirty),
      compile: s.project
        ? {
            running: c.running,
            stage: c.stage || null,
            lastStatus: c.result?.status ?? null,
            errors: c.result?.errors ?? null,
            warnings: c.result?.warnings ?? null,
            pdf: c.pdfPath,
            autoCompile: s.settings.compile.autoCompile,
          }
        : null,
      collab: s.project && useCollab.getState().status ? describeCollab(useCollab.getState().status!, true) : null,
      ui: { sidePanel: s.sidePanel, rightView: s.rightView, layout: s.settings.layout.mode, dialogOpen: s.dialog?.kind ?? null },
    };
  },

  async list_projects({ query }) {
    const all = await api.listProjects();
    const q = typeof query === "string" ? query.toLowerCase() : "";
    return all
      .filter((p) => !q || p.meta.name.toLowerCase().includes(q) || p.path.toLowerCase().includes(q))
      .map((p) => ({
        name: p.meta.name,
        path: p.path,
        mainFile: p.meta.mainFile,
        engine: p.meta.engine,
        lastOpened: iso(p.meta.lastOpened),
        exists: p.exists,
        archived: p.meta.archived || undefined,
      }));
  },

  async open_project({ path }) {
    if (typeof path !== "string" || !path.trim()) throw new Error("path is required");
    let target = path.trim();
    if (!isAbsolute(target)) {
      const all = await api.listProjects();
      const lc = target.toLowerCase();
      const hit = all.find((p) => p.meta.name.toLowerCase() === lc) ?? all.find((p) => p.meta.name.toLowerCase().includes(lc));
      if (!hit) throw new Error(`No project named ${JSON.stringify(target)}. Give the absolute folder path, or see list_projects.`);
      target = hit.path;
    }
    // openProject reports failures as a toast; detect them by checking what is open afterwards.
    const errs: string[] = [];
    const unsub = useStore.subscribe((s, prev) => {
      for (const t of s.toasts) if (t.kind === "error" && !prev.toasts.includes(t)) errs.push(t.text);
    });
    try {
      await useStore.getState().openProject(target);
    } finally {
      unsub();
    }
    const p = useStore.getState().project;
    const same = p && normPath(p.path) === normPath(target);
    if (!same) throw new Error(errs[0] ?? `Could not open ${target}`);
    const files = flatten(useStore.getState().tree).map((f) => f.path);
    return {
      opened: p!.meta.name,
      path: p!.path,
      mainFile: p!.meta.mainFile,
      engine: p!.meta.engine,
      files: files.length > 200 ? [...files.slice(0, 200), `… ${files.length - 200} more (list_files)`] : files,
      note: "A compile has started; call compile to wait for its result.",
    };
  },

  async create_project({ name, template, location }) {
    if (typeof name !== "string" || !name.trim()) throw new Error("name is required");
    if (location != null) absPath(location, "location");
    const info = await api.createProject(name.trim(), template || undefined, location || undefined);
    return handlers.open_project({ path: info.path });
  },

  async list_templates() {
    const t = await api.listTemplates();
    return t.map((x) => ({ id: x.id, name: x.name, category: x.category, engine: x.engine, description: x.description, user: x.user || undefined }));
  },

  async save_as_template({ name, category, description }) {
    const p = project();
    const n = (typeof name === "string" && name.trim()) || p.meta.name;
    const cat = (typeof category === "string" && category.trim()) || "My templates";
    await useStore.getState().saveAll();
    const dir = await api.saveAsTemplate(p.path, n, cat, typeof description === "string" ? description : "");
    const id = dir.split(/[\\/]/).filter(Boolean).pop() ?? dir; // the template's folder name is its id
    return { template: id, name: n, category: cat, folder: dir, note: `create_project with template "${id}" starts a project from it.` };
  },

  async close_project() {
    if (!useStore.getState().project) return { closed: false, note: "No project was open." };
    await useStore.getState().closeProject();
    return { closed: true };
  },

  async manage_project({ action, project: target, name }) {
    const destructive = action === "trash" || action === "forget";
    const info = await findProject(target, { exact: destructive });
    const st = useStore.getState();
    const isOpen = !!st.project && normPath(st.project.path) === normPath(info.path);
    const changed = () => window.dispatchEvent(new CustomEvent("vt-projects-changed"));
    if (action === "duplicate") {
      if (isOpen) await st.saveAll();
      const n = (typeof name === "string" && name.trim()) || `${info.meta.name} (copy)`;
      const copy = await api.duplicateProject(info.path, n);
      changed();
      return { duplicated: info.meta.name, name: copy.meta.name, path: copy.path };
    }
    if (action === "trash" || action === "forget") {
      if (isOpen) throw new Error(`${info.meta.name} is open; call close_project first.`);
      if (action === "forget" && info.exists) {
        const env = st.env ?? (await api.envInfo().catch(() => null));
        const root = env?.projectsRoot ? normPath(env.projectsRoot) : "";
        const ip = normPath(info.path);
        if (root && ip.startsWith(root + "/")) {
          throw new Error(`${info.meta.name} lives inside your Projects folder (${env!.projectsRoot}), so VellTeX lists it automatically; use trash to remove it or move it outside that folder.`);
        }
      }
      if (action === "trash" && info.exists) await api.trashProject(info.path);
      else await api.forgetProject(info.path);
      changed();
      return action === "trash" && info.exists
        ? { trashed: info.meta.name, path: info.path, note: "The folder is in the system trash; restore it from there to get it back." }
        : { forgotten: info.meta.name, path: info.path, note: info.exists ? "The folder is unchanged; open_project or import with kind folder adds it back." : "Its folder no longer existed." };
    }
    throw new Error("action must be duplicate, trash or forget");
  },

  async project_settings(a) {
    const p = project();
    const patch: Record<string, unknown> = {};
    if (a.name != null) {
      const n = typeof a.name === "string" ? a.name.trim() : "";
      if (!n) throw new Error("name must not be empty");
      patch.name = n;
    }
    if (a.mainFile != null) {
      const f = rel(a.mainFile, "mainFile");
      if (!(await exists(f))) throw new Error(`${f} does not exist`);
      patch.mainFile = f;
    }
    if (a.engine != null) patch.engine = a.engine;
    if (a.bibTool != null) patch.bibTool = a.bibTool === "auto" ? "" : a.bibTool;
    if (a.shellEscape != null) {
      if (a.shellEscape) {
        throw new Error("shellEscape (\\write18) can only be enabled by the user in Project Settings.");
      }
      patch.shellEscape = false;
    }
    if (a.spellLanguage != null) {
      patch.spellLanguage = a.spellLanguage;
      patch.spellLanguageChosen = true;
    }
    if (Array.isArray(a.addWords) && a.addWords.length) {
      patch.dictionary = [...new Set([...(p.meta.dictionary ?? []), ...a.addWords.map(String)])];
    }
    if (Object.keys(patch).length) await useStore.getState().updateMeta(patch as any);
    const m = useStore.getState().project!.meta;
    return {
      name: m.name,
      mainFile: m.mainFile,
      engine: m.engine,
      bibTool: m.bibTool || "auto",
      shellEscape: m.shellEscape,
      spellLanguage: m.spellLanguageChosen ? m.spellLanguage : `${useStore.getState().settings.lint.dialect} (app setting)`,
      dictionary: m.dictionary,
      changed: Object.keys(patch),
    };
  },

  async list_files({ pattern }) {
    const p = project();
    const tree = await api.fileTree(p.path);
    let files = flatten(tree);
    if (typeof pattern === "string" && pattern) {
      const q = pattern.toLowerCase().replace(/\\/g, "/");
      files = files.filter((f) => (q.startsWith(".") ? f.path.toLowerCase().endsWith(q) : f.path.toLowerCase().includes(q)));
    }
    return { root: p.path, count: files.length, files: files.map((f) => ({ path: f.path, size: f.size, unsaved: isDirty(f.path) || undefined })) };
  },

  async read_file({ file, startLine, endLine, lineNumbers }) {
    const f = rel(file);
    if (BINARY.test(f)) throw new Error(`${f} is a binary file. Use pdf_page_image / pdf_text for the PDF.`);
    // Use the editor's line index for bounded reads. Shared files must still read
    // the live Y.Text, even if an open tab has a local snapshot.
    const snapshot = collabText(project().path, f) ? null : docs.get(f)?.state?.doc;
    const source = await (snapshot ?? textOf(f));
    const lines = typeof source === "string" ? source.split("\n") : source;
    const total = Array.isArray(lines) ? lines.length : lines.lines;
    const a = Math.max(1, Number(startLine) || 1);
    const reqEnd = endLine !== undefined && endLine !== null ? Number(endLine) : total;
    if (reqEnd < a) throw new Error(`endLine (${reqEnd}) must be >= startLine (${a})`);
    const b = Math.min(total, reqEnd);
    if (a > total) {
      return {
        file: f,
        totalLines: total,
        startLine: a,
        endLine: total,
        note: `startLine (${a}) is past end of file (${total} lines).`,
        unsaved: isDirty(f) || undefined,
        _text: "",
      };
    }
    const out: string[] = [];
    let chars = 0;
    let shortened = 0;
    for (let n = a; n <= b && out.length < READ_MAX_LINES; n++) {
      let l = Array.isArray(lines) ? lines[n - 1] : lines.line(n).text;
      if (l.length > READ_MAX_LINE_CHARS) {
        l = l.slice(0, READ_MAX_LINE_CHARS) + "…";
        shortened++;
      }
      if (lineNumbers) l = `${n}\t${l}`;
      // Always return at least one line, so a read never comes back empty.
      if (out.length > 0 && chars + l.length + 1 > READ_MAX_CHARS) break;
      out.push(l);
      chars += l.length + 1;
    }
    const last = out.length ? a + out.length - 1 : b;
    const truncated = last < b;
    const notes: string[] = [];
    if (truncated)
      notes.push(
        `Read limit reached (${READ_MAX_LINES} lines or ${READ_MAX_CHARS} characters per call): showing lines ${a}-${last} of ${total}. ` +
          `Continue with startLine ${last + 1}${b < total ? ` and endLine ${b}` : ""}, or use search to find a section.`,
      );
    if (shortened) notes.push(`${shortened} line(s) longer than ${READ_MAX_LINE_CHARS} characters were cut (marked …).`);
    return {
      file: f,
      totalLines: total,
      ...(a !== 1 || last !== total ? { startLine: a, endLine: last } : {}),
      ...(truncated ? { truncated: true, nextStartLine: last + 1 } : {}),
      ...(shortened ? { shortenedLines: shortened } : {}),
      ...(notes.length ? { note: notes.join(" ") } : {}),
      unsaved: isDirty(f) || undefined,
      _text: out.join("\n"),
    };
  },

  async write_file({ file, content, open }) {
    const f = rel(file);
    if (typeof content !== "string") throw new Error("content must be a string");
    if (BINARY.test(f)) throw new Error(`${f}: only text files can be written`);
    return withFileLock(f, async () => {
      let existed = true;
      let before = "";
      try {
        before = await textOf(f);
      } catch {
        existed = false;
      }
      if (existed && before === content) return { file: f, changed: false };
      const ch = minimalChange(before, content);
      await applyChanges(f, [ch], before);
      const line = lineCounter(content);
      const first = line(ch.from);
      if (open) await useStore.getState().openFile(f, first);
      const changedLines = existed ? [first, line(ch.from + ch.insert.length)] : undefined;
      return { file: f, created: !existed, lines: line(content.length), changedLines };
    });
  },

  async edit_file({ file, edits, open }) {
    const f = rel(file);
    if (BINARY.test(f)) throw new Error(`${f}: only text files can be edited`);
    if (!Array.isArray(edits) || !edits.length) throw new Error("edits must be a non-empty array of {oldText, newText}");
    return withFileLock(f, async () => {
      const before = await textOf(f);
      const isCrlf = before.includes("\r\n");
      const changes: { from: number; to: number; insert: string }[] = [];
      edits.forEach((e: any, i: number) => {
        let old = e?.oldText;
        let neu = e?.newText;
        if (typeof old !== "string" || !old) throw new Error(`edits[${i}].oldText must be a non-empty string`);
        if (typeof neu !== "string") throw new Error(`edits[${i}].newText must be a string`);
        let hits: number[] = [];
        for (let k = before.indexOf(old); k !== -1; k = before.indexOf(old, k + old.length)) hits.push(k);
        if (!hits.length && isCrlf && !old.includes("\r\n") && old.includes("\n")) {
          const oldCrlf = old.replace(/\n/g, "\r\n");
          for (let k = before.indexOf(oldCrlf); k !== -1; k = before.indexOf(oldCrlf, k + oldCrlf.length)) hits.push(k);
          if (hits.length) {
            old = oldCrlf;
            neu = neu.replace(/\r\n/g, "\n").replace(/\n/g, "\r\n");
          }
        }
        if (!hits.length) {
          const loose = before.replace(/\r\n/g, "\n").indexOf(old.replace(/\r\n/g, "\n"));
          throw new Error(`edits[${i}]: oldText not found in ${f}${loose !== -1 ? " (line endings differ)" : ""}. Read the file again; it may have changed.`);
        }
        if (hits.length > 1 && !e.replaceAll) {
          throw new Error(`edits[${i}]: oldText occurs ${hits.length} times in ${f} (lines ${hits.slice(0, 5).map(lineCounter(before)).join(", ")}). Add surrounding text to make it unique, or set replaceAll.`);
        }
        for (const h of hits) changes.push({ from: h, to: h + old.length, insert: neu });
      });
      changes.sort((x, y) => x.from - y.from);
      for (let i = 1; i < changes.length; i++) {
        if (changes[i].from < changes[i - 1].to) throw new Error("Two edits overlap; combine them into one edit.");
      }
      const after = await applyChanges(f, changes, before);
      const line = lineCounter(after);
      let shift = 0;
      const ranges = changes.map((c) => {
        const start = c.from + shift;
        shift += c.insert.length - (c.to - c.from);
        return [line(start), line(start + c.insert.length)];
      });
      if (open) {
        await useStore.getState().openFile(f, ranges[0][0]);
      }
      return { file: f, replacements: changes.length, changedLines: ranges, totalLines: line(after.length) };
    });
  },

  async rename_file({ from, to }) {
    const p = project();
    writable();
    const a = rel(from, "from");
    const b = rel(to, "to");
    return withFileLock(a, async () => {
      const st = useStore.getState();
      await st.saveAll();
      const wasActive = st.activeFile;
      const affected = st.openFiles.filter((f) => f === a || f.startsWith(a + "/"));
      for (const f of affected) await st.closeFile(f);
      try {
        await api.renamePath(p.path, a, b);
      } catch (err) {
        // Roll back closed tabs so a failed rename never loses the user's open tabs.
        for (const f of affected) await useStore.getState().openFile(f).catch(() => {});
        if (wasActive && affected.includes(wasActive)) await useStore.getState().openFile(wasActive).catch(() => {});
        throw err;
      }
      await st.refreshTree();
      for (const f of affected) await useStore.getState().openFile(b + f.slice(a.length));
      if (wasActive && affected.includes(wasActive)) {
        await useStore.getState().openFile(b + wasActive.slice(a.length));
      }
      const mainMatches = p.meta.mainFile === a || p.meta.mainFile.startsWith(a + "/");
      if (mainMatches) {
        await useStore.getState().updateMeta({ mainFile: b + p.meta.mainFile.slice(a.length) });
      }
      return { renamed: a, to: b, mainFileUpdated: mainMatches || undefined };
    });
  },

  async delete_file({ file }) {
    const p = project();
    writable();
    const f = rel(file);
    if (f === p.meta.mainFile || p.meta.mainFile.startsWith(f + "/")) {
      throw new Error(`${f} contains the project's main file (${p.meta.mainFile}); change mainFile with project_settings first.`);
    }
    return withFileLock(f, async () => {
      const st = useStore.getState();
      await st.saveAll();
      for (const o of st.openFiles.filter((x) => x === f || x.startsWith(f + "/"))) await st.closeFile(o);
      await api.deletePath(p.path, f);
      await st.refreshTree();
      return { deleted: f, recoverable: "from the system trash" };
    });
  },

  async search({ query, regex, caseSensitive, wholeWord, limit }) {
    const p = project();
    if (typeof query !== "string" || !query) throw new Error("query is required");
    await useStore.getState().saveAll();
    const hits = await api.searchProject(p.path, query, !!regex, !!caseSensitive, !!wholeWord);
    const n = Math.max(1, Number(limit) || 200);
    return { total: hits.length, hits: hits.slice(0, n).map((h) => ({ file: h.file, line: h.line, text: h.text.length > 300 ? h.text.slice(0, 300) + "…" : h.text })) };
  },

  async compile({ wait, clean, draft, maxEntries }) {
    project();
    const st = useStore.getState();
    const run = st.runCompile({ ...(clean ? { clean: true } : {}), ...(draft ? { draft: true } : {}) });
    if (wait === false) return { started: true, note: "Call get_state or compile again to see the result." };
    const result = await run;
    if (!result) throw new Error("The compile did not produce a result. Check the editor for errors or cancellation.");
    const stale = (result.status === "failure" || result.status === "timeout") && !!useStore.getState().compile.pdfData;
    return compileSummary(result, maxEntries ?? 30, stale);
  },

  async stop_compile() {
    project();
    const running = useStore.getState().compile.running;
    await useStore.getState().stopCompile();
    return { stopped: running };
  },

  async get_diagnostics({ levels, file, limit }) {
    const r = lastResult();
    const want: LogLevel[] = Array.isArray(levels) && levels.length ? levels : ["error", "warning"];
    const f = file ? rel(file).toLowerCase() : null;
    const list = r.entries
      .filter((e) => want.includes(e.level) && (!f || e.file?.replace(/\\/g, "/").replace(/^(\.\/)+/, "").toLowerCase() === f))
      .sort((a, b) => LEVEL_ORDER[a.level] - LEVEL_ORDER[b.level]);
    const n = Math.max(1, Number(limit) || 100);
    return {
      status: r.status,
      total: list.length,
      entries: list.slice(0, n).map((e) => ({
        level: e.level,
        file: e.file,
        line: e.line,
        message: e.message,
        source: e.source,
        package: e.package ?? undefined,
        missingFile: e.missingFile ?? undefined,
        context: e.content.length > 1500 ? e.content.slice(0, 1500) + "…" : e.content,
        explanation: e.hint ? { title: e.hint.title, explanation: e.hint.explanation, fixes: e.hint.suggestions, url: e.hint.url ?? undefined } : undefined,
      })),
    };
  },

  async get_log({ which, grep, tail }) {
    const r = lastResult();
    const src = which === "bib" ? r.bibLog ?? "" : which === "console" ? r.consoleTail : r.rawLog;
    if (!src) return { _text: `(no ${which ?? "latex"} log)` };
    let lines = src.split(/\r?\n/);
    if (typeof grep === "string" && grep) {
      const q = grep.toLowerCase();
      const keep = new Set<number>();
      lines.forEach((l, i) => {
        if (l.toLowerCase().includes(q)) for (let k = Math.max(0, i - 2); k <= Math.min(lines.length - 1, i + 2); k++) keep.add(k);
      });
      const idx = [...keep].sort((a, b) => a - b);
      const out: string[] = [];
      idx.forEach((k, j) => {
        if (j > 0 && k !== idx[j - 1] + 1) out.push("--");
        out.push(lines[k]);
      });
      lines = out;
    }
    const t = Math.max(1, Number(tail) || (grep ? 1000 : 200));
    const total = lines.length;
    if (total > t) lines = lines.slice(-t);
    let text = lines.join("\n");
    let truncated = false;
    if (text.length > READ_MAX_CHARS) {
      text = "…[earlier output omitted]\n" + text.slice(-READ_MAX_CHARS);
      truncated = true;
    }
    return { lines: lines.length, ...(total > t ? { omitted: total - t } : {}), ...(truncated ? { truncated: true } : {}), _text: text };
  },

  async open_file({ file, line, column }) {
    const p = project();
    const f = rel(file);
    if (!BINARY.test(f)) {
      await textOf(f); // throws if it does not exist
    } else {
      const files = flatten(await api.fileTree(p.path));
      if (!files.some((x) => x.path.toLowerCase() === f.toLowerCase())) {
        throw new Error(`${f} does not exist`);
      }
    }
    const targetLine = line ? Number(line) : undefined;
    const targetCol = column ? Math.max(0, Number(column) - 1) : 0;
    await useStore.getState().openFile(f, targetLine, column ? targetCol : undefined);
    if (!BINARY.test(f)) {
      const view = await viewForFile(f, 5000);
      if (view && targetLine !== undefined) {
        gotoLine(view, targetLine, targetCol);
        if (useStore.getState().gotoTarget?.file === f) useStore.setState({ gotoTarget: null });
      }
    }
    return { opened: f, line: line ?? undefined };
  },

  async insert_text({ text, keepSelection }) {
    if (typeof text !== "string") throw new Error("text must be a string");
    project();
    writable();
    const f = getActiveViewFile();
    if (!getActiveView() || !f) throw new Error("No file is open in the editor. Use open_file first.");
    return withFileLock(f, async () => {
      const view = getActiveView();
      if (!view || getActiveViewFile() !== f) throw new Error(`${f} is no longer shown in the editor (the user switched tabs); try again.`);
      const r = view.state.selection.main;
      const from = keepSelection ? r.to : r.from;
      view.dispatch({ changes: { from, to: r.to, insert: text }, selection: { anchor: from + text.length }, userEvent: "input.agent", scrollIntoView: true });
      await flushDoc(project().path, f);
      if (collabText(project().path, f)) await flushCollab();
      useStore.getState().markDirty();
      useStore.getState().scheduleAutoCompile();
      return { file: f, line: view.state.doc.lineAt(from).number, inserted: text.length };
    });
  },

  async select_text({ file, startLine, endLine, startColumn, endColumn }) {
    project();
    const f = rel(file);
    if (BINARY.test(f)) throw new Error(`${f} is a binary file and cannot be selected as text.`);
    await textOf(f);
    await useStore.getState().openFile(f);
    const view = await viewForFile(f, 5000);
    if (!view) throw new Error(`Could not show ${f} in the editor`);
    const doc = view.state.doc;
    const l1 = doc.line(Math.min(Math.max(1, Number(startLine)), doc.lines));
    const l2 = doc.line(Math.min(Math.max(l1.number, Number(endLine) || l1.number), doc.lines));
    const from = Math.min(l1.to, l1.from + Math.max(0, (Number(startColumn) || 1) - 1));
    const to = endColumn ? Math.min(l2.to, l2.from + Number(endColumn) - 1) : l2.to;
    view.dispatch({ selection: EditorSelection.single(from, Math.max(from, to)), scrollIntoView: true });
    view.focus();
    return { file: f, fromLine: l1.number, toLine: l2.number, text: view.state.sliceDoc(from, to).slice(0, 4000) };
  },

  async undo({ file, redo, steps }) {
    project();
    const f = file !== undefined && file !== null && file !== "" ? rel(file) : getActiveViewFile();
    if (!f) throw new Error("No file is open in the editor; pass file.");
    if (BINARY.test(f)) throw new Error(`${f} is a binary file and has no undo history.`);
    const root = project().path;
    if (collabText(root, f)) {
      // Shared file: undo this computer's edits (the user's and agents'), never collaborators'.
      writable();
      const n = Math.min(100, Math.max(1, Math.floor(Number(steps)) || 1));
      return withFileLock(f, async () => {
        const done = undoShared(root, f, !!redo, n) ?? 0;
        if (done) {
          await flushCollab();
          useStore.getState().scheduleAutoCompile();
        }
        return {
          file: f,
          [redo ? "redone" : "undone"]: done,
          shared: true,
          ...(done < n ? { note: `Nothing ${done ? "more " : ""}to ${redo ? "redo" : "undo"} among this computer's edits to ${f}; collaborators' edits are theirs to undo.` } : {}),
        };
      });
    }
    if (getActiveViewFile() !== f) {
      await textOf(f); // throws if it does not exist
      await useStore.getState().openFile(f);
    }
    const view = await viewForFile(f, 5000);
    if (!view) throw new Error(`Could not show ${f} in the editor`);
    const n = Math.min(100, Math.max(1, Math.floor(Number(steps)) || 1));
    const cmd = redo ? cmRedo : cmUndo;
    return withFileLock(f, async () => {
      const curView = getActiveView();
      if (!curView || getActiveViewFile() !== f) throw new Error(`${f} is no longer shown in the editor (the user switched tabs); try again.`);
      let done = 0;
      while (done < n && cmd(curView)) done++;
      if (done) {
        await flushDoc(project().path, f);
        useStore.getState().markDirty();
        useStore.getState().scheduleAutoCompile();
      }
      const line = curView.state.doc.lineAt(curView.state.selection.main.head).number;
      return {
        file: f,
        [redo ? "redone" : "undone"]: done,
        line,
        ...(done < n ? { note: done ? `Nothing more to ${redo ? "redo" : "undo"}.` : `Nothing to ${redo ? "redo" : "undo"} in ${f}; for changes made while it was closed use history_list / history_read.` } : {}),
      };
    });
  },

  async pdf_info() {
    const c = useStore.getState().compile;
    const doc = await pdfDoc();
    const sizes: string[] = [];
    for (let i = 1; i <= Math.min(doc.numPages, 3); i++) {
      const pg = await doc.getPage(i);
      try {
        const vp = pg.getViewport({ scale: 1 });
        sizes.push(`${Math.round(vp.width)}×${Math.round(vp.height)} pt`);
      } finally {
        pg.cleanup();
      }
    }
    const r = c.result;
    return {
      path: c.pdfPath,
      pages: doc.numPages,
      pageSize: [...new Set(sizes)].join(", "),
      stale: !!r && (r.status === "failure" || r.status === "timeout"),
      compiledAt: iso(c.lastStart),
    };
  },

  async pdf_page_image({ page, width, region }) {
    const doc = await pdfDoc();
    const n = Number(page);
    if (!(n >= 1 && n <= doc.numPages)) throw new Error(`page must be between 1 and ${doc.numPages}`);
    const pg = await doc.getPage(n);
    try {
      const base = pg.getViewport({ scale: 1 });
      const W = Math.min(2400, Math.max(200, Number(width) || 1000));
      let rg: { x: number; y: number; w: number; h: number } | null = null;
      if (region && typeof region === "object") {
        const x = Number(region.x) || 0;
        const y = Number(region.y) || 0;
        const w = region.w !== undefined ? Number(region.w) : base.width;
        const h = region.h !== undefined ? Number(region.h) : base.height;
        if (!(w > 0 && h > 0)) throw new Error("region.w and region.h must be positive numbers");
        rg = { x, y, w, h };
      }
      const scale = Math.min(8, W / (rg ? rg.w : base.width));
      const vp = rg ? pg.getViewport({ scale, offsetX: -rg.x * scale, offsetY: -rg.y * scale }) : pg.getViewport({ scale });
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.min(2400, Math.round(rg ? rg.w * scale : vp.width)));
      canvas.height = Math.max(1, Math.min(6000, Math.round(rg ? rg.h * scale : vp.height)));
      await pg.render({ canvas, viewport: vp, background: "#ffffff" } as any).promise;
      const data = canvas.toDataURL("image/png").split(",")[1];
      return { _image: { data, mimeType: "image/png" }, page: n, pages: doc.numPages, width: canvas.width, height: canvas.height };
    } finally {
      pg.cleanup();
    }
  },

  async pdf_text({ fromPage, toPage }) {
    const a = Math.max(1, Number(fromPage) || 1);
    const reqTo = toPage !== undefined && toPage !== null ? Number(toPage) : a + 4;
    if (reqTo < a) throw new Error(`toPage (${reqTo}) must be >= fromPage (${a})`);
    const doc = await pdfDoc();
    const b = Math.min(doc.numPages, reqTo);
    if (a > doc.numPages) throw new Error(`The PDF has ${doc.numPages} pages`);
    const parts: string[] = [];
    for (let i = a; i <= b; i++) {
      const pg = await doc.getPage(i);
      try {
        const tc = await pg.getTextContent();
        let s = "";
        for (const it of tc.items as any[]) {
          if (typeof it.str !== "string") continue;
          s += it.str + (it.hasEOL ? "\n" : "");
        }
        parts.push(`=== Page ${i} ===\n${s.trim()}`);
      } finally {
        pg.cleanup();
      }
    }
    return { pages: doc.numPages, fromPage: a, toPage: b, _text: parts.join("\n\n") };
  },

  async sync_to_pdf({ file, line, show }) {
    const p = project();
    const r = lastResult();
    if (!r.synctex) throw new Error("No SyncTeX data; compile first.");
    const f = rel(file);
    const rects = await api.synctexForward(p.path, r.synctex, r.texCwd, f, Number(line));
    if (!rects.length) throw new Error(`${f}:${line} does not appear in the PDF (not compiled, or excluded).`);
    if (show !== false) useStore.setState({ syncTarget: { rects, tick: Date.now() }, rightView: "pdf" });
    return { page: rects[0].page, rects: rects.map((x) => ({ page: x.page, x: Math.round(x.x * 10) / 10, y: Math.round(x.y * 10) / 10, w: Math.round(x.w * 10) / 10, h: Math.round(x.h * 10) / 10 })) };
  },

  async sync_to_source({ page, x, y, open }) {
    const p = project();
    const r = lastResult();
    if (!r.synctex) throw new Error("No SyncTeX data; compile first.");
    const loc = await api.synctexInverse(p.path, r.synctex, r.texCwd, Number(page), Number(x), Number(y));
    if (!loc) throw new Error("No source found at that point.");
    if (open && loc.inProject) await useStore.getState().openFile(loc.file, loc.line);
    return { file: loc.file, line: loc.line, column: loc.column ?? undefined, inProject: loc.inProject };
  },

  async check_file({ file, kinds, limit }) {
    const p = project();
    const f = file ? rel(file) : useStore.getState().activeFile;
    if (!f) throw new Error("file is required (no file is active)");
    if (!/\.(tex|ltx)$/i.test(f)) throw new Error("Checks run on .tex files");
    const text = await textOf(f);
    const diags = await api.lint(text, { ...lintOptions(), structure: true, spelling: true, grammar: true }, p.path);
    const want: string[] | null = Array.isArray(kinds) && kinds.length ? kinds : null;
    const list = diags.filter((d) => !want || want.includes(d.kind));
    const n = Math.max(1, Number(limit) || 200);
    // Diagnostic order is user-visible and may differ from source order.
    const selected = list.slice(0, n);
    const lineAt = lineCounter(text);
    const locations = new Map<number, { line: number; column: number }>();
    let previousLine = 0, previousBreak = -1;
    for (const pos of selected.map((d) => d.from).sort((a, b) => a - b)) {
      const line = lineAt(pos);
      if (line !== previousLine) {
        // Many findings can be on a single long line. Look back only once per line.
        previousLine = line;
        previousBreak = text.lastIndexOf("\n", pos - 1);
      }
      locations.set(pos, { line, column: pos - previousBreak });
    }
    return {
      file: f,
      total: list.length,
      byKind: list.reduce<Record<string, number>>((m, d) => ((m[d.kind] = (m[d.kind] ?? 0) + 1), m), {}),
      findings: selected.map((d) => {
        const lc = locations.get(d.from)!;
        return { ...lc, kind: d.kind, rule: d.rule, severity: d.severity, text: text.slice(d.from, d.to).slice(0, 120), message: d.message, suggestions: d.suggestions.length ? d.suggestions : undefined };
      }),
    };
  },

  async word_count() {
    const p = project();
    await useStore.getState().saveAll();
    return api.wordCount(p.path, p.meta.mainFile);
  },

  async overleaf_check() {
    const p = project();
    await useStore.getState().saveAll();
    return api.compatCheck(p.path);
  },

  async history_list({ file, limit }) {
    const p = project();
    const list = await api.historyList(p.path, file ? rel(file) : undefined);
    const n = Math.max(1, Number(limit) || 30);
    return { total: list.length, versions: list.slice(0, n).map((h) => ({ time: iso(h.ts), file: h.file, hash: h.hash, label: h.label, added: h.added, removed: h.removed, size: h.size })) };
  },

  async history_read({ hash }) {
    if (typeof hash !== "string" || !hash) throw new Error("hash is required (from history_list)");
    const text = await api.historyGet(project().path, hash);
    if (text.length > READ_MAX_CHARS) {
      return { truncated: true, totalChars: text.length, _text: text.slice(0, READ_MAX_CHARS) + "\n…[truncated]" };
    }
    return { _text: text };
  },

  async history_checkpoint({ label }) {
    const p = project();
    if (typeof label !== "string" || !label.trim()) throw new Error("label is required");
    await useStore.getState().saveAll();
    const n = await api.historyLabel(p.path, label.trim());
    return { label: label.trim(), files: n };
  },

  async git_status() {
    const p = project();
    const st = await api.gitStatus(p.path);
    const log = st.isRepo ? await api.gitLog(p.path).catch(() => []) : [];
    return { ...st, recentCommits: log.slice(0, 10) };
  },

  async git({ action, message }) {
    const p = project();
    if (!["commit", "pull", "push", "fetch", "init"].includes(action)) throw new Error("action must be commit, pull, push, fetch or init");
    if (["commit", "pull", "init"].includes(action)) writable();
    await useStore.getState().saveAll();
    const out = await api.gitAction(p.path, action, action === "commit" ? message : undefined);
    await useStore.getState().refreshTree();
    if (action === "pull") {
      let reloaded = false;
      for (const f of [...docs.keys()]) {
        try {
          if (await reloadDocFromDisk(p.path, f)) reloaded = true;
        } catch {
          // File may have been deleted by pull.
        }
      }
      if (reloaded) {
        useStore.getState().markDirty();
        useStore.getState().scheduleAutoCompile();
      }
    }
    return { action, output: out.length > 4000 ? "…" + out.slice(-4000) : out };
  },

  async search_papers({ query }) {
    if (typeof query !== "string" || !query.trim()) throw new Error("query is required");
    return api.papersSearch(query.trim());
  },

  async add_citation({ doi, arxiv, bibFile }) {
    project();
    if (!doi && !arxiv) throw new Error("Give doi or arxiv");
    const bib = (await api.paperBibtex(doi || null, arxiv || null)).trim();
    const key = /@\w+\s*\{\s*([^,\s]+)\s*,/.exec(bib)?.[1];
    if (!key) throw new Error("The BibTeX returned has no citation key");
    let target = bibFile ? rel(bibFile, "bibFile") : flatten(useStore.getState().tree).find((f) => /\.bib$/i.test(f.path))?.path ?? "refs.bib";
    if (!/\.bib$/i.test(target)) target += ".bib";
    return withFileLock(target, async () => {
      const had = await exists(target);
      const before = had ? await textOf(target) : "";
      const already = new RegExp(`@\\w+\\s*[{(]\\s*${key.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*,`, "i").test(before);
      if (!already) {
        const sep = before && !before.endsWith("\n") ? "\n\n" : before ? "\n" : "";
        await applyChanges(target, [{ from: before.length, to: before.length, insert: sep + bib + "\n" }], before);
      }
      return {
        key,
        bibFile: target,
        added: !already,
        cite: `\\cite{${key}}`,
        ...(had ? {} : { note: `Created ${target}. Make sure the document loads it (\\bibliography{${target.replace(/\.bib$/i, "")}} or \\addbibresource{${target}}).` }),
        bibtex: bib,
      };
    });
  },

  async export({ format, dest, overwrite }) {
    const p = project();
    const out = absPath(dest, "dest");
    const replace = overwrite === true;
    const existsHint = (e: unknown): never => {
      const m = errMsg(e);
      throw new Error(/already exists/.test(m) ? `${m}. Ask the user, then call export again with overwrite: true to replace it.` : m);
    };
    const st = useStore.getState();
    if (format === "pdf") {
      if (!/\.pdf$/i.test(out)) throw new Error("dest must end in .pdf for pdf export");
      if (!st.compile.pdfPath) throw new Error("There is no PDF yet. Call compile first.");
      await api.copyFileOut(st.compile.pdfPath, out, replace).catch(existsHint);
      return { exported: out };
    }
    await st.saveAll();
    if (format === "docx") {
      if (!/\.docx$/i.test(out)) throw new Error("dest must end in .docx for docx export");
      const rep = await api.docxExport(p.path, out, replace).catch(existsHint);
      return { exported: out, converter: rep.converter, warnings: rep.warnings };
    }
    if (format === "zip") {
      if (!/\.zip$/i.test(out)) throw new Error("dest must end in .zip for zip export");
      const n = await api.exportZip(p.path, out, st.compile.pdfPath, replace).catch(existsHint);
      return { exported: out, files: n };
    }
    throw new Error("format must be pdf, docx or zip");
  },

  async import({ kind, paths, targetDir, intoProject }) {
    if (!Array.isArray(paths) || !paths.length) throw new Error("paths must list at least one absolute path");
    paths.forEach((x: unknown, i: number) => absPath(x, `paths[${i}]`));
    const st = useStore.getState();
    if (kind === "files") {
      const p = project();
      writable();
      const dir = targetDir ? rel(targetDir, "targetDir") : "";
      const added = await api.importPaths(p.path, dir, paths);
      await st.refreshTree();
      return { added };
    }
    if (kind === "docx" && intoProject) {
      const p = project();
      writable();
      const r = await api.docxImportInto(p.path, paths[0]);
      await st.refreshTree();
      return { file: r.file, converter: r.report.converter, warnings: r.report.warnings, note: `Add \\input{${r.file.replace(/\.tex$/, "")}} where it belongs.` };
    }
    let info;
    let warnings: string[] = [];
    if (kind === "docx") {
      const r = await api.docxImport(paths[0]);
      info = r.project;
      warnings = r.report.warnings;
    } else if (kind === "zip") info = await api.importZip(paths[0]);
    else if (kind === "folder") info = await api.importFolder(paths[0]);
    else throw new Error("kind must be files, docx, zip or folder");
    const opened = await handlers.open_project({ path: info.path });
    return { ...(opened as object), ...(warnings.length ? { warnings } : {}) };
  },

  async show_folder({ folder }) {
    const p = project();
    let dir = p.path;
    const raw = typeof folder === "string" ? folder.trim().replace(/\\/g, "/").replace(/^(\.\/)+/, "").replace(/\/+$/, "") : "";
    if (raw && raw !== ".") {
      const f = rel(raw, "folder");
      const sep = p.path.includes("\\") ? "\\" : "/";
      dir = p.path.replace(/[\\/]+$/, "") + sep + f.split("/").join(sep);
    }
    await api.openFolder(dir, p.path);
    return { opened: dir };
  },

  async find_package({ query }) {
    if (typeof query !== "string" || !query.trim()) throw new Error("query is required");
    const q = query.trim();
    if (/\.(sty|cls|def|cfg|clo|fd|bst|bbx|cbx|lbx|tex|otf|ttf|pfb|map)$/i.test(q)) {
      return { file: q, providedBy: await api.pkgProvides(q) };
    }
    const r = await api.pkgSearch(q);
    return { total: r.length, packages: r.slice(0, 40) };
  },

  async install_packages({ names }) {
    if (!Array.isArray(names) || !names.length) throw new Error("names must list packages");
    const out = await api.pkgInstall(names.map(String));
    return { installed: names, output: out.length > 4000 ? "…" + out.slice(-4000) : out, note: "Call compile again." };
  },

  async setup_tex({ action, what, scheme }) {
    const setup = useSetup.getState();
    const job = (j: ReturnType<typeof useSetup.getState>["tex"]) => ({
      running: j.running,
      ...(j.progress ? { phase: j.progress.phase, percent: j.progress.percent, message: j.progress.message, step: j.progress.step, etaSecs: j.progress.etaSecs } : {}),
      ...(j.error ? { error: j.error } : {}),
      ...(j.done ? { done: j.done } : {}),
    });
    const report = async () => {
      await Promise.all([useSetup.getState().refresh(), useSetup.getState().refreshDocker()]);
      const s = useSetup.getState();
      const st = s.status;
      return {
        tex: st?.tex ?? null,
        pandoc: st?.pandoc ?? null,
        installTo: st ? { texlive: st.installDirs.texlive, pandoc: st.installDirs.pandoc, freeSpaceBytes: st.freeSpace, ...(st.installDirs.texliveWarning ? { warning: st.installDirs.texliveWarning } : {}) } : null,
        // Read only: the user decides about the sandbox.
        docker: s.dockerStatus ? { state: s.dockerStatus.state, version: s.dockerStatus.version, image: s.dockerStatus.image, tex: s.dockerStatus.tex } : null,
        ...(st?.perlNeeded && !st.perlFound ? { problem: "TeX Live's installer needs Perl, which was not found." } : {}),
        texliveInstall: job(s.tex),
        pandocInstall: job(s.pandoc),
      };
    };
    if (!action || action === "status") return report();
    if (what !== "texlive" && what !== "pandoc") throw new Error("what must be texlive or pandoc");
    const kind = what === "texlive" ? "tex" : "pandoc";
    if (action === "cancel") {
      await useSetup.getState().refresh();
      if (!useSetup.getState()[kind].running) return { cancelled: false, note: `No ${what} install is running.` };
      await useSetup.getState().cancel(kind);
      return { cancelled: true };
    }
    if (action !== "install") throw new Error("action must be status, install or cancel");
    await setup.refresh();
    if (useSetup.getState()[kind].running) return { started: false, note: `A ${what} install is already running.`, ...(await report()) };
    if (what === "texlive") {
      const sc = scheme === "full" ? "full" : "small";
      if (scheme != null && scheme !== "small" && scheme !== "full") throw new Error("scheme must be small or full");
      useSetup.getState().installTex(sc);
    } else useSetup.getState().installPandoc();
    useStore.getState().setDialog({ kind: "setup", focus: kind });
    return { started: true, what, ...(what === "texlive" ? { scheme: scheme === "full" ? "full" : "small" } : {}), note: "The install runs in the background and its progress shows in the window; call setup_tex again to follow it." };
  },

  async collab_status({ activity }) {
    project();
    const st = useCollab.getState().status;
    if (!st) return { shared: false, note: "The open project is not shared. collab_share starts sharing it (ask the user first); collab_join joins a project from an invite link." };
    const n = activity === undefined || activity === null ? 10 : Math.min(200, Math.max(0, Math.floor(Number(activity)) || 0));
    const entries = st.canSeeActivity ? useCollab.getState().activity.slice(-n) : [];
    return {
      ...describeCollab(st),
      ...(n ? { activity: st.canSeeActivity ? entries.map((e) => ({ time: iso(e.ts), who: e.name, action: e.action, file: e.path ?? undefined, text: activitySentence(e) })) : "hidden from read-only members" } : {}),
    };
  },

  async collab_share({ name, syncMode, connection, relayUrl }) {
    const p = project();
    if (useCollab.getState().status) throw new Error("This project is already shared; collab_status shows the session.");
    const mode: SyncMode = syncMode ?? "mesh";
    if (!SYNC_MODES.includes(mode)) throw new Error("syncMode must be mesh, coHosts or hostOnly");
    let relay: RelayChoice;
    if (connection === undefined || connection === null || connection === "public") relay = "public";
    else if (connection === "direct") relay = "off";
    else if (connection === "custom") {
      if (typeof relayUrl !== "string" || !/^https?:\/\/\S+$/i.test(relayUrl.trim())) throw new Error("connection custom needs relayUrl (https://…)");
      relay = { custom: relayUrl.trim() };
    } else throw new Error("connection must be public, direct or custom");
    const me = (typeof name === "string" && name.trim()) || (await collabApi.defaultName());
    const st = useStore.getState();
    await st.saveAll();
    await collabApi.share(p.path, me, relay, mode);
    await rebindCollab();
    const now = useCollab.getState().status;
    return { ...(now ? describeCollab(now) : { shared: true }), note: "Sharing started. collab_invite makes invite links." };
  },

  async collab_invite({ role, renew }) {
    const p = project();
    const st = shared();
    if (renew) {
      if (role !== undefined && role !== null && role !== "editor" && role !== "viewer") throw new Error("role must be editor or viewer");
      const after = adopt(await collabApi.renewInvites(p.path));
      if (role === "editor" || role === "viewer") {
        if (st.myRole !== "host" && !st.myPerms.invite) throw new Error("Only the host and co-hosts allowed to invite can make invite links.");
        const inviteLink = await collabApi.invite(p.path, role);
        return {
          ...after,
          renewed: true,
          role,
          link: inviteLink,
          note: "Every earlier invite link stopped working; members already in the project stay. Give this new link to the user to send privately; never post it anywhere.",
        };
      }
      return { renewed: true, note: "Every earlier invite link stopped working; members already in the project stay.", ...after };
    }
    if (role !== "editor" && role !== "viewer") throw new Error("role must be editor or viewer");
    if (st.myRole !== "host" && !st.myPerms.invite) throw new Error("Only the host and co-hosts allowed to invite can make invite links.");
    const link = await collabApi.invite(p.path, role);
    return {
      role,
      link,
      note: "Anyone with this link can join the project as " + (role === "viewer" ? "a read-only member" : "an editor") + " until the links are renewed. Give it to the user to send privately; never post it anywhere.",
    };
  },

  async collab_join({ invite, name }) {
    if (typeof invite !== "string" || !invite.trim().startsWith("velltex-collab:")) throw new Error("invite must be a VellTeX invite link (velltex-collab:…)");
    const me = (typeof name === "string" && name.trim()) || (await collabApi.defaultName());
    const root = await collabApi.join(invite.trim(), me);
    const opened = (await handlers.open_project({ path: root })) as Record<string, unknown>;
    const st = useCollab.getState().status;
    return { ...opened, ...(st ? { collab: describeCollab(st, true) } : {}) };
  },

  async collab_member({ member, action, role, permissions, deleteCopy }) {
    const p = project();
    const st = shared();
    const m = findMember(st, member);
    if (m.id === st.myId) throw new Error("That is this computer's own membership; collab_stop leaves the project.");
    if (m.role === "host") throw new Error("The host's membership cannot be changed.");
    if (action === "set_role") {
      if (role !== "coHost" && role !== "editor" && role !== "viewer") throw new Error("role must be coHost, editor or viewer");
      return adopt(await collabApi.setRole(p.path, m.id, role as Exclude<MemberRole, "host">));
    }
    if (action === "set_permissions") {
      if (m.role !== "coHost") throw new Error(`${m.name} is not a co-host; set_role coHost first.`);
      if (!permissions || typeof permissions !== "object" || Array.isArray(permissions)) throw new Error("permissions must be an object like {\"invite\": true}");
      const perms = { ...m.perms };
      let any = false;
      for (const k of ["invite", "remove", "roles"] as const) {
        if (typeof permissions[k] === "boolean") {
          perms[k] = permissions[k];
          any = true;
        }
      }
      if (!any) throw new Error("permissions must set at least one boolean key: invite, remove, or roles");
      return adopt(await collabApi.setCoHostPerms(p.path, m.id, perms));
    }
    if (action === "remove") {
      if (deleteCopy && st.myRole !== "host") throw new Error("Only the host can have a removed member's copy deleted.");
      const after = adopt(await collabApi.removeMember(p.path, m.id, !!deleteCopy));
      return { removed: m.name, ...(deleteCopy ? { copyDeleted: "their VellTeX deletes its copy of the project" } : {}), note: "The project's key changed: nothing sent from now on is readable to them. They can return only through a new invite link.", ...after };
    }
    throw new Error("action must be set_role, set_permissions or remove");
  },

  async collab_settings({ syncMode, readOnlyMembersSee }) {
    const p = project();
    let st = shared();
    if (syncMode === undefined && readOnlyMembersSee === undefined) return describeCollab(st);
    if (syncMode !== undefined) {
      if (!SYNC_MODES.includes(syncMode)) throw new Error("syncMode must be mesh, coHosts or hostOnly");
      st = await collabApi.setMode(p.path, syncMode);
      setStatus(st);
    }
    if (readOnlyMembersSee !== undefined) {
      if (!readOnlyMembersSee || typeof readOnlyMembersSee !== "object" || Array.isArray(readOnlyMembersSee)) {
        throw new Error("readOnlyMembersSee must be an object like {\"activity\": true, \"members\": false}");
      }
      const perms = { ...st.viewerPerms };
      let any = false;
      for (const k of ["activity", "members"] as const) {
        if (typeof readOnlyMembersSee[k] === "boolean") {
          perms[k] = readOnlyMembersSee[k];
          any = true;
        }
      }
      if (!any) throw new Error("readOnlyMembersSee must set at least one boolean key: activity or members");
      st = await collabApi.setViewerPerms(p.path, perms);
      setStatus(st);
    }
    return describeCollab(st);
  },

  async collab_deletions({ action, files }) {
    const p = project();
    const st = shared();
    if (action !== "restore" && action !== "delete") throw new Error("action must be restore or delete");
    if (action === "delete" && st.myRole === "viewer") throw new Error("Read-only members can only restore these files.");
    const pending = st.pendingDeletions;
    if (!pending.length) return { done: [], note: "No deleted files are waiting for a decision." };
    let list: string[] = pending;
    if (files !== undefined && files !== null) {
      if (!Array.isArray(files) || !files.length) throw new Error("files must list project-relative paths (or be left out for all of them)");
      list = [...new Set(files.map((f: unknown) => rel(f, "files[]")))];
      const missing = list.filter((f) => !pending.includes(f));
      if (missing.length) throw new Error(`Not waiting for a decision: ${missing.join(", ")}. Waiting: ${pending.join(", ")}`);
    }
    let last: CollabStatus = st;
    try {
      for (const f of list) last = await collabApi.resolveDeletion(p.path, f, action);
    } finally {
      if (last !== st) {
        setStatus(last);
        await useStore.getState().refreshTree().catch(() => {});
      }
    }
    return { [action === "restore" ? "restored" : "deletedForEveryone"]: list, stillWaiting: last.pendingDeletions };
  },

  async collab_stop() {
    project();
    const st = shared();
    const host = st.myRole === "host";
    await stopCollabAndRebind();
    return host
      ? { stopped: true, note: "Sharing stopped: everyone is disconnected and the invite links no longer work. Everyone keeps their copy of the files." }
      : { left: true, note: "You left the shared project; the folder stays here as an ordinary project." };
  },

  async get_settings() {
    return useStore.getState().settings;
  },

  async update_settings({ patch }) {
    const isPlainObj = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);
    if (!isPlainObj(patch)) throw new Error("patch must be an object");
    if ("agent" in patch) throw new Error("Agent access settings can only be changed by the user in Settings → AI agents.");
    if ("setup" in patch) throw new Error("Setup/installer settings can only be changed by the user in Settings.");
    if ("sandbox" in patch) throw new Error("Sandbox settings can only be changed by the user in Help → Accessories.");
    if ("projectsRoot" in patch) throw new Error("projectsRoot can only be changed by the user in Settings.");
    if ("recentProjects" in patch) throw new Error("recentProjects can only be changed through open_project / manage_project.");
    if ("updates" in patch) throw new Error("Update settings can only be changed by the user in Settings → Updates.");
    if ("ai" in patch) {
      if (!isPlainObj(patch.ai)) throw new Error("ai settings patch must be an object.");
      if ("apiKey" in patch.ai) throw new Error("API keys cannot be set through settings.");
      if ("baseUrl" in patch.ai) throw new Error("ai.baseUrl can only be changed by the user in Settings → AI assistant.");
    }
    if ("tex" in patch) {
      if (!isPlainObj(patch.tex) || "binDir" in patch.tex) {
        throw new Error("tex.binDir can only be changed by the user in Settings → TeX distribution.");
      }
    }
    if ("docx" in patch) {
      if (!isPlainObj(patch.docx) || "pandocPath" in patch.docx) {
        throw new Error("docx.pandocPath can only be changed by the user in Settings → Word.");
      }
    }
    if ("language" in patch) {
      const lang = patch.language;
      if (typeof lang !== "string" || (lang !== "system" && !LANGUAGES.some((l) => l.code === lang))) {
        const valid = ["system", ...LANGUAGES.map((l) => l.code)].join(", ");
        throw new Error(`Invalid language ${JSON.stringify(lang)}. Valid values: ${valid}`);
      }
    }
    await useStore.getState().setSettings(patch);
    return useStore.getState().settings;
  },

  async show({ message, kind, sidePanel, rightView, layout }) {
    const st = useStore.getState();
    if (typeof message === "string" && message.trim()) st.toast(message.trim().slice(0, 500), kind === "error" || kind === "success" ? kind : "info");
    if (sidePanel) useStore.setState({ sidePanel: sidePanel === "none" ? null : sidePanel });
    if (rightView) st.setRightView(rightView);
    if (layout) await st.setSettings({ layout: { mode: layout } });
    return { shown: true };
  },
};
