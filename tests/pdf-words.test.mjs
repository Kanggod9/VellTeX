import assert from "node:assert/strict";
import { after, test } from "node:test";
import { createServer } from "vite";

// Word picking in the PDF and finding the word in the LaTeX source (src/pdf/words.ts, src/pdf/sourceWord.ts).
const server = await createServer({
  configFile: false,
  server: { middlewareMode: true, hmr: false, watch: null, ws: false },
  optimizeDeps: { noDiscovery: true, include: [] },
});
after(() => server.close());
const { segmentWords, wordAt } = await server.ssrLoadModule("/src/pdf/words.ts");
const { findWordInSource, latexToPlain } = await server.ssrLoadModule("/src/pdf/sourceWord.ts");
const { highlightMatches, clearHighlights } = await server.ssrLoadModule("/src/pdf/highlights.ts");

// Exercise real search and selection logic. Only the PDF worker and glyph
// extraction are replaced, so a test can control the exact completion order.
const testViewer = await createServer({
  configFile: false,
  server: { middlewareMode: true, hmr: false, watch: null, ws: false },
  optimizeDeps: { noDiscovery: true, include: [] },
  plugins: [{
    name: "pdf-page-promises",
    enforce: "pre",
    resolveId(id, importer) {
      if (importer?.endsWith("/src/pdf/viewer.ts") && ["pdfjs-dist", "./document", "./glyphs"].includes(id)) {
        return "\0viewer-dependencies";
      }
    },
    load(id) {
      if (id === "\0viewer-dependencies") {
        return "export const loadPdf = data => data, pageGlyphs = page => page.glyphs(), wordAt = () => null;";
      }
    },
  }],
});
after(() => testViewer.close());
const { PdfViewer } = await testViewer.ssrLoadModule("/src/pdf/viewer.ts");

function readerWith(text) {
  return Object.assign(Object.create(PdfViewer.prototype), {
    doc: { numPages: 1 }, version: 1, pageTexts: [text], searchSeq: 0, searchCursor: -1,
    slots: [], currentVisiblePage: () => 1, glyphCache: new Map(), scale: 1, dblSeq: 0,
  });
}

test("PDF search cannot write a late text extraction into the next document", async () => {
  const v = readerWith(null);
  const content = Promise.withResolvers();
  let cleaned = 0;
  v.doc.getPage = async () => ({ getTextContent: () => content.promise, cleanup: () => cleaned++ });
  const pending = v.search("old", false);
  await Promise.resolve();
  v.doc = { numPages: 1, getPage: async () => ({
    getTextContent: async () => ({ items: [{ str: "updated" }] }), cleanup() {},
  }) };
  v.version++;
  v.pageTexts = [null];
  content.resolve({ items: [{ str: "old" }] });
  await pending;
  assert.equal(cleaned, 1);
  assert.deepEqual(v.pageTexts, [null]);
  assert.deepEqual(await v.search("updated", false), { current: 1, total: 1 });
});

test("a late search jump cannot publish an obsolete count or scroll a replaced result", async () => {
  const v = readerWith("x x y");
  const rendered = Promise.withResolvers();
  const notices = [];
  let scrolled = 0;
  v.slots = [{ el: { offsetTop: 32 } }];
  v.scroller = { scrollTo() { scrolled++; } };
  v.renderPage = () => rendered.promise;
  v.onSearchChange = (...args) => notices.push(args);
  const pending = v.search("x");
  await v.search("y", false);
  rendered.resolve();
  await pending;
  assert.deepEqual(notices, [[1, 1]]);
  assert.equal(scrolled, 0);
});

test("PDF search positions stay in original UTF-16 offsets after case expansion", async () => {
  const v = readerWith("İx 🐘 İXİx ΣΟΣ");
  for (const [needle, positions] of [
    ["x", [[1, 2], [7, 8], [9, 10]]],
    ["i", [[0, 1], [6, 7], [8, 9]]],
    ["İx", [[0, 2], [6, 8], [8, 10]]],
    ["\u0307", [[0, 1], [6, 7], [8, 9]]],
    ["🐘", [[3, 5]]],
    ["σος", [[11, 14]]],
  ]) {
    await v.search(needle, false);
    assert.deepEqual(v.searchMatches, positions.map(([start, end]) => ({ page: 0, start, end })), needle);
  }
});

