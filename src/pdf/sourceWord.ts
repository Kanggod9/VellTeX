// Finds a word double-clicked in the PDF in the LaTeX source.
//
// SyncTeX only knows source *lines* (often a whole paragraph). The source around that line is turned
// into the text it typesets (commands dropped, accents and dashes resolved), keeping a map back to source
// offsets; then the clicked word is looked up there, and when it occurs more than once the occurrence
// whose neighbouring words best match the PDF's wins.

/** What the PDF side knows about the clicked word (see `PdfWord` in glyphs.ts). */
export interface ClickedWord {
  text: string;
  fragment: string;
  before: string[];
  after: string[];
}

/** 1-based line, 0-based column (UTF-16 units) and length of the word in the source. */
export interface SourceSpot { line: number; col: number; len: number }

const ACCENT_MARKS: Record<string, string> = {
  "'": "\u0301", "`": "\u0300", "^": "\u0302", '"': "\u0308", "~": "\u0303", "=": "\u0304", ".": "\u0307",
  u: "\u0306", v: "\u030C", H: "\u030B", c: "\u0327", k: "\u0328", r: "\u030A", d: "\u0323", b: "\u0331",
};
const SYMBOLS: Record<string, string> = {
  ss: "ß", o: "ø", O: "Ø", ae: "æ", AE: "Æ", oe: "œ", OE: "Œ", aa: "å", AA: "Å", l: "ł", L: "Ł", i: "ı", j: "ȷ",
  textendash: "–", textemdash: "—", ldots: "…", dots: "…", textellipsis: "…", LaTeX: "LaTeX", TeX: "TeX",
  textquoteright: "’", textquoteleft: "‘", textquotedblleft: "“", textquotedblright: "”",
};
/** Commands whose (first) argument is not typeset as text (and skipped completely). */
const SKIP_ARG = new Set([
  "label", "ref", "eqref", "pageref", "autoref", "cref", "Cref", "nameref", "begin", "end", "documentclass",
  "usepackage", "RequirePackage", "includegraphics", "input", "include", "bibliography", "bibliographystyle",
  "cite", "citep", "citet", "autocite", "textcite", "footcite", "nocite", "parencite", "citeauthor", "citeyear",
  "index", "color", "hspace", "vspace", "setlength", "addtolength", "setcounter", "addcontentsline",
  "newcommand", "renewcommand", "providecommand", "DeclareMathOperator",
]);
/** Commands that skip N leading non-text `{...}` arguments before their typeset text argument. */
const SKIP_LEADING_ARGS: Record<string, number> = {
  href: 1, textcolor: 1, foreignlanguage: 1, colorbox: 1,
  multicolumn: 2, multirow: 2,
};
/** Commands that always create a word boundary when dropped (preventing adjacent words from fusing). */
const SPACE_CMD = new Set([
  "hspace", "vspace", "quad", "qquad", "hfill", "hfil", "vfill", "par", "newline", "linebreak",
  "pagebreak", "clearpage", "cleardoublepage", "item", "footnote", "marginpar", "textsuperscript", "textsubscript",
  "cite", "citep", "citet", "autocite", "textcite", "footcite", "nocite", "parencite",
  "ref", "eqref", "pageref", "autoref", "cref", "Cref", "nameref",
]);
/** Sectioning / caption commands whose optional `[...]` short title is not typeset inline in the body. */
const SKIP_OPT_ARG = new Set([
  "part", "chapter", "section", "subsection", "subsubsection", "paragraph", "subparagraph", "caption", "item",
]);
/** Verbatim environments whose contents are typeset literally (no `%` comments or TeX commands). */
const VERBATIM_ENVS = new Set(["verbatim", "verbatim*", "lstlisting", "minted", "Verbatim", "BVerbatim"]);

interface Plain {
  text: string;
  /** Source offset range each plain character comes from. */
  from: number[];
  to: number[];
}

const isLetter = (c: string) => /[A-Za-z@]/.test(c);
const isCjk = (c: string) => /[\u3040-\u30FF\u3400-\u9FFF\uF900-\uFAFF\uAC00-\uD7AF]/.test(c);

