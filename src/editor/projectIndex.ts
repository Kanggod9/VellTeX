// Project-wide index of labels, BibTeX keys, custom commands and files (for completion & checks).
import { api, type FileNode } from "../api";
import { currentText } from "../docs";

export interface BibEntry { key: string; type: string; title: string; author: string; year: string; file: string }
export interface LabelEntry { label: string; file: string; line: number; context: string }
export interface MacroEntry { name: string; args: number; body: string }

export const index = {
  labels: [] as LabelEntry[],
  bib: [] as BibEntry[],
  macros: [] as MacroEntry[],
  files: [] as string[],
  images: [] as string[],
  texFiles: [] as string[],
  bibFiles: [] as string[],
  version: 0,
};

// Keep fallback text with the parse it describes. Once a completed rebuild
// drops a path, a failed read of a later file at that path must start empty.
type Parsed<T> = { text: string; value: T };
let parsedTex = new Map<string, Parsed<ReturnType<typeof parseTexFile>>>();
let parsedBib = new Map<string, Parsed<BibEntry[]>>();

function indexedText(file: string) {
  return parsedTex.get(file)?.text ?? parsedBib.get(file)?.text;
}

function flatten(n: FileNode, out: string[]) {
  for (const c of n.children) {
    if (c.isDir) flatten(c, out);
    else out.push(c.path);
  }
}

/** The files of a tree, one per line: changes only when files are added, removed or renamed. */
export function treeKey(tree: FileNode | null): string {
  if (!tree) return "";
  const out: string[] = [];
  flatten(tree, out);
  return out.join("\n");
}

/** Does the tree list every one of these files? */
export function treeHasAll(tree: FileNode | null, files: string[]): boolean {
  if (!tree) return false;
  const all: string[] = [];
  flatten(tree, all);
  const known = new Set(all);
  return files.every((f) => known.has(f));
}