test("a stale double click cannot seed a replacement document's glyph cache", async () => {
  const v = readerWith(null);
  const pending = Promise.withResolvers();
  v.doc.getPage = () => pending.promise;
  const click = v.handleDbl({ clientX: 0, clientY: 0, target: { closest: () => ({
    dataset: { page: "1" }, getBoundingClientRect: () => ({ left: 0, top: 0 }),
  }) } });
  v.dblSeq++;
  v.doc = { numPages: 1 };
  let reads = 0;
  pending.resolve({ glyphs() { reads++; return Promise.resolve([]); } });
  await click;
  assert.equal(reads, 0);
  assert.equal(v.glyphCache.size, 0);
});

test("rejection from a previous document cannot discard the current glyph lookup", async () => {
  const v = readerWith(null);
  const old = Promise.withResolvers();
  const earlier = v.glyphsFor({ glyphs: () => old.promise }, 0);
  v.glyphCache.clear();
  const current = v.glyphsFor({ glyphs: () => Promise.resolve([]) }, 0);
  old.reject(new Error("cancelled"));
  await assert.rejects(earlier, /cancelled/);
  assert.strictEqual(v.glyphCache.get(0), current);
});

function deferredPages(t) {
  const prior = globalThis.window;
  globalThis.window = { devicePixelRatio: 1 };
  t.after(() => { globalThis.window = prior; });
  const view = readerWith(null);
  const slot = { renderKey: "", renderedKey: "", renderPromise: null };
  view.slots = [slot];
  const pages = [];
  view.doc.getPage = () => {
    const gate = Promise.withResolvers();
    pages.push(gate);
    return gate.promise;
  };
  return { view, slot, pages };
}

test("returning to a rendered zoom cancels the pending replacement", async t => {
  const { view, slot, pages } = deferredPages(t);
  slot.renderedKey = "1|1.0000|1";
  view.scale = 2;
  const abandoned = view.renderPage(0);
  view.scale = 1;
  await view.renderPage(0);
  pages[0].resolve({ getViewport() { assert.fail("rendered a stale zoom"); }, cleanup() {} });
  await abandoned;
  assert.equal(slot.renderPromise, null);
  assert.equal(slot.renderedKey, "1|1.0000|1");
  assert.equal(pages.length, 1);
});

test("a late page lookup cannot claim a newer render at the same zoom", async t => {
  const { view, slot, pages } = deferredPages(t);
  const first = view.renderPage(0);
  view.scale = 2;
  const second = view.renderPage(0);
  view.scale = 1;
  const third = view.renderPage(0);
  assert.strictEqual(view.renderPage(0), third);
  assert.equal(pages.length, 3);
  pages[0].resolve({ getViewport() { assert.fail("old request won"); }, cleanup() {} });
  pages[1].reject(new Error("cancelled"));
  await Promise.all([first, second]);
  assert.strictEqual(slot.renderPromise, third);
  assert.equal(slot.renderKey, "1|1.0000|1");
  pages[2].reject(new Error("cancelled"));
  await third;
  assert.equal(slot.renderPromise, null);
});

// Model just the text spans and mark nodes used by the PDF.js text layer.
function makeLayer(...strings) {
  return {
    textContentItemsStr: strings,
    textDivs: strings.map((s) => ({
      children: [{ textContent: s }],
      get textContent() { return this.children.map((n) => n.textContent).join(""); },
      set textContent(text) { this.children = text ? [{ textContent: text }] : []; },
      querySelector(selector) { return this.children.find((n) => n.className?.includes(selector.slice(1))); },
      appendChild(child) { this.children.push(child); },
    })),
  };
}

