// Called by the Windows desktop harness with a freshly generated test project.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const row = file => `.tree-row[title="${file}"]`;
const digest = data => createHash("sha256").update(data).digest("hex");

export async function exerciseTree(page, path, results, metrics) {
  async function select(i) {
    return page.evaluate(async ({ selector, section }) => {
      const entry = document.querySelector(selector);
      const start = performance.now();
      entry.click();
      do {
        await new Promise(requestAnimationFrame);
        if (entry.classList.contains("active") && document.querySelector(".cm-content")?.textContent.includes(section)) {
          return performance.now() - start;
        }
      } while (performance.now() - start < 10000);
      throw Error("Missing selection or text for " + selector);
    }, { selector: row(`part-0000${i}.tex`), section: "Section " + i });
  }
  for (const i of [0, 1, 0, 1]) {
    await select(i);
    await sleep(400);
  }
  await page.evaluate(() => { window.longTasks = []; });
  const before = await metrics();
  results.switchMs = [];
  for (let i = 0; i < 16; i++) {
    results.switchMs.push(await select(i % 2));
    await sleep(300);
  }
  const after = await metrics();
  results.switchScriptMs = 1000 * (after.ScriptDuration - before.ScriptDuration);
  results.switchLongTasks = await page.evaluate(() => window.longTasks);
  // Compare the full markup, and a visible sample of the tree including the main-file star.
  const tree = await page.$(".panel-body.tree");
  results.treeDom = digest(await tree.evaluate(t => t.outerHTML));
  const bounds = await tree.boundingBox();
  results.treeImage = digest(await page.screenshot({ clip: { ...bounds, height: Math.min(bounds.height, 220) } }));

  const input = ".tree-row input";
  async function finish(name, key = "Enter") {
    await page.waitForSelector(input, { visible: true });
    await page.$eval(input, el => { el.focus(); el.select(); });
    await page.keyboard.type(name);
    await page.keyboard.press(key);
    await page.waitForSelector(input, { hidden: true });
  }
  async function rename(file, menu, name, key) {
    await page.hover(row(file));
    if (menu) await page.click(row(file) + " .row-actions button");
    else await page.click(row(file), { button: "right" });
    await page.waitForSelector(".menu [role=menuitem]");
    await page.$$eval(".menu [role=menuitem]", items => items.find(i => i.textContent === "Rename").click());
    await page.waitForSelector(input);
    assert.equal(await page.$eval(row(file), el => el.draggable), false);
    await finish(name, key);
  }

  await page.click('button[title="New folder"]');
  await finish("test-folder");
  await page.waitForSelector(row("test-folder"));
  await page.click(row("test-folder"));
  await page.click('button[title="New file"]');
  await finish("smoke");
  const original = "test-folder/smoke.tex", renamed = "test-folder/revised.tex";
  await page.waitForSelector(row(original) + ".active");
  const content = readFileSync(join(path, original), "utf8");
  await rename(original, false, "cancelled.tex", "Escape");
  assert(existsSync(join(path, original)));
  assert(!existsSync(join(path, "test-folder/cancelled.tex")));
  await rename(original, true, "revised.tex", "Enter");
  await page.waitForSelector(row(renamed) + ".active");
  assert.equal(readFileSync(join(path, renamed), "utf8"), content);
  assert(!existsSync(join(path, original)));

  // Exercise the same browser drag events as a user moving a project file
  // and dropping an external text file. Never touch the platform clipboard.
  const source = "part-00010.tex";
  const expected = readFileSync(join(path, source), "utf8");
  await page.evaluate(({ src, dst }) => {
    const dataTransfer = new DataTransfer();
    const send = (selector, type) => document.querySelector(selector).dispatchEvent(
      new DragEvent(type, { dataTransfer, bubbles: true, cancelable: true }));
    send(src, "dragstart");
    send(dst, "dragover");
    send(dst, "drop");
  }, { src: row(source), dst: row("test-folder") });
  await page.waitForSelector(row("test-folder/" + source));
  assert.equal(readFileSync(join(path, "test-folder", source), "utf8"), expected);
  assert(!existsSync(join(path, source)));
  await page.$eval(row("test-folder"), el => {
    const dataTransfer = new DataTransfer();
    dataTransfer.items.add(new File(["αβγ"], "fixture.txt", { type: "text/plain" }));
    el.dispatchEvent(new DragEvent("drop", { dataTransfer, bubbles: true, cancelable: true }));
  });
  await page.waitForSelector(row("test-folder/fixture.txt"));
  assert.equal(readFileSync(join(path, "test-folder", "fixture.txt"), "utf8"), "αβγ");
  await page.click(row("test-folder"));
  await page.waitForSelector(row(renamed), { hidden: true });
  await page.click(row("test-folder"));
  await page.waitForSelector(row(renamed) + ".active");
  results.treeActions = true;
}