/** The text that `src[start, end)` typesets, with a map back to source offsets. */
export function latexToPlain(src: string, start = 0, end = src.length): Plain {
  const out: Plain = { text: "", from: [], to: [] };
  // Looking back into a growing concatenation can copy the whole prefix at every space.
  let last = "";
  const emit = (s: string, a: number, b: number) => {
    if (!s.length) return;
    out.text += s;
    last = s[s.length - 1];
    for (let k = 0; k < s.length; k++) {
      out.from.push(a);
      out.to.push(b);
    }
  };
  const space = (a: number, b: number) => {
    if (last !== " ") emit(" ", a, b);
  };
  const skipOpt = (i: number) => {
    let k = i;
    while (k < end && /\s/.test(src[k])) k++;
    if (src[k] !== "[") return i;
    let depth = 0;
    for (; k < end; k++) {
      if (src[k] === "\\") k++;
      else if (src[k] === "[") depth++;
      else if (src[k] === "]" && --depth === 0) return k + 1;
    }
    return end;
  };
  const skipBrace = (i: number) => {
    let k = i;
    while (k < end && /\s/.test(src[k])) k++;
    if (src[k] !== "{") return i;
    let depth = 0;
    for (; k < end; k++) {
      if (src[k] === "\\") k++;
      else if (src[k] === "{") depth++;
      else if (src[k] === "}" && --depth === 0) return k + 1;
    }
    return end;
  };
  // Skips optional `[...]` groups then one `{...}` group starting at `i`; returns the index after it.
  const skipArg = (i: number) => {
    while (i < end) {
      const next = skipOpt(i);
      if (next === i) break;
      i = next;
    }
    return skipBrace(i);
  };
  const readBrace = (i: number): [string, number] | null => {
    let k = i;
    while (k < end && /\s/.test(src[k])) k++;
    if (src[k] !== "{") return null;
    const after = skipBrace(k);
    return [src.slice(k + 1, after - 1), after];
  };
  // Reads an accent's argument (`e`, `{e}`, ` e`, `{\i}`); returns [base letters, index after].
  const accentArg = (i: number): [string, number] => {
    while (i < end && src[i] === " ") i++;
    if (src[i] === "{") {
      const close = src.indexOf("}", i);
      if (close < 0 || close >= end) return ["", i];
      const inner = src.slice(i + 1, close).trim();
      const base = inner === "\\i" ? "i" : inner === "\\j" ? "j" : inner;
      return [base, close + 1];
    }
    if (src[i] === "\\" && (src[i + 1] === "i" || src[i + 1] === "j") && !isLetter(src[i + 2] ?? "")) return [src[i + 1], i + 2];
    return [src[i] ?? "", i + 1];
  };
  let i = start;
  while (i < end) {
    const c = src[i];
    if (c === "%") {
      // TeX ignores `%` through the newline AND leading spaces/tabs on the next line (joining words across `%\n`).
      const nl = src.indexOf("\n", i);
      if (nl < 0 || nl >= end) {
        i = end;
      } else {
        i = nl + 1;
        while (i < end && (src[i] === " " || src[i] === "\t")) i++;
      }
      continue;
    }
    if (c === "\\") {
      const n = src[i + 1] ?? "";
      if (isLetter(n)) {
        let j = i + 1;
        while (j < end && isLetter(src[j])) j++;
        const name = src.slice(i + 1, j);
        // Optional `*` variant (e.g. `\hspace*`, `\section*`, `\verb*`).
        const starred = src[j] === "*";
        const jAfter = starred ? j + 1 : j;
        if (name === "verb" && jAfter < end) {
          const delim = src[jAfter];
          let k = jAfter + 1;
          while (k < end && src[k] !== delim && src[k] !== "\n") {
            emit(src[k], k, k + 1);
            k++;
          }
          i = k < end && src[k] === delim ? k + 1 : k;
          continue;
        }
        if (name === "url") {
          const braced = readBrace(jAfter);
          if (braced) {
            const [urlText, after] = braced;
            const bodyStart = after - 1 - urlText.length;
            for (let k = 0; k < urlText.length; k++) emit(urlText[k], bodyStart + k, bodyStart + k + 1);
            i = after;
            continue;
          }
        }
        if (name.length === 1 && !starred && ACCENT_MARKS[name] && (src[j] === "{" || src[j] === " ")) {
          const [base, after] = accentArg(j);
          if (base) emit((base + ACCENT_MARKS[name]).normalize("NFC"), i, after);
          i = after;
          continue;
        }
        // A user macro can be named \constructor or \toString. Inherited
        // properties are neither typeset symbols nor argument counts.
        if (!starred && Object.prototype.hasOwnProperty.call(SYMBOLS, name)) {
          const afterSym = src[j] === "{" && src[j + 1] === "}" ? j + 2 : j;
          emit(SYMBOLS[name], i, afterSym);
          i = afterSym;
          continue;
        }
        if (name === "begin") {
          const env = readBrace(jAfter);
          if (env) {
            const [envName, afterEnv] = env;
            const trimmed = envName.trim();
            space(i, afterEnv);
            if (VERBATIM_ENVS.has(trimmed)) {
              const endTag = `\\end{${trimmed}}`;
              const closeIdx = src.indexOf(endTag, afterEnv);
              const stop = closeIdx >= 0 && closeIdx < end ? closeIdx : end;
              for (let k = afterEnv; k < stop; k++) {
                if (/\s/.test(src[k])) space(k, k + 1);
                else emit(src[k], k, k + 1);
              }
              i = closeIdx >= 0 && closeIdx < end ? closeIdx + endTag.length : end;
              continue;
            }
            let k = afterEnv;
            // Skip column specs / width args on tabular, array, minipage, etc.
            if (/^(?:tabular|tabularx|tabulary|longtable|array|minipage)\*?$/.test(trimmed)) {
              k = skipArg(k);
              if (/^(?:tabularx|tabulary)$/.test(trimmed)) k = skipBrace(k);
            } else {
              k = skipOpt(k);
            }
            i = k;
            continue;
          }
        }
        if (Object.prototype.hasOwnProperty.call(SKIP_LEADING_ARGS, name)) {
          let k = jAfter;
          k = skipOpt(k);
          for (let s = 0; s < SKIP_LEADING_ARGS[name]; s++) k = skipBrace(k);
          i = k;
          continue;
        }
        if (SKIP_ARG.has(name)) {
          let k = skipArg(jAfter);
          if (name === "setlength" || name === "addtolength" || name === "setcounter") k = skipBrace(k);
          else if (name === "addcontentsline") k = skipBrace(skipBrace(k));
          else if (name === "newcommand" || name === "renewcommand" || name === "providecommand") {
            k = skipOpt(k);
            k = skipOpt(k);
            k = skipBrace(k);
          }
          if (SPACE_CMD.has(name)) space(i, k);
          i = k;
          continue;
        }
        if (SPACE_CMD.has(name)) space(i, jAfter);
        i = SKIP_OPT_ARG.has(name) ? skipOpt(jAfter) : jAfter;
        continue;
      }
      if (n && "'`^\"~=.".includes(n)) {
        const [base, after] = accentArg(i + 2);
        if (base) emit((base + ACCENT_MARKS[n]).normalize("NFC"), i, after);
        i = after;
        continue;
      }
      if (n === "-" || n === "/") {
        i += 2; // discretionary hyphen, italic correction
        continue;
      }
      if ("%&#_${}".includes(n) && n) {
        emit(n, i, i + 2);
        i += 2;
        continue;
      }
      space(i, i + 2); // \\, \, \; \  …
      i += 2;
      continue;
    }
    if (c === "{" || c === "}") {
      i++;
      continue;
    }
    if (c === "~" || /\s/.test(c)) {
      // Single newlines between adjacent CJK characters do not insert spaces in xeCJK/luatexja.
      if (c === "\n" && last && isCjk(last) && i + 1 < end && isCjk(src[i + 1])) {
        i++;
        continue;
      }
      space(i, i + 1);
      i++;
      continue;
    }
    if (c === "-" && src[i + 1] === "-") {
      const triple = src[i + 2] === "-";
      emit(triple ? "—" : "–", i, i + (triple ? 3 : 2));
      i += triple ? 3 : 2;
      continue;
    }
    if ((c === "`" || c === "'") && src[i + 1] === c) {
      emit(c === "`" ? "“" : "”", i, i + 2);
      i += 2;
      continue;
    }
    emit(c === "`" ? "‘" : c === "'" ? "’" : c, i, i + 1);
    i++;
  }
  return out;
}

