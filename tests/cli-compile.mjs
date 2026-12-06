import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

test("the debug CLI emits parseable JSON and an exit code reflecting the TeX result", () => {
  const suffix = process.platform === "win32" ? ".exe" : "";
  const cli = fileURLToPath(new URL(`../src-tauri/target/debug/velltex-cli${suffix}`, import.meta.url));
  const root = mkdtempSync(join(tmpdir(), "velltex-cli-"));
  const project = join(root, "project");
  try {
    mkdirSync(project);
    for (const [body, valid] of [["Hello.", true], ["\\undefinedcommand", false]]) {
      writeFileSync(join(project, "main.tex"), `\\documentclass{article}\n\\begin{document}\n${body}\n\\end{document}\n`);
      const result = spawnSync(cli, ["compile", project, "--json"], {
        env: { ...process.env, VELLTEX_TEST_PROFILE: join(root, "profile") },
        encoding: "utf8", timeout: 120_000, windowsHide: true,
      });
      if (result.error) throw result.error;
      const report = JSON.parse(result.stdout);
      assert.equal(result.status === 0, valid, result.stderr);
      assert.equal(report.status === "success", valid);
      assert.equal(report.errors === 0, valid);
    }
  } finally {
    rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  }
});
