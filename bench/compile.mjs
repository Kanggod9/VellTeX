// Measure real CLI invocations, including detection, engine and preamble work.
// node bench/compile.mjs CLI NEW.jsonl [--against OTHER_CLI OTHER_NEW.jsonl] [OLD_SYNC_PROFILE NEW_SYNC_PROFILE]
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { appendFileSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { checkPdf } from "./pdf-check.mjs";

const [cli, out, ...options] = process.argv.slice(2);
const paired = options[0] === "--against";
const runs = [{ cli, out }];
if (paired) {
  const [, otherCli, otherOut] = options.splice(0, 3);
  runs.push({ cli: otherCli, out: otherOut });
}
const probes = options;
assert(probes.length === 0 || probes.length === 2, "Supply both SyncTeX executables, or neither");
assert(process.env.TEX_BIN, "Supply TEX_BIN");
for (const run of runs) {
  assert(run.cli && run.out && !existsSync(run.out), "Supply CLI path and new output file");
  run.exe = realpathSync(run.cli);
}
const tex = realpathSync(process.env.TEX_BIN);
const temp = realpathSync(tmpdir());
const scratch = mkdtempSync(join(temp, "vt-cli-"));

function prepare(run, i) {
  const dir = join(scratch, "run-" + i);
  const bench = join(dir, "bench"), projects = join(bench, "corpus");
  const profile = join(dir, "profile");
  const env = {
    ...process.env, VELLTEX_TEST_PROFILE: profile, VELLTEX_AGENT_DIR: join(dir, "agent"),
    WEBVIEW2_USER_DATA_FOLDER: join(dir, "webview"),
  };
  mkdirSync(join(profile, "config"), { recursive: true });
  writeFileSync(join(profile, "config", "settings.json"), JSON.stringify({
    projectsRoot: projects, language: "en", updates: { autoCheck: false },
  }));
  // The existing generator replaces its own corpus. Run a private copy only.
  mkdirSync(bench);
  copyFileSync(join(import.meta.dirname, "make-corpus.mjs"), join(bench, "make-corpus.mjs"));
  cpSync(join(import.meta.dirname, "..", "templates"), join(dir, "templates"), { recursive: true });
  execFileSync(process.execPath, [join(bench, "make-corpus.mjs")], { cwd: dir, env, windowsHide: true });
  cpSync(join(dir, "templates", "progress-report"), join(projects, "progress-report"), {
    recursive: true, filter: p => basename(p) !== "template.json",
  });
  writeFileSync(run.out, "", { flag: "wx" });
  return { ...run, i, env, projects };
}

async function build({ exe, out, i, env, projects }, doc, source, content, phase, sample) {
  const root = join(projects, doc);
  const args = ["compile", root, "--json", "--tex", tex];
  if (phase === "cold") args.push("--clean");
  if (phase === "normal") args.push("--no-preamble");
  writeFileSync(join(root, source), content);
  const start = performance.now();
  const bytes = execFileSync(exe, args, {
    env, windowsHide: true, timeout: 340000, maxBuffer: 16777216, stdio: ["ignore", "pipe", "pipe"],
  });
  const elapsedMs = performance.now() - start;
  const { durationMs, pageCountHint, status, errors, warnings, preambleCache, passes, pdf, synctex } = JSON.parse(bytes);
  assert.equal(status, "success");
  assert.equal(errors, 0);
  const checked = await checkPdf(pdf);
  assert(existsSync(synctex));
  const toolMs = passes.reduce((total, pass) => total + pass.ms, 0);
  appendFileSync(out, JSON.stringify({
    doc, phase, sample, durationMs, pageCountHint, status, errors, warnings, preambleCache, passes, elapsedMs, toolMs, ...checked,
  }) + "\n");
  console.log(i, doc, phase, sample, durationMs, preambleCache, pageCountHint);
  return { doc, root, synctex, env };
}

try {
  const instances = runs.map(prepare);
  const maps = [];
  for (const doc of ["article", "thesis60", "beamer", "progress-report", "tikzheavy"]) {
    const source = { "progress-report": "chapters/methodology.tex", thesis60: "chapters/chapter03.tex" }[doc] ?? "main.tex";
    const original = readFileSync(join(instances[0].projects, doc, source), "utf8").replace(/\r\n?/g, "\n");
    for (const phase of ["cold", "cached", "normal"]) {
      for (let sample = 0; sample < 3; sample++) {
        const extra = `\nBenchmark edit number ${sample + 1} adds a short sentence to this paragraph.\n`;
        const edited = original.includes("\\end{document}")
          ? original.replace("\\end{document}", extra + "\\end{document}") : original + extra;
        for (const run of instances) {
          const map = await build(run, doc, source, phase === "cold" ? original : edited, phase, sample);
          if (phase === "normal" && sample === 2) maps.push(map);
        }
        // Alternate first mover. Each version retains its own preamble and auxiliary files.
        instances.reverse();
      }
    }
  }
  if (probes.length) {
    for (const { doc, root, synctex, env } of maps) {
      const [before, after] = probes.map(probe => execFileSync(realpathSync(probe), [synctex, root], {
        env, windowsHide: true, maxBuffer: 64 * 1024 * 1024, stdio: ["ignore", "pipe", "inherit"],
      }));
      assert(before.equals(after), "SyncTeX coordinate mismatch for " + doc);
      console.log(doc, "identical coordinates for", JSON.parse(after)[0].length, "source lines");
    }
  }
} finally {
  const owned = realpathSync(scratch);
  assert(owned === scratch && dirname(owned) === temp && /^vt-cli-[a-z0-9]{6}$/i.test(basename(owned)));
  rmSync(owned, { recursive: true, maxRetries: 3 });
}
