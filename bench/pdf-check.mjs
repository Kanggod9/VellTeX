import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { getDocument } from "pdfjs-dist/legacy/build/pdf.mjs";

// Node's PDF.js factory reads local paths. Without the CMaps it may report a
// match on two incomplete renderings of the same CJK document.
const distribution = new URL("../../", import.meta.resolve("pdfjs-dist/legacy/build/pdf.mjs"));
const assets = folder => fileURLToPath(new URL(folder, distribution)).replaceAll("\\", "/");
const resources = {
  cMapUrl: assets("cmaps/"), cMapPacked: true, standardFontDataUrl: assets("standard_fonts/"),
  wasmUrl: assets("wasm/"), stopAtErrors: true,
};

// Check every page outside the timed region. Ignore PDF object IDs and timestamps.
export async function checkPdf(path, requiredText = []) {
  const bytes = readFileSync(path);
  assert.equal(bytes.subarray(0, 5).toString(), "%PDF-");
  const job = getDocument({ data: new Uint8Array(bytes), ...resources });
  try {
    const pdf = await job.promise;
    const hash = createHash("sha256");
    const pixels = createHash("sha256");
    const extracted = [];
    for (let i = 1; i <= pdf.numPages; i++) {
      const page = await pdf.getPage(i);
      const text = await page.getTextContent();
      if (requiredText.length) extracted.push(text.items.map(t => t.str).join(""));
      hash.update(JSON.stringify([page.view, text.items.map(t => [t.str, t.transform, t.width, t.height, t.hasEOL])]));
      const viewport = page.getViewport({ scale: 1 });
      const target = pdf.canvasFactory.create(Math.ceil(viewport.width), Math.ceil(viewport.height));
      try {
        await page.render({ canvas: target.canvas, canvasContext: target.context, viewport }).promise;
        const { width, height } = target.canvas;
        pixels.update(target.context.getImageData(0, 0, width, height).data);
      } finally {
        pdf.canvasFactory.destroy(target);
      }
      page.cleanup();
    }
    if (requiredText.length) {
      const fullText = extracted.join("").replace(/\s+/gu, "");
      for (const phrase of requiredText) assert(fullText.includes(phrase), "Missing PDF text: " + phrase);
    }
    return { pages: pdf.numPages, textLayoutSha256: hash.digest("hex"), pixelsSha256: pixels.digest("hex") };
  } finally {
    await job.destroy();
  }
}