test("PDF search preserves split hits, text, cursor and selection across layer and query changes", () => {
  const { document, window } = Object.getOwnPropertyDescriptors(globalThis);
  let isCollapsed = true;
  globalThis.window = { getSelection: () => ({ isCollapsed }) };
  globalThis.document = {
    createTextNode: (textContent) => ({ textContent }),
    createElement(tag) {
      assert.equal(tag, "mark");
      const node = { classList: { toggle(name, on) {
        assert.equal(name, "active");
        node.className = on ? "pdf-search-hl active" : "pdf-search-hl";
      } } };
      return node;
    },
  };
  try {
    const hits = [
      { page: 0, start: 0, end: 2 },
      { page: 3, start: 3, end: 5 },
      { page: 3, start: 5, end: 7 },
      { page: 6, start: 0, end: 2 },
    ];
    const parts = ["🙂 語", "", "文語文!"];
    const layer = makeLayer(...parts);
    const nodes = (l) => l.textDivs.flatMap((div) => div.children).filter((n) => n.className);
    const active = (l) => nodes(l).filter((n) => n.className.endsWith(" active")).map((n) => n.textContent);
    const checkText = () => assert.deepEqual(layer.textDivs.map((div) => div.textContent), parts);
    highlightMatches(layer, 3, hits, 1, true);
    const original = nodes(layer);
    assert.deepEqual(original.map((n) => n.textContent), ["語", "文", "語文"]);
    assert.deepEqual(active(layer), ["語", "文"]);
    for (const cursor of [2, 2, 1, 0, 3]) {
      highlightMatches(layer, 3, hits, cursor, true);
      assert.deepEqual(active(layer), cursor === 2 ? ["語文"] : cursor === 1 ? ["語", "文"] : []);
      assert.ok(original.every((node, i) => node === nodes(layer)[i]));
      checkText();
    }
    isCollapsed = false;
    highlightMatches(layer, 3, hits, 2, true);
    assert.notEqual(nodes(layer)[0], original[0]);
    assert.deepEqual(active(layer), ["語文"]);
    isCollapsed = true;
    const replacement = [{ page: 3, start: 0, end: 2 }];
    highlightMatches(layer, 3, replacement, 0, true);
    assert.deepEqual(active(layer), ["🙂"]);
    clearHighlights(layer);
    assert.deepEqual(nodes(layer), []);
    checkText();
    highlightMatches(layer, 3, replacement, 0, true);
    assert.deepEqual(active(layer), ["🙂"]);
    highlightMatches(layer, 2, replacement, 0, true);
    assert.deepEqual(nodes(layer), []);
    checkText();

    const fresh = makeLayer(parts[0]);
    highlightMatches(fresh, 3, hits, 1, false);
    assert.deepEqual(active(fresh), ["語"]);
    fresh.textDivs.push(...makeLayer(parts[2]).textDivs);
    fresh.textContentItemsStr.push(parts[2]);
    highlightMatches(fresh, 3, hits, 1, true);
    assert.deepEqual(active(fresh), ["語", "文"]);
    assert.equal(nodes(fresh).length, 3);
  } finally {
    if (document) Object.defineProperty(globalThis, "document", document);
    else delete globalThis.document;
    if (window) Object.defineProperty(globalThis, "window", window);
    else delete globalThis.window;
  }
});

/** Glyphs for `text` on one line (PDF space, y up): 5 pt per letter, 3.5 pt per space, size 10. */
function line(text, x, base) {
  const out = [];
  let cx = x;
  for (const ch of text) {
    if (ch === " ") {
      cx += 3.5;
      continue;
    }
    out.push({ text: ch, x0: cx, x1: cx + 5, base, size: 10, space: false });
    cx += 5;
  }
  return out;
}
const centre = (w, k = w.clicked) => [(w.boxes[k].x0 + w.boxes[k].x1) / 2, (w.boxes[k].y0 + w.boxes[k].y1) / 2];

test("double-clicking picks exactly the word under the point, without spaces or punctuation", () => {
  const glyphs = line("the old stone bridge, and more", 100, 700);
  // "bridge" starts after "the old stone " = 11 letters and 3 spaces.
  const x = 100 + 11 * 5 + 3 * 3.5 + 12;
  const w = wordAt(glyphs, x, 703);
  assert.equal(w.text, "bridge");
  assert.equal(w.fragment, "bridge");
  assert.equal(w.boxes.length, 1);
  assert.equal(w.boxes[0].x0, 100 + 11 * 5 + 3 * 3.5);
  assert.equal(w.boxes[0].x1, w.boxes[0].x0 + 6 * 5, "the box ends at the last letter, before the comma");
  assert.deepEqual(w.before, ["stone", "old", "the"]);
  assert.deepEqual(w.after, ["and", "more"]);
});

test("a click away from any text finds no word", () => {
  const glyphs = line("some words", 100, 700);
  assert.equal(wordAt(glyphs, 400, 703), null);
  assert.equal(wordAt(glyphs, 110, 650), null);
});

test("a word hyphenated at the end of a line is joined, from either half", () => {
  const glyphs = [...line("first observa-", 100, 700), ...line("tion of light", 100, 688)];
  const second = wordAt(glyphs, 105, 691);
  assert.equal(second.text, "observation");
  assert.equal(second.fragment, "tion");
  assert.equal(second.boxes.length, 2);
  assert.equal(second.clicked, 1);
  assert.deepEqual(second.before, ["first"]);
  assert.deepEqual(second.after, ["of", "light"]);
  const [fx, fy] = centre(second, 0);
  const first = wordAt(glyphs, fx, fy);
  assert.equal(first.text, "observation");
  assert.equal(first.fragment, "observa");
  assert.equal(first.clicked, 0);
});

