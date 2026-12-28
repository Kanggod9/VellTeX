// LaTeX language support for CodeMirror 6: syntax highlighting, folding, outline parsing.
import { StreamLanguage, HighlightStyle, syntaxHighlighting, foldService, LanguageSupport } from "@codemirror/language";
import { stex } from "@codemirror/legacy-modes/mode/stex";
import { tags as t } from "@lezer/highlight";
import type { EditorState, Text } from "@codemirror/state";

export const latexLanguage = StreamLanguage.define(stex);

export const latexHighlightDark = HighlightStyle.define([
  { tag: t.keyword, color: "#7cb7ff" },
  { tag: t.tagName, color: "#7cb7ff" },
  { tag: t.atom, color: "#d7a6ff" },
  { tag: t.bracket, color: "#a9b3be" },
  { tag: t.comment, color: "#6f8f6f", fontStyle: "italic" },
  { tag: t.string, color: "#e9c46a" },
  { tag: t.number, color: "#f4a261" },
  { tag: t.variableName, color: "#e6e6e6" },
  { tag: t.special(t.variableName), color: "#56d4bc" },
  { tag: t.meta, color: "#f28b82" },
  { tag: t.invalid, color: "#ff6b6b" },
]);

export const latexHighlightLight = HighlightStyle.define([
  { tag: t.keyword, color: "#1d4ed8" },
  { tag: t.tagName, color: "#1d4ed8" },
  { tag: t.atom, color: "#7c3aed" },
  { tag: t.bracket, color: "#4b5563" },
  { tag: t.comment, color: "#5f7f5f", fontStyle: "italic" },
  { tag: t.string, color: "#b45309" },
  { tag: t.number, color: "#c2410c" },
  { tag: t.variableName, color: "#111827" },
  { tag: t.special(t.variableName), color: "#0f766e" },
  { tag: t.meta, color: "#b91c1c" },
  { tag: t.invalid, color: "#dc2626" },
]);

const SECTION_LEVEL: Record<string, number> = {
  part: 0, chapter: 1, section: 2, subsection: 3, subsubsection: 4, paragraph: 5, subparagraph: 6,
};
const SECTION_RE = /\\(part|chapter|section|subsection|subsubsection|paragraph|subparagraph)\*?\s*(?:\[[^\]]*\])?\s*\{/;

function stripComment(line: string): string {
  if (!line.includes("%")) return line;
  for (let i = 0; i < line.length; i++) {
    if (line[i] === "\\") { i++; continue; }
    if (line[i] === "%") return line.slice(0, i);
  }
  return line;
}

// CodeMirror reuses unchanged subtrees across edits. Includes are line-local,
// so a change only requires parsing the edited leaves and combining their ancestors.
const includesByText = new WeakMap<Text, readonly string[]>();
const noIncludes: readonly string[] = [];

export function extractIncludes(source: string | Text): readonly string[] {
  if (typeof source === "string") return includesInString(source);
  const cached = includesByText.get(source);
  if (cached) return cached;
  let result: readonly string[];
  if (source.children) {
    let names: Set<string> | undefined;
    for (const child of source.children) {
      for (const name of extractIncludes(child)) (names ??= new Set()).add(name);
    }
    result = names ? [...names] : noIncludes;
  } else {
    result = includesInString(source.toString());
  }
  includesByText.set(source, result);
  return result;
}

function includesInString(tex: string): readonly string[] {
  let at = tex.indexOf("\\include");
  if (at === -1) return noIncludes;
  const seen = new Set<string>();
  const re = /\\include\s*\{([^}]+)\}/g;
  while (at !== -1) {
    const start = tex.lastIndexOf("\n", at) + 1;
    const end = tex.indexOf("\n", at);
    const line = tex.slice(start, end < 0 ? tex.length : end - Number(tex[end - 1] === "\r"));
    const code = stripComment(line);
    let m: RegExpExecArray | null;
    while ((m = re.exec(code))) {
      const name = m[1].trim();
      if (name) seen.add(name);
    }
    at = end < 0 ? -1 : tex.indexOf("\\include", end + 1);
  }
  return [...seen];
}

