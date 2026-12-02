// Open documents: one CodeMirror EditorState per file (keeps undo history per tab), autosave.
import type { EditorState } from "@codemirror/state";
import { api } from "./api";

export interface Doc {
  file: string;
  state: EditorState | null; // null until the editor creates it
  text: string; // initial / last-loaded text
  savedText: string;
  saveTimer?: number;
  loadedAt: number;
}

export const docs = new Map<string, Doc>();
const listeners = new Set<(file: string) => void>();

export function onDocReplaced(fn: (file: string) => void) {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

export async function loadDoc(project: string, file: string): Promise<Doc> {
  const existing = docs.get(file);
  if (existing) return existing;
  const text = await api.readText(project, file);
  const d: Doc = { file, state: null, text, savedText: text, loadedAt: Date.now() };
  docs.set(file, d);
  return d;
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
  if (captured) window.clearTimeout(captured.saveTimer);
  const prev = inFlight.get(file) ?? Promise.resolve();
  const next = prev
    .catch(() => {})
    .then(async () => {
      const d = docs.get(file) ?? captured;
      if (!d) return;
      window.clearTimeout(d.saveTimer);
      const t = d.state ? d.state.doc.toString() : d.text;
      if (t === d.savedText) return;
      await api.writeText(project, file, t);
      if (docs.get(file) === d) d.savedText = t;
    });
  const tracked = next.finally(() => {
    if (inFlight.get(file) === tracked) inFlight.delete(file);
  });
  inFlight.set(file, tracked);
  return tracked;
}

export async function flushAll(project: string): Promise<void> {
  await Promise.all([...docs.keys()].map((f) => flushDoc(project, f)));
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
  const d = docs.get(file);
  if (d) window.clearTimeout(d.saveTimer);
  docs.delete(file);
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
  if (!d) return;
  const text = await api.readText(project, file);
  if (text === d.savedText) return;
  replaceDocText(file, text);
}