test("OT1 accents, ligature glyphs and apostrophes stay inside the word", () => {
  // \'e in OT1: the acute accent glyph is drawn over the e, before it.
  const cafe = [
    ...line("caf", 100, 700),
    { text: "´", x0: 116, x1: 120, base: 700, size: 10, space: false },
    { text: "e", x0: 115, x1: 119.5, base: 700, size: 10, space: false },
    ...line("s", 119.5, 700),
  ];
  assert.deepEqual(segmentWords(cafe).map((w) => w.text), ["cafés"]);
  const field = [{ text: "ﬁ", x0: 100, x1: 106, base: 700, size: 10, space: false }, ...line("eld", 106, 700)];
  assert.deepEqual(segmentWords(field).map((w) => w.text), ["field"]);
  const own = line("Müller’s guidebook", 100, 700);
  assert.deepEqual(segmentWords(own).map((w) => w.text), ["Müller's", "guidebook"]);
});

test("LaTeX is reduced to the text it typesets, mapped back to the source", () => {
  const src = "Belle\\textendash{}Vue caf\\'{e}~terraces % note\n\\cite{key} hyph\\-en\\-ation ``q'' a--b \\label{x}";
  const p = latexToPlain(src);
  assert.equal(p.text, "Belle–Vue café terraces hyphenation “q” a–b ");
  const e = p.text.indexOf("é");
  assert.equal(src.slice(p.from[e], p.to[e]), "\\'{e}");
});

test("custom LaTeX commands named like object properties keep PDF source offsets intact", () => {
  const word = { text: "target", fragment: "target", before: ["word"], after: [] };
  for (const name of ["constructor", "toString", "toLocaleString", "valueOf", "hasOwnProperty", "isPrototypeOf", "propertyIsEnumerable"]) {
    for (const suffix of ["", "[short]", "*[short]"]) {
      const src = "A \\" + name + suffix + "{word} target";
      const plain = latexToPlain(src);
      assert.equal(plain.text, "A " + (suffix ? "[short]" : "") + "word target");
      assert.equal(plain.from.length, plain.text.length);
      assert.equal(plain.to.length, plain.text.length);
      const pos = plain.text.indexOf("target");
      assert.equal(src.slice(plain.from[pos], plain.to[pos + 5]), "target");
      assert.deepEqual(findWordInSource(src, 1, word), { line: 1, col: src.indexOf("target"), len: 6 });
    }
  }
});

const spot = (src, s) => src.split("\n")[s.line - 1].slice(s.col, s.col + s.len);

test("the clicked occurrence of a repeated word is found from the words around it", () => {
  const src = "\\section{Intro}\n\nThe cat sat on the mat. Then the cat ran to the door and the dog followed the cat home.\n";
  const word = { text: "cat", fragment: "cat", before: ["the", "Then", "mat", "the", "on"], after: ["ran", "to", "the", "door"] };
  const s = findWordInSource(src, 3, word);
  assert.equal(s.line, 3);
  assert.equal(s.col, src.split("\n")[2].indexOf("the cat ran") + 4);
  assert.equal(spot(src, s), "cat");
  const last = findWordInSource(src, 3, { text: "cat", fragment: "cat", before: ["the", "followed", "dog"], after: ["home"] });
  assert.equal(last.col, src.split("\n")[2].lastIndexOf("cat"));
});

test("accented, dash-joined, hyphenated and discretionary-hyphen words are found", () => {
  const src = "A north\\textendash{}south road passes the Belle\\textendash{}Vue caf\\'{e} terrace, where the observation of hyph\\-en\\-ation.\n";
  const cafe = findWordInSource(src, 1, { text: "café", fragment: "café", before: ["Vue", "Belle", "the"], after: ["terrace", "where"] });
  assert.equal(spot(src, cafe), "caf\\'{e}");
  const south = findWordInSource(src, 1, { text: "south", fragment: "south", before: ["north", "A"], after: ["road"] });
  assert.equal(spot(src, south), "south");
  const obs = findWordInSource(src, 1, { text: "observation", fragment: "tion", before: ["the", "where"], after: ["of"] });
  assert.equal(spot(src, obs), "observation");
  const hy = findWordInSource(src, 1, { text: "hyphenation", fragment: "hyphen", before: ["of"], after: [] });
  assert.equal(spot(src, hy), "hyph\\-en\\-ation");
});

