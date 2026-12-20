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

const cache = new Map<string, string>();
const parsedTex = new Map<string, { labels: LabelEntry[]; macros: MacroEntry[] }>();
const parsedBib = new Map<string, BibEntry[]>();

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
  const lines = text.split("\n").map(line => line.replace(/(^|[^\\])((?:\\\\)*)%.*$/, "$1$2"));
  lines.forEach((code, i) => {
    let m: RegExpExecArray | null;
    LABEL_RE.lastIndex = 0;
    while ((m = LABEL_RE.exec(code))) {
      labels.push({ label: m[1], file, line: i + 1, context: code.trim().slice(0, 80) });
    }
  });
  let m: RegExpExecArray | null;
  text = lines.join("\n");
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
  for (const v of parsedTex.values()) {
    index.labels.push(...v.labels);
    index.macros.push(...v.macros);
  }
  for (const v of parsedBib.values()) {
    index.bib.push(...v);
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
  rebuildGen++; // a rebuild still reading files (e.g. of the previous project) must not publish
  cache.clear();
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
    const field = (name: string) => {
      const f = new RegExp(`\\b${name}\\s*=\\s*[{"]((?:[^{}"]|\\{[^{}]*\\})*)[}"]`, "i").exec(body);
      return f ? f[1].replace(/[{}]/g, "").replace(/\s+/g, " ").trim() : "";
    };
    out.push({ key: m[3], type, title: field("title"), author: field("author"), year: field("year") || field("date").slice(0, 4), file });
  }
  return out;
}

let rebuildTimer: number | undefined;
const fileTimers = new Map<string, number>();
let rebuildGen = 0;

/** Incrementally re-index a single edited file in memory without IPC reads. */
export function updateFileInIndex(file: string, text: string) {
  if (/\.bib$/i.test(file)) {
    cache.set(file, text);
    parsedBib.set(file, parseBib(file, text));
    publishIndex();
  } else if (/\.(tex|ltx|sty|cls)$/i.test(file)) {
    cache.set(file, text);
    parsedTex.set(file, parseTexFile(file, text));
    publishIndex();
  }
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

/** Files changed on disk (by a collaborator, Git or cloud sync): read and re-index just those, once
 * each has been quiet for `ms` (a whole rebuild reads every file of the project). */
export function reindexFromDisk(project: string, files: string[], ms = 600) {
  for (const f of files) {
    if (!/\.(tex|ltx|sty|cls|bib)$/i.test(f)) continue;
    window.clearTimeout(diskTimers.get(f));
    diskTimers.set(f, window.setTimeout(() => {
      diskTimers.delete(f);
      const open = currentText(f);
      if (open !== null) return updateFileInIndex(f, open);
      const gen = rebuildGen;
      api.readText(project, f).then((t) => {
        if (gen === rebuildGen) updateFileInIndex(f, t);
      }).catch(() => {});
    }, ms));
  }
}

/** Rebuild the index (debounced). Uses open-document text when available. */
export function scheduleIndex(project: string, tree: FileNode | null, ms = 400) {
  window.clearTimeout(rebuildTimer);
  rebuildTimer = window.setTimeout(() => rebuildIndex(project, tree), ms);
}

export async function rebuildIndex(project: string, tree: FileNode | null) {
  if (!tree) return;
  const gen = ++rebuildGen;
  const files: string[] = [];
  flatten(tree, files);
  const tex = files.filter((f) => /\.(tex|ltx|sty|cls)$/i.test(f));
  const bibs = files.filter((f) => /\.bib$/i.test(f));
  const texts = await Promise.all(
    [...tex, ...bibs].map(async (f) => {
      const open = currentText(f);
      if (open !== null) return [f, open] as const;
      try {
        const t = await api.readText(project, f);
        return [f, t] as const;
      } catch {
        return [f, cache.get(f) ?? ""] as const;
      }
    }),
  );
  // A newer rebuild (or a project switch via clearIndex) started while we were reading: drop this one.
  if (gen !== rebuildGen) return;
  parsedTex.clear();
  parsedBib.clear();
  for (const [f, t0] of texts) {
    // Open documents may have been edited while files were being read: index their current text.
    const t = currentText(f) ?? t0;
    cache.set(f, t);
    if (/\.bib$/i.test(f)) parsedBib.set(f, parseBib(f, t));
    else parsedTex.set(f, parseTexFile(f, t));
  }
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
