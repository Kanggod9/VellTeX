// The desktop workload generates a 100-page main document with 1,000 sections.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";

const sha = value => createHash("sha256").update(JSON.stringify(value)).digest("hex");
const pageBox = 'button[title="Next page"] + input';
const summary = ".pdf-findbar span";

export async function exercisePreview({ page, tool, results, metrics, cdp, output }) {
  const selectAll = async selector => {
    await page.focus(selector);
    await page.$eval(selector, el => el.select());
  };
  async function jump(n) {
    await selectAll(pageBox);
    await page.keyboard.type(String(n));
    const t = performance.now();
    await page.keyboard.press("Enter");
    await page.waitForFunction(n => {
      const p = document.querySelector('.pdf-page[data-page="' + n + '"]');
      const scroll = document.querySelector(".pdf-scroll").getBoundingClientRect();
      return p && p.querySelector("canvas") && p.querySelector(".textLayer span") &&
        Math.abs(p.getBoundingClientRect().top - scroll.top) < 50;
    }, {}, n);
    return performance.now() - t;
  }
  const images = [];
  results.pageJumpMs = [];
  for (const n of [11, 21, 31, 41, 51, 61, 71, 81, 91, 11, 1]) {
    results.pageJumpMs.push(await jump(n));
    await sleep(120);
    if (n === 11 || n === 1 || n === 91) {
      const sample = await page.$eval('.pdf-page[data-page="' + n + '"]', p =>
        [p.querySelector("canvas").toDataURL(), p.querySelector(".textLayer").textContent]);
      assert(sample[0].startsWith("data:image/png;") && sample[1].includes("signal"));
      images.push(sha(sample));
    }
  }
  assert.equal(images[0], images[2], "Revisiting a page changed its content");
  results.previewSha256 = sha(images);
  results.cachedCanvases = await page.$$eval(".pdf-page canvas", list => list.length);
  assert(results.cachedCanvases > 0 && results.cachedCanvases <= 20);
  results.zoomMs = [];
  for (const title of ["Zoom in", "Zoom out", "Zoom in", "Zoom out", "Zoom in", "Fit width"]) {
    const elapsed = await page.evaluate(async title => {
      const p = document.querySelector('.pdf-page[data-page="1"]');
      const layer = p.querySelector(".textLayer"), width = p.querySelector("canvas").width;
      const t = performance.now();
      document.querySelector('button[title="' + title + '"]').click();
      while (performance.now() - t < 20000) {
        await new Promise(requestAnimationFrame);
        const canvas = p.querySelector("canvas");
        if (canvas && canvas.width !== width && p.querySelector(".textLayer") !== layer &&
            p.querySelector(".textLayer span")) return performance.now() - t;
      }
      throw Error("Missing updated PDF canvas or text after " + title);
    }, title);
    results.zoomMs.push(elapsed);
    await sleep(150);
  }
  await jump(1);
  await sleep(400);

  const locs = [];
  results.forwardMs = [];
  results.inverseMs = [];
  for (let k = 0; k < 41; k++) {
    const line = 5 + (k * 37 % 1000) * 20;
    const t = performance.now();
    const r = await tool("sync_to_pdf", { file: "main.tex", line, show: false });
    const t1 = performance.now();
    const { page: n, x, y, w, h } = r.rects[0];
    const loc = await tool("sync_to_source", { page: n, x: x + w / 2, y: y + h / 2, open: false });
    if (k === 0) results.firstForwardMs = t1 - t;
    else {
      results.inverseMs.push(performance.now() - t1);
      results.forwardMs.push(t1 - t);
    }
    assert(n >= 1 && n <= 100 && loc.inProject && loc.file === "main.tex" && loc.line > 0);
    locs.push([line, r.rects, loc]);
  }
  results.coordinatesSha256 = sha(locs);
  const profiling = results.mode === "profile-pdf";
  const activeMarks = () => page.$$eval(".pdf-search-hl.active", marks => marks.map(m => [
    m.closest(".pdf-page").dataset.page, m.textContent, m.parentElement.textContent,
  ]));
  const redraws = [];
  for (const [name, query] of [["word", "signal"], ["letter", "e"]]) {
    await page.click('button[title^="Find in PDF"]');
    await page.waitForSelector(".pdf-findbar input", { visible: true });
    await selectAll(".pdf-findbar input");
    const start = performance.now();
    await page.keyboard.type(query);
    await page.waitForFunction(selector => /^\d+ \/ \d+$/.test(document.querySelector(selector).textContent), {}, summary);
    results[name + "SearchMs"] = performance.now() - start;
    const [first, total] = await page.$eval(summary, s => s.textContent.split(" / ").map(Number));
    if (name === "word") assert.equal(total, 1000);
    else assert(total > 5000);
    results[name + "Hits"] = total;
    const timings = results[name + "NextMs"] = [];
    const checks = [];
    if (profiling) {
      await cdp.send("Profiler.enable");
      await cdp.send("Profiler.start");
    }
    const before = await metrics();
    for (let i = 0; i < 24; i++) {
      const t = performance.now();
      await page.keyboard.press("Enter");
      const expected = ((first + i) % total + 1) + " / " + total;
      await page.waitForFunction((s, v) => document.querySelector(s).textContent === v, {}, summary, expected);
      timings.push(performance.now() - t);
      const active = await activeMarks();
      assert.equal(active.map(m => m[1]).join("").toLowerCase(), query);
      checks.push(active);
      await sleep(65);
    }
    const end = await metrics();
    if (profiling) {
      const { profile } = await cdp.send("Profiler.stop");
      await cdp.send("Profiler.disable");
      writeFileSync(output + "." + name + ".cpuprofile", JSON.stringify(profile), { flag: "wx" });
    }
    results[name + "ScriptMs"] = (end.ScriptDuration - before.ScriptDuration) * 1000;
    results[name + "HighlightsSha256"] = sha(checks);
    // Verify reverse navigation and replacement of the active text layer
    // outside the timed region. The new query has the same number of hits.
    await page.keyboard.down("Shift");
    await page.keyboard.press("Enter");
    await page.keyboard.up("Shift");
    const previous = ((first + 22) % total + 1) + " / " + total;
    await page.waitForFunction((s, v) => document.querySelector(s).textContent === v, {}, summary, previous);
    assert.deepEqual(await activeMarks(), checks.at(-2));
    await sleep(600);
    for (const title of ["Zoom in", "Fit width"]) {
      const mark = await page.$(".pdf-search-hl.active");
      await page.click('button[title="' + title + '"]');
      await page.waitForFunction(old => !old.isConnected && document.querySelector(".pdf-search-hl.active"), {}, mark);
      await mark.dispose();
      const next = await activeMarks();
      assert.deepEqual(next, checks.at(-2));
      redraws.push(next);
    }
    if (name === "word") {
      await selectAll(".pdf-findbar input");
      await page.keyboard.type("frequency");
      await page.waitForFunction(() => Array.from(document.querySelectorAll(".pdf-search-hl.active"))
        .map(n => n.textContent).join("").toLowerCase() === "frequency");
      assert.equal(await page.$eval(summary, s => Number(s.textContent.split(" / ")[1])), total);
      assert.equal(await page.$$eval(".pdf-search-hl", list => list.filter(m => m.textContent === "signal").length), 0);
      if (profiling) {
        // Replace the document while its search is still active.
        await sleep(600);
        const old = await page.$(".pdf-search-hl.active");
        await tool("compile");
        await page.waitForFunction(mark => !mark.isConnected &&
          Array.from(document.querySelectorAll(".pdf-search-hl.active")).map(n => n.textContent)
            .join("").toLowerCase() === "frequency", { timeout: 60000 }, old);
        await old.dispose();
        assert.equal(await page.$eval(summary, s => Number(s.textContent.split(" / ")[1])), total);
        results.reloadSearch = true;
      }
    }
    await page.focus(".pdf-findbar input");
    await page.keyboard.press("Escape");
    await page.waitForSelector(".pdf-findbar", { hidden: true });
    await sleep(500);
    await jump(1);
    await sleep(500);
    if (profiling && name === "word") {
      // On reload, the viewer leaves old canvases and spans in place until
      // each page is rendered again. Verify all remaining spans are off-screen,
      // then revisit every affected page and check the replacement text layer.
      const retained = await page.$$eval(".pdf-search-hl", nodes => {
        const area = document.querySelector(".pdf-scroll").getBoundingClientRect();
        return nodes.map(node => {
          const el = node.closest(".pdf-page");
          const rect = el.getBoundingClientRect();
          return [Number(el.dataset.page), rect.bottom <= area.top || rect.top >= area.bottom, node.textContent];
        });
      });
      assert.deepEqual(await activeMarks(), []);
      assert(retained.every(([, outside, word]) => outside && word === "frequency"));
      results.offscreenMarksAfterReload = retained.length;
      for (const n of new Set(retained.map(([num]) => num))) {
        await jump(n);
        await page.waitForFunction(num => {
          const p = document.querySelector('.pdf-page[data-page="' + num + '"]');
          return p.querySelector(".textLayer span") && !p.querySelector(".pdf-search-hl");
        }, {}, n);
      }
      await jump(1);
      await sleep(500);
    }
    assert.equal(await page.$$eval(".pdf-search-hl", list => list.length), 0);
  }
  results.redrawSha256 = sha(redraws);
}
