// Open documents: one CodeMirror EditorState per file (keeps undo history per tab), autosave.
import type { EditorState, Text } from "@codemirror/state";
import { api } from "./api";
import { collabReadOnly, collabText, editShared, isCollabFile } from "./collab";

let activeDocFile: string | null = null;
export function setActiveDocFile(file: string | null) {
  activeDocFile = file;
}

export interface Doc {
  project: string;
  file: string;
  state: EditorState | null; // null until the editor creates it
  /** The Y.Text instance `state` is currently bound to, if any. */
  collabBound?: unknown;
  text: string; // initial / last-loaded text
  savedText: string;
  saveTimer?: number;
  loadedAt: number;
}

export const docs = new Map<string, Doc>();
const loading = new Map<string, { project: string; promise: Promise<Doc> }>();
const listeners = new Set<(file: string) => void>();
const loadedListeners = new Set<(file: string) => void>();

export function onDocReplaced(fn: (file: string) => void) {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

export function onDocLoaded(fn: (file: string) => void) {
  loadedListeners.add(fn);
  return () => loadedListeners.delete(fn);
}

export async function waitPendingLoad(file: string): Promise<void> {
  const pending = loading.get(file);
  if (pending) {
    await pending.promise.catch(() => {});
  }
}

export async function loadDoc(project: string, file: string): Promise<Doc> {
  const existing = docs.get(file);
  if (existing?.project === project) return existing;
  const pending = loading.get(file);
  if (pending?.project === project) return pending.promise;
  const promise = api.readText(project, file).then(text => {
    const doc: Doc = { project, file, state: null, text, savedText: text, loadedAt: Date.now() };
    if (loading.get(file)?.promise === promise) {
      docs.set(file, doc);
      loadedListeners.forEach((fn) => fn(file));
    }
    return doc;
  }).finally(() => {
    if (loading.get(file)?.promise === promise) loading.delete(file);
  });
  loading.set(file, { project, promise });
  return promise;
}

// A CodeMirror Text is immutable. Lint, indexing, autosave and the agent often request
// the same snapshot. Do not keep old snapshots alive or cache mutable shared text.
const snapshots = new WeakMap<Text, string>();
export function docText(doc: Text): string {
  let text = snapshots.get(doc);
  if (text === undefined) {
    text = doc.toString();
    snapshots.set(doc, text);
  }
  return text;
}

function backgroundText(d: Doc) {
  if (activeDocFile === d.file) return null;
  const yt = collabText(d.project, d.file);
  return yt && d.collabBound === yt ? yt : null;
}

/** Keep the editor's immutable line tree available to consumers that can use it. */
export function currentSource(file: string): Text | string | null {
  const d = docs.get(file);
  if (!d) return null;
  return backgroundText(d)?.toString() ?? d.state?.doc ?? d.text;
}

export function currentText(file: string): string | null {
  const source = currentSource(file);
  return source === null || typeof source === "string" ? source : docText(source);
}

export function isDirty(file: string): boolean {
  const d = docs.get(file);
  if (!d) return false;
  const yt = backgroundText(d);
  if (yt) return yt.toString() !== d.savedText;
  if (!d.state) return d.text !== d.savedText;
  // Text.length and Text.toString() both count one UTF-16 unit per line break.
  const doc = d.state.doc;
  if (doc.length !== d.savedText.length || docText(doc) !== d.savedText) return true;
  // Reuse the saved string even for an undo that rebuilt an equal document.
  snapshots.set(doc, d.savedText);
  return false;
}

export function anyDirty(): boolean {
  for (const f of docs.keys()) if (isDirty(f)) return true;
  return false;
}

const inFlight = new Map<string, Promise<void>>();

export function flushDoc(project: string, file: string): Promise<void> {
  // Capture the document now: the caller may close it (closeDoc) before the queued write runs,
  // e.g. closing a tab right after typing. The write must still happen.
  const captured = docs.get(file);
  if (!captured || captured.project !== project) return Promise.resolve();
  window.clearTimeout(captured.saveTimer);
  const prev = inFlight.get(file) ?? Promise.resolve();
  const next = prev
    .catch(() => {})
    .then(async () => {
      const d = captured;
      window.clearTimeout(d.saveTimer);
      const t = (docs.get(file) === d ? currentText(file) : null) ?? (d.state ? docText(d.state.doc) : d.text);
      if (t === d.savedText) return;
      // Files of a shared project are written by the collaboration backend (from the shared
      // document, which also has collaborators' edits), never by the window.
      const yt = collabText(project, file);
      if (yt) {
        // If the tab was opened before Rust ingested the newly created/renamed file into Y.Doc,
        // its EditorState is not bound to `yt` yet: push any local edits into Y.Text instead of
        // silently discarding them.
        if (d.collabBound !== yt && !collabReadOnly() && t !== yt.toString()) {
          editShared(project, file, [{ from: 0, to: yt.length, insert: t }]);
        }
        d.savedText = t;
        return;
      }
      await api.writeText(project, file, t);
      d.savedText = t;
    });
  const tracked = next.finally(() => {
    if (inFlight.get(file) === tracked) inFlight.delete(file);
  });
  inFlight.set(file, tracked);
  return tracked;
}

export async function flushAll(project: string): Promise<void> {
  do {
    await Promise.all([...docs.keys()].map((f) => flushDoc(project, f)));
  } while ([...docs.values()].some(d => d.project === project && isDirty(d.file)));
}

export function scheduleSave(project: string, file: string, ms: number, after?: () => void) {
  const d = docs.get(file);
  if (!d) return;
  window.clearTimeout(d.saveTimer);
  d.saveTimer = window.setTimeout(() => {
    flushDoc(project, file).then(() => after?.()).catch((e) => console.error(e));
  }, ms);
}

export function closeDoc(file: string) {
  loading.delete(file);
  const d = docs.get(file);
  if (d) window.clearTimeout(d.saveTimer);
  docs.delete(file);
}

export function closeAllDocs() {
  loading.clear();
  for (const file of docs.keys()) closeDoc(file);
}

/** Replace an open document's content in-place and notify the active editor view. */
export function replaceDocText(file: string, text: string) {
  const d = docs.get(file);
  if (!d) return;
  window.clearTimeout(d.saveTimer);
  d.text = text;
  d.savedText = text;
  d.state = null; // editor recreates state from text
  d.collabBound = undefined;
  listeners.forEach((fn) => fn(file));
}

/** Replace a clean document's content with what is on disk (external change). */
export async function reloadDocFromDisk(project: string, file: string) {
  const d = docs.get(file);
  if (!d || d.project !== project || isDirty(file)) return false;
  // A shared file's editor follows the shared document, not the disk.
  if (isCollabFile(project, file)) return false;
  const before = d.savedText;
  const text = await api.readText(project, file);
  if (docs.get(file) !== d || isDirty(file) || d.savedText !== before || text === before) return false;
  replaceDocText(file, text);
  return true;
}