const LABEL_RE = /\\label\{([^}]+)\}/g;
const MACRO_RE = /\\(?:newcommand|renewcommand|providecommand|DeclareMathOperator)\*?\s*\{?\\([a-zA-Z@]+)\}?\s*(?:\[(\d)\])?(?:\[[^\]]*\])?\s*\{((?:[^{}]|\{(?:[^{}]|\{[^{}]*\})*\})*)\}/g;
const DEF_RE = /\\def\\([a-zA-Z@]+)((?:#\d)*)\s*\{((?:[^{}]|\{[^{}]*\})*)\}/g;

function parseTexFile(file: string, text: string): { labels: LabelEntry[]; macros: MacroEntry[] } {
  const labels: LabelEntry[] = [];
  const macros: MacroEntry[] = [];
  const hasMacros = /\\(?:newcommand|renewcommand|providecommand|DeclareMathOperator|def)/.test(text);
  if (!hasMacros && !text.includes("\\label{")) return { labels, macros };
  const lines = text.split("\n");
  for (let i = 0; i < lines.length; i++) {
    let code = lines[i];
    const hasLabel = code.includes("\\label{");
    if (!hasMacros && !hasLabel) continue;
    if (code.includes("%")) {
      code = code.replace(/(^|[^\\])((?:\\\\)*)%.*$/, "$1$2");
      if (hasMacros) lines[i] = code;
    }
    if (!hasLabel) continue;
    let m: RegExpExecArray | null;
    LABEL_RE.lastIndex = 0;
    while ((m = LABEL_RE.exec(code))) {
      labels.push({ label: m[1], file, line: i + 1, context: code.trim().slice(0, 80) });
    }
  }
  if (!hasMacros) return { labels, macros };
  let m: RegExpExecArray | null;
  if (text.includes("%")) text = lines.join("\n");
  MACRO_RE.lastIndex = 0;
  while ((m = MACRO_RE.exec(text))) macros.push({ name: m[1], args: m[2] ? Number(m[2]) : 0, body: m[3] });
  DEF_RE.lastIndex = 0;
  while ((m = DEF_RE.exec(text))) macros.push({ name: m[1], args: (m[2] ?? "").length / 2, body: m[3] });
  return { labels, macros };
}

function publishIndex() {
  index.labels = [];
  index.macros = [];
  index.bib = [];
  // A generated file can have more entries than the engine permits as call arguments.
  for (const { value } of parsedTex.values()) {
    for (const label of value.labels) index.labels.push(label);
    for (const macro of value.macros) index.macros.push(macro);
  }
  for (const { value } of parsedBib.values()) {
    for (const entry of value) index.bib.push(entry);
  }
  index.version++;
  window.dispatchEvent(new CustomEvent("vt-index-updated"));
}

export function clearIndex() {
  window.clearTimeout(rebuildTimer);
  for (const t of fileTimers.values()) window.clearTimeout(t);
  fileTimers.clear();
  for (const t of diskTimers.values()) window.clearTimeout(t);
  diskTimers.clear();
  diskReads.clear();
  updatedWhileReading = null;
  rebuildGen++; // a rebuild still reading files (e.g. of the previous project) must not publish
  parsedTex.clear();
  parsedBib.clear();
  index.labels = [];
  index.bib = [];
  index.macros = [];
  index.files = [];
  index.images = [];
  index.texFiles = [];
  index.bibFiles = [];
  index.version++;
  window.dispatchEvent(new CustomEvent("vt-index-updated"));
}

const bibField = (name: string) => new RegExp(`\\b${name}\\s*=\\s*[{"]((?:[^{}"]|\\{[^{}]*\\})*)[}"]`, "i");
const TITLE = bibField("title"), AUTHOR = bibField("author"), YEAR = bibField("year"), DATE = bibField("date");

export function parseBib(file: string, text: string): BibEntry[] {
  const out: BibEntry[] = [];
  const re = /@(\w+)\s*([{(])\s*([^,\s]+)\s*,/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text))) {
    const type = m[1].toLowerCase();
    if (type === "comment" || type === "string" || type === "preamble") continue;
    const start = re.lastIndex;
    const closing = m[2] === "(" ? ")" : "}";
    let depth = 0, quoted = false, end = start;
    for (; end < text.length; end++) {
      const ch = text[end];
      if (ch === "\\") { end++; continue; }
      if (!depth && ch === '"') quoted = !quoted;
      if (!depth && !quoted && ch === closing) break;
      if (ch === "{") depth++;
      if (ch === "}" && depth) depth--;
    }
    const body = text.slice(start, end);
    re.lastIndex = end + 1;
    const field = (re: RegExp) => {
      const f = re.exec(body);
      return f ? f[1].replace(/[{}]/g, "").replace(/\s+/g, " ").trim() : "";
    };
    out.push({ key: m[3], type, title: field(TITLE), author: field(AUTHOR), year: field(YEAR) || field(DATE).slice(0, 4), file });
  }
  return out;
}

let rebuildTimer: number | undefined;
const fileTimers = new Map<string, number>();
let rebuildGen = 0;
let updatedWhileReading: Set<string> | null = null;

// Reuse a parse only for the exact same contents and path. Disk reads, current
// document checks, tree order, version bumps and notifications still happen.
function parseFile(file: string, text: string, tex = parsedTex, bib = parsedBib) {
  // Paths can collide after separator normalization. Prefer the entry already
  // produced by this rebuild, then the last successfully published parse.
  if (/\.bib$/i.test(file)) {
    const previous = bib.get(file) ?? parsedBib.get(file);
    bib.set(file, previous?.text === text ? previous : { text, value: parseBib(file, text) });
  } else {
    const previous = tex.get(file) ?? parsedTex.get(file);
    tex.set(file, previous?.text === text ? previous : { text, value: parseTexFile(file, text) });
  }
}

/** Incrementally re-index a single edited file in memory without IPC reads. */
export function updateFileInIndex(file: string, text: string) {
  if (!/\.(tex|ltx|sty|cls|bib)$/i.test(file)) return;
  diskReads.delete(file);
  updatedWhileReading?.add(file);
  parseFile(file, text);
  publishIndex();
}

/** Debounced per-file re-index; `text` may be a getter so typing does not copy the document on every keystroke. */
export function scheduleFileIndex(file: string, text: string | (() => string | null | undefined), ms = 600) {
  window.clearTimeout(fileTimers.get(file));
  fileTimers.set(file, window.setTimeout(() => {
    fileTimers.delete(file);
    const t = typeof text === "function" ? text() : text;
    if (t !== null && t !== undefined) updateFileInIndex(file, t);
  }, ms));
}

const diskTimers = new Map<string, number>();
const diskReads = new Map<string, symbol>();

/** Files changed on disk (by a collaborator, Git or cloud sync): read and re-index just those, once
 * each has been quiet for `ms` (a whole rebuild reads every file of the project). */
export function reindexFromDisk(project: string, files: string[], ms = 600) {
  for (const f of files) {
    if (!/\.(tex|ltx|sty|cls|bib)$/i.test(f)) continue;
    window.clearTimeout(diskTimers.get(f));
    diskReads.delete(f);
    diskTimers.set(f, window.setTimeout(() => {
      diskTimers.delete(f);
      const open = currentText(f);
      if (open !== null) return updateFileInIndex(f, open);
      const ticket = Symbol();
      diskReads.set(f, ticket);
      api.readText(project, f).then((t) => {
        if (diskReads.get(f) === ticket) updateFileInIndex(f, currentText(f) ?? t);
      }).catch(() => {
        if (diskReads.get(f) === ticket) diskReads.delete(f);
      });
    }, ms));
  }
}

/** Rebuild the index (debounced). Uses open-document text when available. */
export function scheduleIndex(project: string, tree: FileNode | null, ms = 400) {
  window.clearTimeout(rebuildTimer);
  rebuildTimer = window.setTimeout(() => rebuildIndex(project, tree), ms);
}

// Avoid queuing thousands of WebView requests on the UI thread. Snapshot open
// files now and re-check them at publication. Only closed files need disk I/O.
async function indexTexts(project: string, files: string[], gen: number) {
  const texts = files.map(currentText);
  const pending: number[] = [];
  texts.forEach((text, i) => { if (text === null) pending.push(i); });
  const batchSize = 32;
  let next = 0;
  async function worker() {
    while (gen === rebuildGen && next < pending.length) {
      const batch = pending.slice(next, next + batchSize);
      next += batchSize;
      // Large files can end a batch early. Retry only the unprocessed suffix.
      while (gen === rebuildGen && batch.length >= 4) {
        const result = await api.readIndexFiles(project, batch.map((i) => files[i])).catch(() => null);
        if (!result?.length) break;
        result.forEach((text, j) => {
          const i = batch[j];
          texts[i] = text ?? indexedText(files[i]) ?? "";
        });
        batch.splice(0, result.length);
      }
      if (gen !== rebuildGen) return;
      // Keep single reads for small projects and as a transport fallback.
      await Promise.all(batch.map(async (i) => {
        texts[i] = await api.readText(project, files[i]).catch(() => indexedText(files[i]) ?? "");
      }));
    }
  }
  const workers = Math.min(8, Math.ceil(pending.length / batchSize));
  await Promise.all(Array.from({ length: workers }, worker));
  return texts;
}

export async function rebuildIndex(project: string, tree: FileNode | null) {
  if (!tree) return;
  const gen = ++rebuildGen;
  diskReads.clear();
  const updated = new Set<string>();
  updatedWhileReading = updated;
  const files: string[] = [];
  flatten(tree, files);
  const tex = files.filter((f) => /\.(tex|ltx|sty|cls)$/i.test(f));
  const bibs = files.filter((f) => /\.bib$/i.test(f));
  const sources = [...tex, ...bibs];
  const texts = await indexTexts(project, sources, gen);
  // A newer rebuild (or a project switch via clearIndex) started while we were reading: drop this one.
  if (gen !== rebuildGen) return;
  updatedWhileReading = null;
  const nextTex: typeof parsedTex = new Map();
  const nextBib: typeof parsedBib = new Map();
  for (const [i, f] of sources.entries()) {
    // Open documents may have been edited while files were being read: index their current text.
    // A newer watcher or editor update can also arrive while another batch is pending.
    const t = currentText(f) ?? (updated.has(f) ? indexedText(f) : texts[i]) ?? "";
    parseFile(f, t, nextTex, nextBib);
  }
  parsedTex = nextTex;
  parsedBib = nextBib;
  index.files = files;
  index.texFiles = tex;
  index.bibFiles = bibs;
  index.images = files.filter((f) => /\.(png|jpe?g|pdf|eps|svg|gif|bmp|tiff?)$/i.test(f));
  publishIndex();
}

/** KaTeX macro table from \newcommand definitions without arguments or with #n args. */
export function katexMacros(): Record<string, string> {
  const m: Record<string, string> = {};
  for (const x of index.macros) m["\\" + x.name] = x.body;
  return m;
}
