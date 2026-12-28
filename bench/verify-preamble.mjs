// Check old and new VellTeX builds against one another's precompiled preambles.
// node bench/verify-preamble.mjs REFERENCE_CLI CANDIDATE_CLI NEW_RESULTS.jsonl [--migration]
// Use --migration for the page-state correction. Without it the original
// two-way reuse test still runs unchanged against the earlier builds.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { checkPdf } from "./pdf-check.mjs";

const [before, after, out, mode] = process.argv.slice(2);
assert(mode === undefined || mode === "--migration");
assert(before && after && out && process.env.TEX_BIN && !existsSync(out));
const tex = realpathSync(process.env.TEX_BIN);
const executables = [before, after].map(path => realpathSync(path));
assert.notEqual(executables[0], executables[1]);

const parent = realpathSync(tmpdir());
const privateDir = mkdtempSync(join(parent, "vt-preamble-"));
const stamp = path => {
  const file = statSync(path, { bigint: true });
  return [file.size, file.mtimeNs];
};

async function exercise(first) {
  // Both versions must see the very same test profile and absolute project path.
  const cwd = join(privateDir, "pair-" + first);
  const profile = join(cwd, "profile");
  const projects = join(cwd, "projects");
  const root = join(projects, "paper");
  mkdirSync(join(profile, "config"), { recursive: true });
  mkdirSync(join(root, "defs"), { recursive: true });
  writeFileSync(join(profile, "config", "settings.json"), JSON.stringify({
    projectsRoot: projects, language: "en", tex: { binDir: tex }, updates: { autoCheck: false },
  }));
  const env = {
    ...process.env, VELLTEX_TEST_PROFILE: profile, VELLTEX_AGENT_DIR: join(cwd, "agent"),
    VELLTEX_MCP_NO_LAUNCH: "1", WEBVIEW2_USER_DATA_FOLDER: join(cwd, "webview"),
  };

  // Invalidation must work even if size and last-write time do not change.
  const put = (file, text, edit = false) => {
    const path = join(root, file);
    const old = edit && stamp(path);
    writeFileSync(path, text, { flag: edit ? "w" : "wx" });
    utimesSync(path, 1700000000, 1700000000);
    if (edit) assert.deepEqual(stamp(path), old, "The edit changed length or modification time");
  };
  const main = body => [
    "\\documentclass{article}", "\\pagestyle{empty}", "\\input{defs/outer}", "\\usepackage{defs/flavor}",
    "% \\input{defs/ignored}", "\\begin{document}", "\\noindent " + body + " \\hspace{1em} \\Stamp \\hspace{1em} \\Flavor", "\\end{document}", "",
  ].join("\n");
  const nested = word => "\\newcommand{\\Stamp}{" + word + "}\n";
  const pack = word => "\\ProvidesPackage{defs/flavor}\n\\newcommand{\\Flavor}{" + word + "}\n";
  const words = ["Waterfall", "BlueSky", "GreenTea"];
  put("main.tex", main(words[0]));
  put("defs/outer.tex", "\\input{defs/inner}\n");
  put("defs/inner.tex", nested(words[1]));
  put("defs/flavor.sty", pack(words[2]));
  put("defs/ignored.tex", "old\n");
  let cache;
  const steps = [];
  const upgrades = [];
  const build = async (side, expected, migrating = false) => {
    if (!migrating && mode && side === 1 && expected === "used" && cache?.legacy) {
      const fresh = await build(side, "pending", true);
      const reused = await build(side, "used");
      assert.deepEqual(reused, fresh);
      return reused;
    }
    const args = ["compile", root, "--main", "main.tex", "--engine", "pdflatex", "--tex", tex, "--json"];
    if (expected === "off") args.push("--no-preamble");
    const result = JSON.parse(execFileSync(executables[side], args, {
      env, cwd, timeout: 340000, maxBuffer: 16777216, windowsHide: true, stdio: ["ignore", "pipe", "pipe"],
    }));
    const { buildDir, preambleCache, pdf, synctex, status, errors, passes } = result;
    assert.equal(status, "success");
    assert.equal(errors, 0);
    assert.equal(preambleCache, expected);
    assert(passes.length && passes.every(pass => pass.tool === "pdflatex" && pass.exitCode === 0));
    assert(existsSync(synctex));
    const state = JSON.parse(readFileSync(join(buildDir, "vtpre-state.json"), "utf8"));
    assert.equal(state.status, "ok");
    assert.match(state.sig, /^[a-f0-9]{16}$/);
    assert.equal(state.name, "vtpre-" + state.sig);
    const format = join(buildDir, state.name + ".fmt");
    const hash = createHash("sha256").update(readFileSync(format)).digest("hex");
    const current = { sig: state.sig, hash, stamp: stamp(format), legacy: !state.inputs?.revision };
    if (mode && expected === "pending") {
      assert.equal(current.legacy, side === 0);
      if (!current.legacy) assert.equal(state.inputs.bytes, Number(current.stamp[0]));
    }
    if (migrating) {
      assert(cache.legacy && !current.legacy);
      assert.equal(current.sig, cache.sig);
      assert.notEqual(current.hash, cache.hash);
    } else if (expected === "pending") assert.notEqual(current.sig, cache?.sig, "Reused a stale signature");
    else assert.deepEqual(current, cache, "Replaced the cached format unexpectedly");
    cache = current;
    const checked = await checkPdf(pdf, words);
    assert.equal(checked.pages, 1);
    console.log(first, side, expected, words.join(" "));
    (migrating ? upgrades : steps).push({ side, preambleCache, words: [...words], ...checked });
    return checked;
  };
  const second = 1 - first;
  const cold = await build(first, "pending");
  assert.deepEqual(await build(second, "used"), cold);
  words[0] = "Riverbank";
  put("main.tex", main(words[0]), true);
  const body = await build(second, "used");
  assert.deepEqual(await build(first, "off"), body);
  put("defs/ignored.tex", "new\n", true);
  assert.deepEqual(await build(first, "used"), body);
  words[1] = "RedMoon";
  put("defs/inner.tex", nested(words[1]), true);
  const transitive = await build(second, "pending");
  assert.deepEqual(await build(first, "used"), transitive);
  words[2] = "Cinnamon";
  put("defs/flavor.sty", pack(words[2]), true);
  const localPackage = await build(first, "pending");
  assert.deepEqual(await build(second, "used"), localPackage);
  assert.deepEqual(await build(first, "off"), localPackage);
  if (mode) {
    assert.equal(upgrades.length, first === 0 ? 2 : 1);
    appendFileSync(out, JSON.stringify({ first, upgrades }) + "\n");
  }
  return steps;
}

try {
  writeFileSync(out, "", { flag: "wx" });
  const referenceFirst = await exercise(0);
  appendFileSync(out, JSON.stringify(referenceFirst) + "\n");
  const candidateFirst = await exercise(1);
  assert.deepEqual(candidateFirst.map(step => ({ ...step, side: 1 - step.side })), referenceFirst);
  appendFileSync(out, JSON.stringify(candidateFirst) + "\n");
} finally {
  const owned = realpathSync(privateDir);
  assert(owned === privateDir && dirname(owned) === parent && /^vt-preamble-[a-z0-9]{6}$/i.test(basename(owned)));
  rmSync(owned, { recursive: true, maxRetries: 3 });
}