interface Token { word: string; from: number; to: number }

const WORD_RE = /[\p{L}\p{M}\p{N}]+(?:['’][\p{L}\p{M}\p{N}]+)*/gu;
const norm = (s: string) => s.normalize("NFC").replace(/’/g, "'");

function tokens(p: Plain): Token[] {
  const res: Token[] = [];
  for (const m of p.text.matchAll(WORD_RE)) {
    const a = m.index!;
    const b = a + m[0].length - 1;
    res.push({ word: norm(m[0]), from: p.from[a], to: p.to[b] });
  }
  return res;
}

/**
 * Weighted LCS similarity between `pdf` (PDF neighbouring words, nearest first) and `src` (source
 * neighbouring words, nearest first). Tolerates extra words on either side (e.g. expanded citations
 * or macros) without losing alignment on the remaining words.
 */
function contextScore(pdf: string[], src: string[]): number {
  const n = pdf.length;
  const m = src.length;
  if (!n || !m) return 0;
  const pdfL = pdf.map((w) => norm(w).toLowerCase());
  const srcL = src.map((w) => w.toLowerCase());
  const dp = Array.from({ length: n + 1 }, () => new Float64Array(m + 1));
  for (let k = 1; k <= n; k++) {
    const weight = 1 / (1 + 0.2 * (k - 1));
    for (let j = 1; j <= m; j++) {
      let best = Math.max(dp[k - 1][j], dp[k][j - 1]);
      if (pdfL[k - 1] === srcL[j - 1]) {
        const diag = dp[k - 1][j - 1] + weight;
        if (diag > best) best = diag;
      }
      dp[k][j] = best;
    }
  }
  return dp[n][m];
}

function lineStarts(src: string): number[] {
  const starts = [0];
  for (let i = src.indexOf("\n"); i !== -1; i = src.indexOf("\n", i + 1)) starts.push(i + 1);
  return starts;
}

function lineOf(starts: number[], offset: number): number {
  let lo = 0;
  let hi = starts.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (starts[mid] <= offset) lo = mid;
    else hi = mid - 1;
  }
  return lo + 1;
}

/**
 * Where `word` (double-clicked in the PDF) is in `src`, given the 1-based line SyncTeX reported.
 * Looks up to 4 lines either side of it; null when the word is not there.
 */
export function findWordInSource(src: string, line: number, word: ClickedWord): SourceSpot | null {
  const starts = lineStarts(src);
  const L = Math.max(1, Math.min(line, starts.length));
  const near = 4;
  const ctxLines = 30;
  const startOf = (l: number) => starts[Math.max(1, Math.min(l, starts.length)) - 1];
  const from = startOf(L - ctxLines);
  const to = L + ctxLines >= starts.length ? src.length : startOf(L + ctxLines + 1);
  const toks = tokens(latexToPlain(src, from, to));
  const lines = toks.map((t) => lineOf(starts, t.from));
  const targets = [...new Set([word.text, word.fragment].map(norm).filter(Boolean))];
  const hasContext = word.before.length + word.after.length > 0;
  for (const caseless of [false, true]) {
    for (const target of targets) {
      const want = caseless ? target.toLowerCase() : target;
      let best: { i: number; score: number } | null = null;
      for (let i = 0; i < toks.length; i++) {
        const dist = Math.abs(lines[i] - L);
        if (dist > near) continue;
        if ((caseless ? toks[i].word.toLowerCase() : toks[i].word) !== want) continue;
        const before = toks.slice(Math.max(0, i - 10), i).map((t) => t.word).reverse();
        const after = toks.slice(i + 1, i + 11).map((t) => t.word);
        const ctx = contextScore(word.before, before) + contextScore(word.after, after);
        // When the clicked word sits inside a sentence (has PDF neighbours), don't jump to an
        // unrelated occurrence on another line that shares little/no context (e.g. clicking
        // auto-generated "Figure" in "Figure 1:" matching prose "figure" on an adjacent line).
        if (hasContext && ((dist > 0 && (ctx === 0 || (caseless && ctx < 1))) || (caseless && ctx === 0))) continue;
        const score = ctx - 0.3 * dist;
        if (!best || score > best.score + 1e-9) best = { i, score };
      }
      if (best) {
        const t = toks[best.i];
        const ln = lines[best.i];
        return { line: ln, col: t.from - starts[ln - 1], len: t.to - t.from };
      }
    }
  }
  return null;
}
