// Imperative PDF viewer on top of pdf.js: lazy page rendering, HiDPI canvases, selectable TextLayer,
// in-PDF search & highlights, flicker-free reloads, scroll-anchor preservation across recompiles,
// SyncTeX highlights, and double-click coordinates in PDF points.
import * as pdfjs from "pdfjs-dist";
import { loadPdf } from "./document";
import type { PDFDocumentProxy, PDFDocumentLoadingTask, PDFPageProxy, RenderTask } from "pdfjs-dist";
import { pageGlyphs, wordAt, type Glyph, type PdfWord } from "./glyphs";
import { clearHighlights, highlightMatches, type SearchMatch } from "./highlights";

export type ZoomMode = "page-width" | "page-fit" | number;

// Search uses lowercased strings, but the TextLayer expects offsets into
// the original UTF-16. Some characters, such as İ, expand on lowercasing.
// Only build the map for a page with a hit and a changed string length.
function originalOffsets(text: string, foldedLength: number) {
  const offsets = new Uint32Array(foldedLength + 1);
  let pos = 0, original = 0;
  for (const ch of text) {
    const next = pos + ch.toLowerCase().length;
    offsets.fill(original, pos, next);
    pos = next;
    original += ch.length;
  }
  offsets[pos] = original;
  return offsets;
}

interface PageSlot {
  el: HTMLDivElement;
  canvas: HTMLCanvasElement | null;
  textEl: HTMLDivElement | null;
  textLayer: pdfjs.TextLayer | null;
  w: number; // PDF points at scale 1
  h: number;
  renderedKey: string;
  renderKey: string;
  renderPromise: Promise<void> | null;
  task: RenderTask | null;
  lastUsed: number;
}

const MAX_CACHED_CANVASES = 20;

export class PdfViewer {
  private doc: PDFDocumentProxy | null = null;
  private docTask: PDFDocumentLoadingTask | null = null;
  private slots: PageSlot[] = [];
  private pagesEl: HTMLDivElement;
  private io: IntersectionObserver;
  private visible = new Set<number>();
  private version = 0;
  private loading = false;
  private lruClock = 0;
  private pendingHighlight: { rects: { page: number; x: number; y: number; w: number; h: number }[]; ms: number } | null = null;
  private pageTexts: (string | null)[] = [];
  private searchQuery = "";
  private searchMatches: SearchMatch[] = [];
  private searchCursor = -1;
  private searchSeq = 0;
  private onScrollBound: () => void;
  private onDblBound: (e: MouseEvent) => void;
  private onMouseDownBound: (e: MouseEvent) => void;
  private onWheelBound: (e: WheelEvent) => void;
  private onCopyBound: (e: ClipboardEvent) => void;
  private glyphCache = new Map<number, Promise<Glyph[]>>();
  /** The double-clicked word's highlight: elements and their boxes in PDF points (top-left origin). */
  private wordHl: { el: HTMLElement; r: { x: number; y: number; w: number; h: number } }[] = [];
  private pickedWordText: string | null = null;
  private dblSeq = 0;
  scale = 1;
  zoom: ZoomMode = "page-width";
  dark = false;
  onPageChange?: (page: number, total: number) => void;
  /** A double-click at `(x, y)` (PDF points, top-left origin) on `page`, on `word` when it hit text. */
  onDoubleClick?: (page: number, x: number, y: number, word: PdfWord | null) => void;
  onScaleChange?: (scale: number) => void;
  onSearchChange?: (current: number, total: number) => void;

