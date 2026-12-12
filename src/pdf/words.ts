// Words in a page's glyph stream: segmentation (letters that touch, OT1 accents, apostrophes,
// line-end hyphens) and the word at a point. Pure code, so it is unit-tested without pdf.js.

/** One drawn glyph, in PDF user space (points, y upwards, page rotation not applied). */
export interface Glyph {
  /** Unicode text of the glyph (a ligature glyph gives several letters). */
  text: string;
  x0: number;
  x1: number;
  /** Baseline height. */
  base: number;
  /** Font size in points (as drawn). */
  size: number;
  space: boolean;
}

/** A rectangle in PDF user space (y upwards). */
export interface PdfBox { x0: number; y0: number; x1: number; y1: number }

/** The word at a point: its text, where it is drawn, and the words around it (for finding it in the source). */
export interface PdfWord {
  /** The whole word; a word hyphenated across two lines is joined ("observa-" + "tion" → "observation"). */
  text: string;
  /** The part of the word on the clicked line, without a line-end hyphen. */
  fragment: string;
  /** Boxes to highlight, one per line the word is on. */
  boxes: PdfBox[];
  /** Which of `boxes` was clicked. */
  clicked: number;
  /** Up to 8 words before and after it in reading order, nearest first. */
  before: string[];
  after: string[];
}

// Text-height proportions of the em box (pdf.js no longer exposes font ascent/descent).
export const ASCENT = 0.78;
export const DESCENT = 0.22;

// Spacing accents as drawn by OT1-encoded TeX fonts (accent glyph + base letter) → combining marks.
const ACCENT_MARKS: Record<string, string> = {
  "\u00B4": "\u0301", "\u02CA": "\u0301", "`": "\u0300", "\u02CB": "\u0300", "\u02C6": "\u0302", "^": "\u0302",
  "\u02DC": "\u0303", "~": "\u0303", "\u00A8": "\u0308", "\u00AF": "\u0304", "\u02C9": "\u0304", "\u02D8": "\u0306", "\u02D9": "\u0307",
  "\u02DA": "\u030A", "\u02C7": "\u030C", "\u02DD": "\u030B", "\u00B8": "\u0327", "\u02DB": "\u0328",
};
const WORD_CHARS = /^[\p{L}\p{M}\p{N}]+$/u;
const COMBINING_ONLY = /^[\p{M}]+$/u;
const HYPHENS = new Set(["-", "\u2010", "\u00AD"]);
const APOSTROPHES = new Set(["'", "’"]);

interface WordSpan { text: string; first: number; last: number; base: number; size: number; box: PdfBox }

const sameLine = (a: Glyph, b: Glyph) => Math.abs(a.base - b.base) < 0.3 * Math.max(a.size, b.size);
const touching = (a: Glyph, b: Glyph) => sameLine(a, b) && b.x0 - a.x1 < 0.12 * Math.max(a.size, b.size) && b.x1 > a.x0 - 0.05 * a.size;
const overlapping = (a: Glyph, b: Glyph, yTol = 0.3) =>
  Math.abs(a.base - b.base) < yTol * Math.max(a.size, b.size) &&
  Math.min(a.x1, b.x1) - Math.max(a.x0, b.x0) > 0.2 * Math.min(a.x1 - a.x0, b.x1 - b.x0);
const isLetters = (g: Glyph) => !g.space && WORD_CHARS.test(g.text.normalize("NFKC"));
const isCombiningMark = (g: Glyph) => !g.space && COMBINING_ONLY.test(g.text);
const normalizeAccentBase = (s: string, hasMark: boolean) =>
  hasMark ? s.replace(/\u0131/g, "i").replace(/\u0237/g, "j") : s;

