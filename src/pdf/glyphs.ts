// Exact glyph boxes for a PDF page and the word under a point.
//
// pdf.js's TextLayer lays each text run out in a substitute font stretched to the run's width, so
// inside a run (often a whole line of TeX output) the characters drift from the glyphs drawn on the
// canvas: a double-clicked word's selection covers part of the word, or a neighbouring space. Here the
// page's operator list is replayed with the same text positioning arithmetic as pdf.js's canvas
// renderer (CanvasGraphics.showText), which gives every glyph's true horizontal extent.
import * as pdfjs from "pdfjs-dist";
import type { PDFPageProxy } from "pdfjs-dist";
import type { Glyph } from "./words";

export { wordAt, type Glyph, type PdfWord, type PdfBox } from "./words";

type Matrix = number[]; // [a, b, c, d, e, f]

const mul = (m: Matrix, n: Matrix): Matrix => pdfjs.Util.transform(m, n) as Matrix;
const apply = (m: Matrix, x: number, y: number): [number, number] => [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];

interface TextState {
  ctm: Matrix;
  tm: Matrix;
  x: number;
  y: number;
  lineX: number;
  lineY: number;
  font: any;
  fontSize: number;
  fontDirection: number;
  fontMatrix: Matrix;
  charSpacing: number;
  wordSpacing: number;
  hScale: number;
  leading: number;
  rise: number;
  renderMode: number;
}

const IDENTITY: Matrix = [1, 0, 0, 1, 0, 0];

function initialState(): TextState {
  return {
    ctm: IDENTITY, tm: IDENTITY, x: 0, y: 0, lineX: 0, lineY: 0, font: null, fontSize: 0, fontDirection: 1,
    fontMatrix: [0.001, 0, 0, 0.001, 0, 0], charSpacing: 0, wordSpacing: 0, hScale: 1, leading: 0, rise: 0, renderMode: 0,
  };
}

async function fontObject(page: PDFPageProxy, name: string): Promise<any> {
  const objs = (page as any).commonObjs;
  if (!objs) return null;
  if (objs.has(name)) return objs.get(name);
  return new Promise((resolve) => {
    let settled = false;
    const done = (v: any) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(v);
    };
    const timer = setTimeout(() => done(null), 2000);
    try {
      objs.get(name, (f: any) => done(f), () => done(null));
    } catch {
      done(null);
    }
  });
}

/** The page's glyphs in drawing order. */
export async function pageGlyphs(page: PDFPageProxy): Promise<Glyph[]> {
  const ops = await page.getOperatorList();
  const O = pdfjs.OPS as Record<string, number>;
  const fontNames = new Set<string>();
  for (let i = 0; i < ops.fnArray.length; i++) {
    if (ops.fnArray[i] === O.setFont) fontNames.add(ops.argsArray[i][0] as string);
  }
  const fonts = new Map<string, any>();
  await Promise.all([...fontNames].map(async (name) => { fonts.set(name, await fontObject(page, name)); }));
  const out: Glyph[] = [];
  const stack: TextState[] = [];
  let st = initialState();
  for (let i = 0; i < ops.fnArray.length; i++) {
    const fn = ops.fnArray[i];
    const a = ops.argsArray[i] as any[];
    switch (fn) {
      case O.save:
        stack.push({ ...st });
        break;
      case O.restore:
        if (stack.length) st = stack.pop()!;
        break;
      case O.transform:
        st.ctm = mul(st.ctm, a as Matrix);
        break;
      case O.paintFormXObjectBegin:
        stack.push({ ...st });
        if (a[0] && a[0].length === 6) st.ctm = mul(st.ctm, Array.from(a[0]) as Matrix);
        break;
      case O.paintFormXObjectEnd:
        if (stack.length) st = stack.pop()!;
        break;
      case O.beginText:
        st.tm = IDENTITY;
        st.x = st.lineX = 0;
        st.y = st.lineY = 0;
        break;
      case O.setFont: {
        const font = fonts.get(a[0]);
        let size = a[1] as number;
        st.fontDirection = size < 0 ? -1 : 1;
        if (size < 0) size = -size;
        st.font = font;
        st.fontSize = size;
        st.fontMatrix = (font?.fontMatrix as Matrix) || [0.001, 0, 0, 0.001, 0, 0];
        break;
      }
      case O.setTextMatrix:
        st.tm = Array.from(a[0] as ArrayLike<number>) as Matrix;
        st.x = st.lineX = 0;
        st.y = st.lineY = 0;
        break;
      case O.moveText:
        st.x = st.lineX += a[0];
        st.y = st.lineY += a[1];
        break;
      case O.setLeadingMoveText:
        st.leading = a[1];
        st.x = st.lineX += a[0];
        st.y = st.lineY += a[1];
        break;
      case O.nextLine:
        st.x = st.lineX += 0;
        st.y = st.lineY += st.leading;
        break;
      case O.setLeading:
        st.leading = -a[0];
        break;
      case O.setCharSpacing:
        st.charSpacing = a[0];
        break;
      case O.setWordSpacing:
        st.wordSpacing = a[0];
        break;
      case O.setHScale:
        st.hScale = a[0] / 100;
        break;
      case O.setTextRise:
        st.rise = a[0];
        break;
      case O.setTextRenderingMode:
        st.renderMode = a[0];
        break;
      case O.showText:
      case O.showSpacedText:
        showText(st, a[0], out);
        break;
    }
  }
  return out;
}

function showText(st: TextState, glyphs: any[], out: Glyph[]) {
  const font = st.font;
  if (!font || st.fontSize === 0 || !Array.isArray(glyphs)) return;
  const invisible = st.renderMode === 3;
  const vertical = Boolean(font.vertical);
  const textHScale = st.hScale * st.fontDirection;
  const widthAdvanceScale = st.fontSize * st.fontMatrix[0];
  const m = mul(st.ctm, st.tm);
  const size = Math.hypot(m[2], m[3]) * st.fontSize;
  let x = 0;
  for (const g of glyphs) {
    if (typeof g === "number") {
      x += (vertical ? 1 : -1) * g * st.fontSize / 1000;
      continue;
    }
    const spacing = (g.isSpace ? st.wordSpacing : 0) + st.charSpacing;
    const w = (g.width ?? 0) * widthAdvanceScale;
    if (!vertical && !invisible) {
      const lx = st.x + x * textHScale;
      const ly = st.y + st.rise;
      const [ax, ay] = apply(m, lx, ly);
      const [bx] = apply(m, lx + w * textHScale, ly);
      const text = typeof g.unicode === "string" ? g.unicode : "";
      if (text) out.push({ text, x0: Math.min(ax, bx), x1: Math.max(ax, bx), base: ay, size, space: Boolean(g.isSpace) || /^\s+$/.test(text) });
    }
    x += vertical ? -(g.vmetric?.[0] ?? 0) * widthAdvanceScale - spacing * st.fontDirection : w + spacing * st.fontDirection;
  }
  if (vertical) st.y -= x;
  else st.x += x * textHScale;
}
