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
  assert.equal(p.text, "Belle–Vue café terraces key hyphenation “q” a–b ");
  const e = p.text.indexOf("é");
  assert.equal(src.slice(p.from[e], p.to[e]), "\\'{e}");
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
