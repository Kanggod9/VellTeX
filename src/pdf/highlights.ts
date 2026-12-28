// TextLayer offsets are offsets into the concatenated text items, in UTF-16 units.
import type { TextLayer } from "pdfjs-dist";

export interface SearchMatch {
  page: number; // 0-based
  start: number;
  end: number;
}

type Layer = Pick<TextLayer, "textDivs" | "textContentItemsStr">;
interface PageMarks {
  matches: readonly SearchMatch[];
  page: number;
  cursor: number;
  marks: { index: number; node: HTMLElement }[];
}

// Zoom, page eviction and PDF replacement create new layers. Never keep an
// evicted layer alive through the search results for the rest of the document.
const rendered = new WeakMap<Layer, PageMarks>();

export function clearHighlights(layer: Layer) {
  rendered.delete(layer);
  const divs = layer.textDivs;
  const strs = layer.textContentItemsStr;
  for (let k = 0; k < divs.length; k++) {
    if (divs[k].querySelector(".pdf-search-hl")) divs[k].textContent = strs[k] ?? "";
  }
}

export function highlightMatches(
  layer: Layer, page: number, matches: readonly SearchMatch[], cursor: number, complete: boolean,
) {
  const prev = rendered.get(layer);
  // A new query publishes a new matches array. During rendering the layer
  // can still gain spans. Preserve the text replacement behavior for selections.
  if (complete && prev?.matches === matches && prev.page === page && window.getSelection()?.isCollapsed !== false) {
    if (prev.cursor !== cursor) {
      for (const { index, node } of prev.marks) {
        if (index === prev.cursor || index === cursor) node.classList.toggle("active", index === cursor);
      }
      prev.cursor = cursor;
    }
    return;
  }

  clearHighlights(layer);
  // Search emits non-overlapping matches in page and offset order. Locate the
  // page once, then walk matches and text spans together. A hit can span divs.
  let first = 0, hi = matches.length;
  while (first < hi) {
    const mid = (first + hi) >>> 1;
    if (matches[mid].page < page) first = mid + 1;
    else hi = mid;
  }
  if (matches[first]?.page !== page) return;
  const marks: PageMarks["marks"] = [];
  const divs = layer.textDivs;
  const strs = layer.textContentItemsStr;
  let offset = 0;
  for (let k = 0; k < divs.length; k++) {
    const str = strs[k] ?? "";
    const start = offset;
    offset += str.length;
    if (!str.length) continue;
    while (matches[first]?.page === page && matches[first].end <= start) first++;
    if (matches[first]?.page !== page) break;
    if (matches[first].start >= offset) continue;

    const div = divs[k];
    div.textContent = "";
    let pos = 0;
    for (let index = first; index < matches.length; index++) {
      const hit = matches[index];
      if (hit.page !== page || hit.start >= offset) break;
      const from = Math.max(0, hit.start - start);
      const to = Math.min(str.length, hit.end - start);
      if (from > pos) div.appendChild(document.createTextNode(str.slice(pos, from)));
      const node = document.createElement("mark");
      node.className = index === cursor ? "pdf-search-hl active" : "pdf-search-hl";
      node.textContent = str.slice(from, to);
      div.appendChild(node);
      if (complete) marks.push({ index, node });
      pos = to;
    }
    if (pos < str.length) div.appendChild(document.createTextNode(str.slice(pos)));
  }
  if (complete) rendered.set(layer, { matches, page, cursor, marks });
}