test("hard-wrapped source: the word is found on a neighbouring line, and comments are ignored", () => {
  const src = "% the quick fox in a comment\nSome text about a quick\nbrown fox that jumps over\nthe lazy dog.\n";
  const s = findWordInSource(src, 3, { text: "quick", fragment: "quick", before: ["a", "about"], after: ["brown", "fox"] });
  assert.equal(s.line, 2);
  assert.equal(spot(src, s), "quick");
});

test("a word in different case is still found; a word that is not near the line is not", () => {
  const src = "line one\nThe harbour was busy.\n" + "filler\n".repeat(20) + "far away word\n";
  const s = findWordInSource(src, 2, { text: "Harbour", fragment: "Harbour", before: ["The"], after: ["was"] });
  assert.equal(spot(src, s), "harbour");
  assert.equal(findWordInSource(src, 2, { text: "away", fragment: "away", before: [], after: [] }), null);
});

test("latexToPlain skips non-text args, handles \\verb/\\%/starred commands, and avoids off-line false positives", () => {
  const src = [
    "As shown in the figure below.",
    "\\caption[Short]{Measured theory\\cite{einstein1905} and word\\footnote{Extra note} with \\textcolor{blue}{hello} and \\href{https://example.com}{click}.}",
    "Use \\verb|100%| for percentages and \\hspace*{1cm}foo and \\multicolumn{2}{c}{Total}.",
  ].join("\n");
  assert.equal(spot(src, findWordInSource(src, 2, { text: "theory", fragment: "theory", before: ["Measured"], after: ["and"] })), "theory");
  assert.equal(spot(src, findWordInSource(src, 2, { text: "word", fragment: "word", before: ["and"], after: ["with"] })), "word");
  assert.equal(spot(src, findWordInSource(src, 2, { text: "hello", fragment: "hello", before: ["with"], after: ["and"] })), "hello");
  assert.equal(spot(src, findWordInSource(src, 2, { text: "click", fragment: "click", before: ["and"], after: [] })), "click");
  assert.equal(spot(src, findWordInSource(src, 3, { text: "percentages", fragment: "percentages", before: ["for"], after: ["and"] })), "percentages");
  assert.equal(spot(src, findWordInSource(src, 3, { text: "foo", fragment: "foo", before: ["and"], after: ["and"] })), "foo");
  assert.equal(spot(src, findWordInSource(src, 3, { text: "Total", fragment: "Total", before: ["and"], after: [] })), "Total");
  // Clicking auto-generated "Figure" in "Figure 1: Measured" must not jump to unrelated "figure" on line 1.
  assert.equal(findWordInSource(src, 2, { text: "Figure", fragment: "Figure", before: [], after: ["1", "Measured"] }), null);
});

test("OT1 dotless i, tilde, raised cap accents, zero-width combining marks, and l'école stay intact", () => {
  // na\"{\i}ve with OT1 diaeresis over dotless ı
  const naive = [
    ...line("na", 100, 700),
    { text: "¨", x0: 110.5, x1: 114.5, base: 700, size: 10, space: false },
    { text: "ı", x0: 110, x1: 114, base: 700, size: 10, space: false },
    ...line("ve", 114, 700),
  ];
  assert.deepEqual(segmentWords(naive).map((w) => w.text), ["naïve"]);

  // Zero-width combining acute mark in OpenType font must not split the word.
  const openType = [
    { text: "e", x0: 100, x1: 105, base: 700, size: 10, space: false },
    { text: "\u0301", x0: 102, x1: 102, base: 700, size: 10, space: false },
    ...line("cole", 105, 700),
  ];
  assert.deepEqual(segmentWords(openType).map((w) => w.text), ["école"]);

  // Apostrophe before OT1 accent: l'école
  const lecole = [
    { text: "l", x0: 92, x1: 96, base: 700, size: 10, space: false },
    { text: "’", x0: 96, x1: 99, base: 700, size: 10, space: false },
    { text: "´", x0: 100, x1: 104, base: 704, size: 10, space: false },
    { text: "e", x0: 99, x1: 104, base: 700, size: 10, space: false },
    ...line("cole", 104, 700),
  ];
  assert.deepEqual(segmentWords(lecole).map((w) => w.text), ["l'école"]);
});
