// Run with a full TeX installation. TEX_BIN may point to a portable distribution.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const templates = fileURLToPath(new URL("../templates/", import.meta.url));
for (const name of readdirSync(templates)) {
  test(`compile template ${name} with its declared engine and bibliography`, () => {
    const dir = mkdtempSync(join(tmpdir(), "velltex-template-"));
    try {
      cpSync(join(templates, name), dir, { recursive: true });
      const { engine, mainFile, bibTool } = JSON.parse(readFileSync(join(dir, "template.json")));
      const base = basename(mainFile, ".tex");
      function run(tool, args) {
        const exe = process.env.TEX_BIN ? join(process.env.TEX_BIN, tool) : tool;
        const result = spawnSync(exe, args, { cwd: dir, encoding: "utf8", windowsHide: true, timeout: 120_000 });
        if (result.error) throw result.error;
        assert.equal(result.status, 0, `${tool}\n${result.stdout.slice(-3000)}\n${result.stderr.slice(-1000)}`);
      }
      const compile = () => run(engine, ["-no-shell-escape", "-halt-on-error", "-interaction=nonstopmode", mainFile]);
      compile();
      if (bibTool) run(bibTool, [base]);
      compile();
      compile();
      assert.equal(readFileSync(join(dir, base + ".pdf")).toString("ascii", 0, 5), "%PDF-");
      assert.doesNotMatch(readFileSync(join(dir, base + ".log"), "utf8"), /There were undefined (?:references|citations)/);
    } finally {
      rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
    }
  });
}