  constructor(private scroller: HTMLDivElement) {
    this.pagesEl = document.createElement("div");
    this.pagesEl.className = "pdf-pages";
    scroller.appendChild(this.pagesEl);
    this.io = new IntersectionObserver((entries) => {
      for (const e of entries) {
        const i = Number((e.target as HTMLElement).dataset.page) - 1;
        if (e.isIntersecting) this.visible.add(i);
        else this.visible.delete(i);
      }
      this.renderVisible();
    }, { root: scroller, rootMargin: "600px 0px" });
    this.onScrollBound = () => this.reportPage();
    this.onDblBound = (e) => void this.handleDbl(e);
    this.onMouseDownBound = (e) => {
      if (e.button !== 0) return;
      if (e.detail === 2 && (e.target as HTMLElement).closest(".pdf-page")) {
        // The word is selected exactly by handleDbl; the browser's own word selection follows the
        // TextLayer's approximate character positions.
        e.preventDefault();
      } else {
        this.clearWordPick();
      }
    };
    this.onWheelBound = (e) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      const next = Math.max(0.25, Math.min(5, this.scale * (e.deltaY < 0 ? 1.1 : 1 / 1.1)));
      this.setZoom(next);
    };
    this.onCopyBound = (e) => {
      if (!this.pickedWordText || !this.wordHl.length || !e.clipboardData) return;
      // Only override copy when focus/selection is inside the PDF scroller (or empty after double-click).
      const sel = window.getSelection();
      const anchor = sel?.anchorNode;
      if (anchor && !this.scroller.contains(anchor) && sel && !sel.isCollapsed) return;
      e.clipboardData.setData("text/plain", this.pickedWordText);
      e.preventDefault();
    };
    scroller.addEventListener("scroll", this.onScrollBound, { passive: true });
    scroller.addEventListener("dblclick", this.onDblBound);
    scroller.addEventListener("mousedown", this.onMouseDownBound);
    scroller.addEventListener("wheel", this.onWheelBound, { passive: false });
    document.addEventListener("copy", this.onCopyBound);
  }

  get pageCount() {
    return this.doc?.numPages ?? 0;
  }

  async load(data: ArrayBuffer) {
    const myVersion = ++this.version;
    this.loading = true;
    const anchor = this.captureAnchor();
    const task = loadPdf(data);
    let doc: PDFDocumentProxy;
    const sizes: { w: number; h: number }[] = [];
    try {
      doc = await task.promise;
      if (myVersion !== this.version) {
        task.destroy().catch(() => {});
        return;
      }
      for (let i = 1; i <= doc.numPages; i++) {
        const p = await doc.getPage(i);
        const vp = p.getViewport({ scale: 1 });
        sizes.push({ w: vp.width, h: vp.height });
        p.cleanup();
      }
      if (myVersion !== this.version) {
        task.destroy().catch(() => {});
        return;
      }
    } catch (err) {
      task.destroy().catch(() => {});
      if (myVersion === this.version) this.loading = false;
      throw err;
    }
    const oldTask = this.docTask;
    this.doc = doc;
    this.docTask = task;
    this.pageTexts = new Array(doc.numPages).fill(null);
    this.glyphCache.clear();
    this.clearWordPick();
    // Reuse page elements so the old canvases stay visible until the new ones are ready.
    while (this.slots.length > sizes.length) {
      const idx = this.slots.length - 1;
      const s = this.slots.pop()!;
      this.visible.delete(idx);
      s.task?.cancel();
      s.textLayer?.cancel();
      this.io.unobserve(s.el);
      s.el.remove();
    }
    sizes.forEach((sz, i) => {
      let s = this.slots[i];
      if (!s) {
        const el = document.createElement("div");
        el.className = "pdf-page";
        el.dataset.page = String(i + 1);
        const num = document.createElement("div");
        num.className = "pnum";
        num.textContent = String(i + 1);
        el.appendChild(num);
        this.pagesEl.appendChild(el);
        s = {
          el,
          canvas: null,
          textEl: null,
          textLayer: null,
          w: sz.w,
          h: sz.h,
          renderedKey: "",
          renderKey: "",
          renderPromise: null,
          task: null,
          lastUsed: 0,
        };
        this.slots.push(s);
        this.io.observe(el);
      }
      s.w = sz.w;
      s.h = sz.h;
      s.renderedKey = ""; // force re-render with the new document
      s.renderKey = "";
      s.renderPromise = null;
      s.task?.cancel();
      s.task = null;
      // The old text layer describes the previous PDF: detach it so search/copy never use stale offsets.
      s.textLayer?.cancel();
      s.textLayer = null;
    });
    this.loading = false;
    this.applyScale(false);
    this.restoreAnchor(anchor);
    this.renderVisible();
    oldTask?.destroy().catch(() => {});
    this.reportPage();
    if (this.pendingHighlight) {
      const pending = this.pendingHighlight;
      this.pendingHighlight = null;
      this.highlight(pending.rects, pending.ms);
    }
    if (this.searchQuery) {
      this.search(this.searchQuery, false).catch(() => {});
    }
  }

  clear() {
    this.version++;
    this.loading = false;
    this.pendingHighlight = null;
    this.visible.clear();
    this.glyphCache.clear();
    this.clearWordPick();
    this.searchSeq++;
    this.pageTexts = [];
    this.searchMatches = [];
    this.searchCursor = -1;
    this.onSearchChange?.(0, 0);
    for (const s of this.slots) {
      s.task?.cancel();
      s.textLayer?.cancel();
      if (s.canvas) {
        s.canvas.width = 0;
        s.canvas.height = 0;
      }
      this.io.unobserve(s.el);
      s.el.remove();
    }
    this.slots = [];
    this.docTask?.destroy().catch(() => {});
    this.docTask = null;
    this.doc = null;
    this.onPageChange?.(0, 0);
  }

  destroy() {
    this.clear();
    this.scroller.removeEventListener("scroll", this.onScrollBound);
    this.scroller.removeEventListener("dblclick", this.onDblBound);
    this.scroller.removeEventListener("mousedown", this.onMouseDownBound);
    this.scroller.removeEventListener("wheel", this.onWheelBound);
    document.removeEventListener("copy", this.onCopyBound);
    this.io.disconnect();
    this.pagesEl.remove();
  }

  private fitScale(): number {
    if (!this.slots.length) return 1;
    if (typeof this.zoom === "number") return this.zoom;
    if (this.scroller.clientWidth < 50) return this.scale || 1; // hidden (e.g. logs view open)
    const maxW = Math.max(...this.slots.map((s) => s.w));
    const width = this.scroller.clientWidth - 28;
    if (this.zoom === "page-width") return Math.max(0.2, width / maxW);
    const s0 = this.slots[0];
    return Math.max(0.2, Math.min(width / s0.w, (this.scroller.clientHeight - 30) / s0.h));
  }

  setZoom(z: ZoomMode) {
    const anchor = this.captureAnchor();
    this.zoom = z;
    this.applyScale(true);
    this.restoreAnchor(anchor);
    this.renderVisible();
  }

  /** Recompute scale after container resize (fit modes only). */
  relayout() {
    if (typeof this.zoom === "number") return;
    if (this.scroller.clientWidth < 50) return; // hidden (e.g. logs view open)
    const ns = this.fitScale();
    if (Math.abs(ns - this.scale) < 0.005) return;
    const anchor = this.captureAnchor();
    this.applyScale(true);
    this.restoreAnchor(anchor);
    this.renderVisible();
  }

  private applyScale(_userZoom: boolean) {
    this.scale = this.fitScale();
    for (const s of this.slots) {
      s.el.style.width = `${Math.floor(s.w * this.scale)}px`;
      s.el.style.height = `${Math.floor(s.h * this.scale)}px`;
      s.el.style.setProperty("--total-scale-factor", String(this.scale));
      s.el.classList.toggle("dark", this.dark);
      s.el.querySelectorAll(".sync-hl").forEach((el) => el.remove());
    }
    this.placeWordPick();
    this.onScaleChange?.(this.scale);
  }

  setDark(d: boolean) {
    this.dark = d;
    for (const s of this.slots) s.el.classList.toggle("dark", d);
  }

  private renderVisible() {
    if (!this.doc) return;
    const order = [...this.visible].sort((a, b) => a - b);
    for (const i of order) this.renderPage(i);
  }

  private evictFarCanvases() {
    const rendered: { idx: number; lastUsed: number }[] = [];
    for (let idx = 0; idx < this.slots.length; idx++) {
      const s = this.slots[idx];
      if (s.canvas && !this.visible.has(idx) && !s.renderPromise) {
        rendered.push({ idx, lastUsed: s.lastUsed });
      }
    }
    const totalWithCanvas = this.slots.filter((s) => s.canvas).length;
    if (totalWithCanvas <= MAX_CACHED_CANVASES) return;
    rendered.sort((a, b) => a.lastUsed - b.lastUsed);
    let toEvict = totalWithCanvas - MAX_CACHED_CANVASES;
    for (const { idx } of rendered) {
      if (toEvict <= 0) break;
      const s = this.slots[idx];
      s.task?.cancel();
      s.task = null;
      s.textLayer?.cancel();
      s.textLayer = null;
      if (s.canvas) {
        s.canvas.width = 0;
        s.canvas.height = 0;
        s.canvas.remove();
        s.canvas = null;
      }
      if (s.textEl) {
        s.textEl.remove();
        s.textEl = null;
      }
      s.renderedKey = "";
      toEvict--;
    }
  }

  private renderPage(i: number): Promise<void> {
    const s = this.slots[i];
    const doc = this.doc;
    if (!s || !doc) return Promise.resolve();
    const dpr = Math.min(window.devicePixelRatio || 1, 3);
    const scale = this.scale;
    const key = `${this.version}|${scale.toFixed(4)}|${dpr}`;
    if (s.renderedKey === key) {
      // Zoom returned to the displayed page while its replacement was still
      // pending. The cancelled request must never swap in a different scale.
      if (s.renderPromise) {
        s.renderKey = "";
        s.renderPromise = null;
        s.task?.cancel();
        s.task = null;
      }
      s.lastUsed = ++this.lruClock;
      return Promise.resolve();
    }
    if (s.renderKey === key && s.renderPromise) {
      return s.renderPromise;
    }
    s.renderKey = key;
    s.task?.cancel();
    s.textLayer?.cancel();
    // A scale can recur before getPage resolves. A matching key alone does
    // not identify which request owns the slot.
    const current = () => s.renderPromise === run && this.doc === doc;
    const run: Promise<void> = (async () => {
      let page: PDFPageProxy | null = null;
      try {
        page = await doc.getPage(i + 1);
      } catch {
        return;
      }
      if (!current()) return;
      try {
        const vp = page.getViewport({ scale: scale * dpr });
        const canvas = document.createElement("canvas");
        canvas.width = Math.floor(vp.width);
        canvas.height = Math.floor(vp.height);
        const task = page.render({ canvas, viewport: vp, background: "#ffffff" } as any);
        s.task = task;
        try {
          await task.promise;
        } catch {
          return; // cancelled
        }
        if (!current()) return;
        // Swap in the finished canvas (no blank flash), and remove any stale text layer from a prior PDF.
        s.renderedKey = "";
        if (s.canvas) {
          s.canvas.width = 0;
          s.canvas.height = 0;
          s.canvas.replaceWith(canvas);
        } else {
          s.el.insertBefore(canvas, s.el.firstChild);
        }
        s.canvas = canvas;
        s.task = null;
        if (s.textEl && !s.textLayer) {
          s.textEl.remove();
          s.textEl = null;
        }

        // Render selectable TextLayer at CSS pixel scale.
        const textVp = page.getViewport({ scale });
        const textEl = document.createElement("div");
        textEl.className = "textLayer";
        textEl.style.setProperty("--total-scale-factor", String(scale));
        const tl = new pdfjs.TextLayer({
          textContentSource: page.streamTextContent(),
          container: textEl,
          viewport: textVp,
        });
        s.textLayer = tl;
        try {
          await tl.render();
        } catch {
          return; // cancelled
        }
        if (!current()) return;
        if (s.textEl) s.textEl.replaceWith(textEl);
        else canvas.insertAdjacentElement("afterend", textEl);
        s.textEl = textEl;
        s.renderedKey = key;
        s.lastUsed = ++this.lruClock;
        if (this.pageTexts[i] === null) {
          this.pageTexts[i] = tl.textContentItemsStr.join("");
        }
        if (this.searchQuery) {
          this.highlightPageMatches(i);
        }
        this.evictFarCanvases();
      } finally {
        page?.cleanup();
      }
    })().finally(() => {
      if (s.renderPromise === run) {
        s.renderKey = "";
        s.renderPromise = null;
      }
    });
    s.renderPromise = run;
    return run;
  }

  /** Search all pages in the PDF (case-insensitive) and highlight matches in the TextLayer. */
  async search(query: string, jump = true): Promise<{ current: number; total: number }> {
    const seq = ++this.searchSeq;
    const q = query.trim();
    this.searchQuery = q;
    if (!q || !this.doc) {
      this.searchMatches = [];
      this.searchCursor = -1;
      for (let i = 0; i < this.slots.length; i++) this.clearPageHighlights(i);
      this.onSearchChange?.(0, 0);
      return { current: 0, total: 0 };
    }
    const doc = this.doc;
    const myVersion = this.version;
    // Keep writes on this document's array even if the PDF is replaced
    // while getTextContent is waiting for the worker.
    const pageTexts = this.pageTexts;
    const qLower = q.toLowerCase();
    const matches: SearchMatch[] = [];
    for (let i = 0; i < doc.numPages; i++) {
      if (seq !== this.searchSeq || myVersion !== this.version) return { current: 0, total: 0 };
      let text = pageTexts[i];
      if (text === null) {
        try {
          const p = await doc.getPage(i + 1);
          try {
            const tc = await p.getTextContent();
            text = (tc.items as any[]).map((it) => (typeof it.str === "string" ? it.str : "")).join("");
            pageTexts[i] = text;
          } finally {
            p.cleanup();
          }
        } catch {
          text = "";
        }
      }
      const lower = text.toLowerCase();
      let offsets: Uint32Array | undefined;
      let pos = 0;
      while (pos <= lower.length - qLower.length) {
        const hit = lower.indexOf(qLower, pos);
        if (hit === -1) break;
        let end = hit + qLower.length;
        if (lower.length !== text.length) {
          offsets ??= originalOffsets(text, lower.length);
          // A match ending inside an expansion covers that whole character.
          while (end < lower.length && offsets[end] === offsets[end - 1]) end++;
        }
        matches.push({ page: i, start: offsets?.[hit] ?? hit, end: offsets?.[end] ?? end });
        pos = end;
      }
    }
    if (seq !== this.searchSeq || myVersion !== this.version) return { current: 0, total: 0 };
    this.searchMatches = matches;
    if (!matches.length) {
      this.searchCursor = -1;
      for (let i = 0; i < this.slots.length; i++) this.clearPageHighlights(i);
      this.onSearchChange?.(0, 0);
      return { current: 0, total: 0 };
    }
    const curPage = this.currentVisiblePage() - 1;
    const firstFromHere = matches.findIndex((m) => m.page >= curPage);
    this.searchCursor = firstFromHere >= 0 ? firstFromHere : 0;
    for (let i = 0; i < this.slots.length; i++) {
      if (this.slots[i].textLayer) this.highlightPageMatches(i);
    }
    if (jump) {
      await this.scrollToActiveMatch();
      if (seq !== this.searchSeq || doc !== this.doc) return { current: 0, total: 0 };
    }
    this.onSearchChange?.(this.searchCursor + 1, matches.length);
    return { current: this.searchCursor + 1, total: matches.length };
  }

  async nextMatch(dir: 1 | -1 = 1) {
    if (!this.searchMatches.length) return;
    const prevPage = this.searchCursor >= 0 ? this.searchMatches[this.searchCursor]?.page : -1;
    this.searchCursor = (this.searchCursor + dir + this.searchMatches.length) % this.searchMatches.length;
    const nextPage = this.searchMatches[this.searchCursor].page;
    const matches = this.searchMatches;
    if (prevPage >= 0 && prevPage !== nextPage) this.highlightPageMatches(prevPage);
    this.highlightPageMatches(nextPage);
    await this.scrollToActiveMatch();
    if (matches === this.searchMatches) this.onSearchChange?.(this.searchCursor + 1, matches.length);
  }

  private async scrollToActiveMatch() {
    if (this.searchCursor < 0 || this.searchCursor >= this.searchMatches.length) return;
    const m = this.searchMatches[this.searchCursor];
    const s = this.slots[m.page];
    if (!s) return;
    if (!s.textLayer || !s.textEl) {
      const doc = this.doc;
      this.scroller.scrollTop = Math.max(0, s.el.offsetTop - 16);
      await this.renderPage(m.page);
      if (doc !== this.doc || this.searchMatches[this.searchCursor] !== m) return;
    }
    this.highlightPageMatches(m.page);
    const activeMark = s.textEl?.querySelector(".pdf-search-hl.active") as HTMLElement | null;
    if (activeMark) {
      activeMark.scrollIntoView({ block: "center", inline: "nearest", behavior: "smooth" });
    } else {
      this.scroller.scrollTo({ top: Math.max(0, s.el.offsetTop - 16), behavior: "smooth" });
    }
  }

  private clearPageHighlights(i: number) {
    const layer = this.slots[i]?.textLayer;
    if (layer) clearHighlights(layer);
  }

  private highlightPageMatches(i: number) {
    const s = this.slots[i];
    if (!s?.textLayer) return;
    if (!this.searchQuery || !this.searchMatches.length) return clearHighlights(s.textLayer);
    const complete = !!s.textEl && (!s.renderKey || s.renderKey === s.renderedKey);
    highlightMatches(s.textLayer, i, this.searchMatches, this.searchCursor, complete);
  }

  private currentVisiblePage(): number {
    if (!this.slots.length) return 1;
    const mid = this.scroller.scrollTop + this.scroller.clientHeight / 3;
    let p = 1;
    for (let i = 0; i < this.slots.length; i++) if (this.slots[i].el.offsetTop <= mid) p = i + 1;
    return p;
  }

  private captureAnchor(): { page: number; frac: number; left: number } | null {
    if (!this.slots.length) return null;
    const top = this.scroller.scrollTop;
    for (let i = 0; i < this.slots.length; i++) {
      const el = this.slots[i].el;
      if (el.offsetTop + el.offsetHeight > top) {
        return { page: i, frac: (top - el.offsetTop) / Math.max(1, el.offsetHeight), left: this.scroller.scrollLeft };
      }
    }
    return null;
  }

  private restoreAnchor(a: { page: number; frac: number; left: number } | null) {
    if (!a) return;
    const s = this.slots[Math.min(a.page, this.slots.length - 1)];
    if (!s) return;
    this.scroller.scrollTop = s.el.offsetTop + a.frac * s.el.offsetHeight;
    this.scroller.scrollLeft = a.left;
  }

  private reportPage() {
    if (!this.slots.length) return this.onPageChange?.(0, 0);
    this.onPageChange?.(this.currentVisiblePage(), this.slots.length);
  }

  goToPage(n: number) {
    const s = this.slots[n - 1];
    if (s) this.scroller.scrollTop = s.el.offsetTop - 10;
  }

  /** Scroll to and flash SyncTeX rectangles (PDF points, top-left origin). */
  highlight(rects: { page: number; x: number; y: number; w: number; h: number }[], ms = 1600) {
    if (!rects.length) return;
    if (this.loading || !this.slots.length) {
      this.pendingHighlight = { rects, ms };
      return;
    }
    const first = rects[0];
    const s0 = this.slots[first.page - 1];
    if (s0) {
      const y = s0.el.offsetTop + (first.y - 20) * this.scale;
      this.scroller.scrollTo({ top: Math.max(0, y - this.scroller.clientHeight / 3), behavior: "smooth" });
    }
    for (const r of rects) {
      const s = this.slots[r.page - 1];
      if (!s) continue;
      const hl = document.createElement("div");
      hl.className = "sync-hl";
      hl.style.left = `${(r.x - 2) * this.scale}px`;
      hl.style.top = `${(r.y - 2) * this.scale}px`;
      hl.style.width = `${Math.max(8, r.w + 4) * this.scale}px`;
      hl.style.height = `${Math.max(6, r.h + 4) * this.scale}px`;
      hl.style.animationDuration = `${ms}ms`;
      s.el.appendChild(hl);
      window.setTimeout(() => hl.remove(), ms + 50);
    }
  }

  private glyphsFor(page: PDFPageProxy, index: number): Promise<Glyph[]> {
    let p = this.glyphCache.get(index);
    if (!p) {
      p = pageGlyphs(page);
      this.glyphCache.set(index, p);
      p.catch(() => {
        if (this.glyphCache.get(index) === p) this.glyphCache.delete(index);
      });
    }
    return p;
  }

  /** Removes the double-clicked word's highlight and selection. */
  clearWordPick() {
    this.dblSeq++;
    this.pickedWordText = null;
    for (const h of this.wordHl) h.el.remove();
    this.wordHl = [];
    this.scroller.classList.remove("word-picked");
  }

  /** Positions the word highlight for the current zoom (it survives the pane being resized). */
  private placeWordPick() {
    for (const { el, r } of this.wordHl) {
      el.style.left = `${r.x * this.scale}px`;
      el.style.top = `${r.y * this.scale}px`;
      el.style.width = `${r.w * this.scale}px`;
      el.style.height = `${r.h * this.scale}px`;
    }
  }

  private async handleDbl(e: MouseEvent) {
    const target = (e.target as HTMLElement).closest(".pdf-page") as HTMLDivElement | null;
    const doc = this.doc;
    if (!target || !doc) return;
    const seq = ++this.dblSeq;
    const pageNo = Number(target.dataset.page);
    const r = target.getBoundingClientRect();
    let x = (e.clientX - r.left) / this.scale;
    let y = (e.clientY - r.top) / this.scale;
    let word: PdfWord | null = null;
    try {
      const page = await doc.getPage(pageNo);
      if (seq !== this.dblSeq || doc !== this.doc) return;
      const glyphs = await this.glyphsFor(page, pageNo - 1);
      if (seq !== this.dblSeq || doc !== this.doc) return;
      const vp = page.getViewport({ scale: 1 });
      const [px, py] = vp.convertToPdfPoint(x, y) as [number, number];
      word = wordAt(glyphs, px, py);
      if (word) {
        const rects = word.boxes.map((b) => {
          const [ax, ay] = vp.convertToViewportPoint(b.x0, b.y0) as [number, number];
          const [bx, by] = vp.convertToViewportPoint(b.x1, b.y1) as [number, number];
          return { x: Math.min(ax, bx), y: Math.min(ay, by), w: Math.abs(bx - ax), h: Math.abs(by - ay) };
        });
        this.showWordPick(pageNo, rects, word, rects[word.clicked]);
        const c = rects[word.clicked];
        x = c.x + c.w / 2;
        y = c.y + c.h / 2;
      }
    } catch {
      word = null; // fall back to the click position alone
    }
    if (seq !== this.dblSeq || doc !== this.doc) return;
    this.onDoubleClick?.(pageNo, x, y, word);
  }

  /** Highlights the word's exact glyph boxes and selects its text in the TextLayer for copying. */
  private showWordPick(pageNo: number, rects: { x: number; y: number; w: number; h: number }[], word: PdfWord, clicked: { x: number; y: number; w: number; h: number }) {
    // Clear existing highlight without bumping dblSeq (called inside handleDbl before onDoubleClick).
    for (const h of this.wordHl) h.el.remove();
    this.wordHl = [];
    this.scroller.classList.remove("word-picked");
    this.pickedWordText = word.text;
    const s = this.slots[pageNo - 1];
    if (!s) return;
    for (const r of rects) {
      const el = document.createElement("div");
      el.className = "word-hl";
      s.el.appendChild(el);
      this.wordHl.push({ el, r });
    }
    this.placeWordPick();
    const sel = window.getSelection();
    sel?.removeAllRanges();
    if (!s.textEl || !sel) return;
    // The TextLayer's characters are only roughly where the glyphs are: find the word's text near the
    // character at its centre, normalizing ligatures/quotes, then select it (copy listener also provides word.text).
    const box = s.el.getBoundingClientRect();
    const cx = box.left + (clicked.x + clicked.w / 2) * this.scale;
    const cy = box.top + (clicked.y + clicked.h / 2) * this.scale;
    const caret = caretAt(cx, cy);
    if (!caret || !(caret.node instanceof Text) || !s.textEl.contains(caret.node)) return;
    const raw = caret.node.data;
    // Map normalized indices back to raw UTF-16 offsets so ligatures (ﬁ→fi) and curly quotes (’→') still match.
    let normData = "";
    const mapStart: number[] = [];
    const mapEnd: number[] = [];
    for (let i = 0; i < raw.length; ) {
      const cp = raw.codePointAt(i)!;
      const step = cp > 0xffff ? 2 : 1;
      const piece = raw.slice(i, i + step).normalize("NFKC").replace(/’/g, "'");
      for (let k = 0; k < piece.length; k++) {
        normData += piece[k];
        mapStart.push(i);
        mapEnd.push(i + step);
      }
      i += step;
    }
    const frag = word.fragment.normalize("NFKC").replace(/’/g, "'");
    let best = -1;
    for (let i = normData.indexOf(frag); i >= 0; i = normData.indexOf(frag, i + 1)) {
      const before = normData[i - 1] ?? " ";
      const after = normData[i + frag.length] ?? " ";
      if (/[\p{L}\p{M}\p{N}]/u.test(before) || /[\p{L}\p{M}\p{N}]/u.test(after)) continue;
      if (best < 0 || Math.abs(mapStart[i] - caret.offset) < Math.abs(mapStart[best] - caret.offset)) best = i;
    }
    if (best < 0 || best + frag.length - 1 >= mapEnd.length) return;
    const range = document.createRange();
    range.setStart(caret.node, mapStart[best]);
    range.setEnd(caret.node, mapEnd[best + frag.length - 1]);
    sel.addRange(range);
    this.scroller.classList.add("word-picked");
  }
}

function caretAt(x: number, y: number): { node: Node; offset: number } | null {
  const d = document as any;
  if (typeof d.caretPositionFromPoint === "function") {
    const p = d.caretPositionFromPoint(x, y);
    return p ? { node: p.offsetNode, offset: p.offset } : null;
  }
  if (typeof d.caretRangeFromPoint === "function") {
    const r: Range | null = d.caretRangeFromPoint(x, y);
    return r ? { node: r.startContainer, offset: r.startOffset } : null;
  }
  return null;
}
