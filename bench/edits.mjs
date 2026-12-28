import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

export async function exerciseEdits({ path, results, load, tool, ipc, measure, wait }) {
  const file = "batch.tex";
  const before = ("Ordinary text is followed by the same token.\n".repeat(9) + "Replace this target here.\n").repeat(1000);
  const after = before.replaceAll("this target", "a different target");
  const notes = ("% Comment on the results for the sample and its limitations.\n".repeat(25) +
    "There is an thing to note. In 2024, it was possible to measure the results more accurately.\n\n").repeat(600);
  const mixed = "αβ🦀 SampleToken\r\n\r\nthese lines stay\nSampleToken\n  SampleToken";
  writeFileSync(join(path, file), before);
  writeFileSync(join(path, "notes.tex"), notes);
  writeFileSync(join(path, "mixed.txt"), mixed);
  writeFileSync(join(path, "PartOne.tex"), "Text\n");
  writeFileSync(join(path, "references.tex"), "\\input{partone}\n".repeat(1000));
  await load("bulk", path);
  await sleep(1000);
  const digest = createHash("sha256");
  const compat = await measure("compatMs", 5, () => ipc("compat_check", { path }));
  const issues = compat.issues.filter(i => i.file === "references.tex" && i.severity === "error");
  assert.deepEqual(issues.map(i => i.line), Array.from({ length: 1000 }, (_, i) => i + 1));
  digest.update(JSON.stringify(issues));

  const lint = () => tool("check_file", { file: "notes.tex", limit: 500 });
  const reference = await lint();
  assert.equal(reference.findings.length, 500);
  const report = await measure("checkMs", 5, lint);
  assert.deepEqual(report, reference);
  digest.update(JSON.stringify(reference));
  results.findings = report.findings.length;

  await tool("open_file", { file, line: 1, column: 1 });
  await sleep(800);
  const checkpoint = label => ipc("history_checkpoint", { path, file, label });
  assert(await checkpoint("Original"));
  const disk = () => readFileSync(join(path, file), "utf8");
  const edits = [{ oldText: "this target", newText: "a different target", replaceAll: true }];
  const ranges = Array.from({ length: 1000 }, (_, i) => [10 * (i + 1), 10 * (i + 1)]);
  results.editMs = [];
  for (let i = 0; i < 5; i++) {
    const t = performance.now();
    const response = await tool("edit_file", { file, edits });
    results.editMs.push(performance.now() - t);
    assert.equal(response.replacements, 1000);
    assert.equal(response.totalLines, 10001);
    assert.deepEqual(response.changedLines, ranges);
    digest.update(JSON.stringify(response));
    assert.equal(disk(), after);
    if (i === 0) assert(await checkpoint("Revised"));
    assert.equal((await tool("undo", { file })).undone, 1);
    assert.equal(disk(), before);
    if (i === 0) {
      assert.equal((await tool("undo", { file, redo: true })).redone, 1);
      assert.equal(disk(), after);
      assert.equal((await tool("undo", { file })).undone, 1);
      assert.equal(disk(), before);
    }
  }
  const entries = await ipc("history_list", { path, file });
  for (const [label, text] of [["Original", before], ["Revised", after]]) {
    const entry = entries.find(e => e.label === label);
    assert(entry && entry.size === Buffer.byteLength(text));
    const saved = await ipc("history_get", { path, hash: entry.hash });
    assert.equal(saved, text);
    digest.update(saved);
  }
  const args = { path, query: "(Sample)Token", regex: true, caseSensitive: true, wholeWord: false };
  const hits = await ipc("search_project", args);
  assert.deepEqual(hits.map(h => [h.file, h.line, h.from]), [["mixed.txt", 1, 5], ["mixed.txt", 4, 0], ["mixed.txt", 5, 2]]);
  digest.update(JSON.stringify(hits));
  assert.equal(await ipc("replace_project", { ...args, replacement: "${1}Updated" }), 3);
  assert.equal(readFileSync(join(path, "mixed.txt"), "utf8"), mixed.replaceAll("SampleToken", "SampleUpdated"));
  results.editsSha256 = digest.digest("hex");
  await sleep(1600);
  await wait(async () => !(await tool("get_state")).compile.running, "auto compile after edits");
  assert.equal((await tool("get_state")).compile.lastStatus, "success");
}