/** Fold \begin{x}…\end{x} blocks and sections. */
const latexFold = foldService.of((state: EditorState, lineStart: number, lineEnd: number) => {
  const line = state.doc.lineAt(lineStart);
  const text = stripComment(line.text);
  const env = /\\begin\{([^}]+)\}/.exec(text);
  if (env && !text.includes(`\\end{${env[1]}}`)) {
    const name = env[1];
    let depth = 0, n = line.number - 1;
    const re = /\\(begin|end)\{([^}]+)\}/g;
    const stop = Math.min(state.doc.lines, line.number + 5000);
    for (const raw of state.doc.iterLines(line.number, stop + 1)) {
      n++;
      if (!raw.includes("\\begin") && !raw.includes("\\end")) continue;
      const l = stripComment(raw);
      let m: RegExpExecArray | null;
      while ((m = re.exec(l))) {
        if (m[2] !== name) continue;
        if (m[1] === "begin") depth++;
        else {
          depth--;
          if (depth === 0) {
            if (n === line.number) return null;
            const endLine = state.doc.line(n);
            return { from: lineEnd, to: endLine.from + Math.max(0, endLine.text.indexOf("\\end")) };
          }
        }
      }
    }
    return null;
  }
  const sec = SECTION_RE.exec(text);
  if (sec && line.number < state.doc.lines) {
    const level = SECTION_LEVEL[sec[1]];
    let last = line.number, n = line.number;
    for (const raw of state.doc.iterLines(line.number + 1)) {
      n++;
      const l = stripComment(raw);
      const s2 = SECTION_RE.exec(l);
      if ((s2 && SECTION_LEVEL[s2[1]] <= level) || /\\end\{document\}|\\appendix|\\bibliography\{|\\printbibliography/.test(l)) break;
      if (raw.trim() !== "") last = n;
    }
    if (last > line.number) return { from: lineEnd, to: state.doc.line(last).to };
  }
  return null;
});

export function latex(dark: boolean) {
  return [
    new LanguageSupport(latexLanguage, [latexFold]),
    syntaxHighlighting(dark ? latexHighlightDark : latexHighlightLight),
  ];
}

export interface OutlineItem { title: string; level: number; line: number; from: number; kind: string }

/** Parse sectioning commands (and the labelled figure/table captions) from a document. */
export function parseOutline(text: string): OutlineItem[] {
  const items: OutlineItem[] = [];
  const lines = text.split("\n");
  let offset = 0;
  for (let i = 0; i < lines.length; i++) {
    const l = stripComment(lines[i]);
    const m = SECTION_RE.exec(l);
    if (m) {
      // read balanced title (may contain braces)
      let j = m.index + m[0].length;
      let depth = 1;
      let title = "";
      let src = l;
      let k = i;
      while (depth > 0) {
        if (j >= src.length) {
          k++;
          if (k >= lines.length || k > i + 5) break;
          src = stripComment(lines[k]);
          j = 0;
          title += " ";
          continue;
        }
        const ch = src[j];
        if (ch === "{") depth++;
        else if (ch === "}") { depth--; if (depth === 0) break; }
        title += ch;
        j++;
      }
      items.push({ title: cleanTitle(title), level: SECTION_LEVEL[m[1]], line: i + 1, from: offset + m.index, kind: m[1] });
    }
    offset += lines[i].length + 1;
  }
  return items;
}

function cleanTitle(s: string): string {
  return s
    .replace(/\\(textbf|textit|emph|texttt|textsc|mathrm|mathbf|text)\{([^}]*)\}/g, "$2")
    .replace(/\\label\{[^}]*\}/g, "")
    .replace(/\\[a-zA-Z]+\*?/g, "")
    .replace(/[{}]/g, "")
    .replace(/\s+/g, " ")
    .trim() || "(untitled)";
}