/** Splits the glyph stream into words (maximal runs of touching letters, digits and attached accents). */
export function segmentWords(glyphs: Glyph[]): WordSpan[] {
  const words: WordSpan[] = [];
  let idx: number[] = []; // glyphs of the current word
  let text = "";
  let pending = ""; // accent marks waiting for their letter
  let lastLetter = -1; // the current word's last non-combining letter glyph
  const finish = () => {
    if (text) {
      const gs = idx.map((i) => glyphs[i]);
      const box = { x0: Math.min(...gs.map((g) => g.x0)), x1: Math.max(...gs.map((g) => g.x1)), y0: Infinity, y1: -Infinity };
      for (const g of gs) {
        box.y0 = Math.min(box.y0, g.base - DESCENT * g.size);
        box.y1 = Math.max(box.y1, g.base + ASCENT * g.size);
      }
      const ref = gs.find(isLetters) ?? gs[0];
      words.push({ text: text.normalize("NFC"), first: idx[0], last: idx[idx.length - 1], base: ref.base, size: ref.size, box });
    }
    idx = [];
    text = "";
    pending = "";
    lastLetter = -1;
  };
  for (let i = 0; i < glyphs.length; i++) {
    const g = glyphs[i];
    const next = i + 1 < glyphs.length ? glyphs[i + 1] : null;
    const mark = ACCENT_MARKS[g.text];
    if (mark && next && isLetters(next) && overlapping(g, next, 0.55)) {
      // An OT1 accent is drawn before its letter (sometimes raised above caps); the mark follows the letter.
      if (lastLetter >= 0 && !touching(glyphs[lastLetter], next)) finish();
      idx.push(i);
      pending += mark;
      continue;
    }
    if (mark && lastLetter >= 0 && idx.length > 0 && idx[idx.length - 1] === i - 1 && overlapping(glyphs[lastLetter], g, 0.55)) {
      idx.push(i);
      if (text.endsWith("\u0131")) text = text.slice(0, -1) + "i";
      else if (text.endsWith("\u0237")) text = text.slice(0, -1) + "j";
      text += mark;
      continue;
    }
    if (isLetters(g)) {
      const combining = isCombiningMark(g);
      if (combining && lastLetter >= 0 && idx.length > 0 && idx[idx.length - 1] === i - 1) {
        idx.push(i);
        if (text.endsWith("\u0131")) text = text.slice(0, -1) + "i";
        else if (text.endsWith("\u0237")) text = text.slice(0, -1) + "j";
        text += g.text;
        continue;
      }
      if (lastLetter >= 0 && !touching(glyphs[lastLetter], g) && !overlapping(glyphs[lastLetter], g)) finish();
      idx.push(i);
      const piece = normalizeAccentBase(g.text.normalize("NFKC"), pending.length > 0);
      text += piece + pending;
      pending = "";
      lastLetter = i;
      continue;
    }
    // An apostrophe between two letters (including an OT1 accented letter like l'école) stays inside the word.
    const nextLetter = next && isLetters(next)
      ? next
      : next && ACCENT_MARKS[next.text] && i + 2 < glyphs.length && isLetters(glyphs[i + 2]) && overlapping(next, glyphs[i + 2], 0.55)
        ? glyphs[i + 2]
        : null;
    if (APOSTROPHES.has(g.text) && lastLetter >= 0 && idx.length > 0 && idx[idx.length - 1] === i - 1 && nextLetter && touching(glyphs[lastLetter], g) && touching(g, nextLetter)) {
      idx.push(i);
      text += "'";
      lastLetter = i;
      continue;
    }
    finish();
  }
  finish();
  return words;
}

/** The word at `(x, y)` (PDF user space), or null when the point is not on text. */
export function wordAt(glyphs: Glyph[], x: number, y: number): PdfWord | null {
  const words = segmentWords(glyphs);
  let best = -1;
  let bestD = Infinity;
  for (let i = 0; i < words.length; i++) {
    const w = words[i];
    const s = w.size;
    if (y < w.base - 0.35 * s || y > w.base + 0.95 * s) continue;
    const dx = x < w.box.x0 ? w.box.x0 - x : x > w.box.x1 ? x - w.box.x1 : 0;
    if (dx > 0.6 * s) continue;
    const d = dx + 0.1 * Math.abs(y - (w.base + 0.3 * s));
    if (d < bestD) {
      bestD = d;
      best = i;
    }
  }
  if (best < 0) return null;
  const w = words[best];
  // A word broken by a line-end hyphen: join it with the first word of the next line.
  const hyphenAfter = (k: number) => {
    const end = words[k].last;
    const h = glyphs[end + 1];
    if (!h || !HYPHENS.has(h.text) || !touching(glyphs[end], h)) return false;
    // Skip any trailing space glyph emitted at the end of the line (e.g. XeLaTeX/tagpdf).
    let nextNonSpace = end + 2;
    while (nextNonSpace < glyphs.length && glyphs[nextNonSpace].space && sameLine(h, glyphs[nextNonSpace])) nextNonSpace++;
    const after = glyphs[nextNonSpace];
    if (after && sameLine(h, after)) return false;
    const nw = words[k + 1];
    if (!nw) return false;
    const nextFirst = glyphs[nw.first];
    if (sameLine(glyphs[end], nextFirst)) return false;
    const drop = words[k].base - nw.base;
    return drop > 0.4 * words[k].size && drop < 2.6 * Math.max(words[k].size, nw.size);
  };
  let start = best;
  let end = best;
  if (best > 0 && hyphenAfter(best - 1)) start = best - 1;
  else if (hyphenAfter(best)) end = best + 1;
  const parts = words.slice(start, end + 1);
  const ctx = (from: number, step: number) => {
    const res: string[] = [];
    for (let k = from; k >= 0 && k < words.length && res.length < 8; k += step) res.push(words[k].text);
    return res;
  };
  return {
    text: parts.map((p) => p.text).join(""),
    fragment: w.text,
    boxes: parts.map((p) => p.box),
    clicked: best - start,
    before: ctx(start - 1, -1),
    after: ctx(end + 1, 1),
  };
}
