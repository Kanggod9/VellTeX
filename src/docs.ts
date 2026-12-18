// Open documents: one CodeMirror EditorState per file (keeps undo history per tab), autosave.
import type { EditorState } from "@codemirror/state";
import { api } from "./api";
import { isCollabFile } from "./collab";

export interface Doc {
  project: string;
  file: string;
  state: EditorState | null; // null until the editor creates it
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

export function currentText(file: string): string | null {
  const d = docs.get(file);
  if (!d) return null;
  return d.state ? d.state.doc.toString() : d.text;
}

export function isDirty(file: string): boolean {
  const d = docs.get(file);
  if (!d) return false;
  const t = currentText(file);
  return t !== null && t !== d.savedText;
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
      const t = d.state ? d.state.doc.toString() : d.text;
      if (t === d.savedText) return;
      // Files of a shared project are written by the collaboration backend (from the shared
      // document, which also has collaborators' edits), never by the window.
      if (isCollabFile(project, file)) {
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
