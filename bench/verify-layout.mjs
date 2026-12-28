// Release CLI regression checks for precompiled formats. Only uses newly
// generated files in a fresh, private profile. Requires TeX Live with pgfplots.
// node bench/verify-layout.mjs CANDIDATE_CLI NEW_RESULTS.jsonl
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { gunzipSync } from "node:zlib";
import { checkPdf } from "./pdf-check.mjs";

const [app, output] = process.argv.slice(2);
assert(app && output && process.env.TEX_BIN);
const tex = realpathSync(process.env.TEX_BIN);
const cli = realpathSync(app);
const parent = realpathSync(tmpdir());
const dir = mkdtempSync(join(parent, "vt-layout-"));
const profile = join(dir, "profile");
const projects = join(dir, "projects");
const env = {
  ...process.env, VELLTEX_TEST_PROFILE: profile, VELLTEX_AGENT_DIR: join(dir, "agent"),
  VELLTEX_MCP_NO_LAUNCH: "1", WEBVIEW2_USER_DATA_FOLDER: join(dir, "webview"),
};

async function compile(root, scenario, cache, words = [], fail = false, main = "main.tex") {
  const args = ["compile", root, "--main", main, "--tex", tex, "--engine", "pdflatex", "--json"];
  if (cache === "off") args.push("--no-preamble");
  const proc = spawnSync(cli, args, { env, cwd: dir, timeout: 300000, maxBuffer: 16777216, windowsHide: true });
  assert.ifError(proc.error);
  const r = JSON.parse(proc.stdout);
  const { status, errors, pdf, synctex, passes, buildDir, preambleCache } = r;
  assert.equal(preambleCache, cache, scenario + " " + proc.stderr.toString().slice(-300));
  assert(passes.length > 0);
  let result = null;
  if (fail) {
    assert.equal(proc.status, 1);
    assert.notEqual(status, "success");
    assert(errors > 0);
  } else {
    assert.equal(proc.status, 0, scenario);
    assert.equal(status, "success");
    assert.equal(errors, 0);
    if (cache === "used") assert(passes.every(p => p.label.includes("cached preamble") && p.exitCode === 0));
    assert.equal(passes.at(-1).exitCode, 0);
    const map = gunzipSync(readFileSync(synctex)).toString();
    assert.match(map, /Input:\d+:.*main\.tex/);
    assert.match(map, /Postamble:/);
    result = await checkPdf(pdf, words);
    assert.equal((map.match(/^\{\d+/gm) ?? []).length, result.pages);
  }
  const statePath = join(buildDir, "vtpre-state.json");
  const state = existsSync(statePath) && JSON.parse(readFileSync(statePath, "utf8"));
  if (!fail && cache !== "off") {
    assert.equal(state.status, "ok");
    assert.equal(state.inputs.revision, 1);
    assert.match(state.inputs.digest, /^[a-f0-9]{64}$/);
    assert.match(state.name, /^vtpre-[a-f0-9]{16}$/);
    assert.equal(state.name, "vtpre-" + state.sig);
  }
  appendFileSync(output, JSON.stringify({ scenario, cache, status, errors, result, passes: passes.map(p => p.exitCode) }) + "\n");
  return { result, state, buildDir, passes, log: r.rawLog };
}

const hook = String.raw`\makeatletter
\AddToHook{begindocument/before}{\typeout{VTP-OUTPUT:\the\output:END}}
\makeatother`;
const body = String.raw`\begin{document}
\begin{figure}[p]
\centering\rule{5cm}{2cm}
\caption{Alpha}
\end{figure}
\clearpage
Beta
\end{document}`;
const variants = [
  ["plain", String.raw`\documentclass{article}`],
  ["color", String.raw`\documentclass{article}
\usepackage{xcolor}
\color{blue}`],
  ["plots", String.raw`\documentclass{article}
\usepackage{tikz,pgfplots}
\pgfplotsset{compat=1.18}`],
  ["columns", String.raw`\documentclass[twocolumn]{article}`],
  ["custom", String.raw`\documentclass{report}
\usepackage{hyperref}
\output\expandafter{\the\output\relax}`],
];
try {
  writeFileSync(output, "", { flag: "wx" });
  mkdirSync(join(profile, "config"), { recursive: true });
  mkdirSync(projects);
  writeFileSync(join(profile, "config", "settings.json"), JSON.stringify({
    projectsRoot: projects, language: "en", tex: { binDir: tex }, updates: { autoCheck: false },
  }));
  for (const [name, pre] of variants) {
    const root = join(projects, name);
    mkdirSync(root);
    const file = join(root, "main.tex");
    writeFileSync(file, [pre, hook, body, ""].join("\n"));
    const build = (cache, text) => compile(root, name, cache, ["Alpha", text]);
    const fresh = await build("pending", "Beta");
    const reused = await build("used", "Beta");
    assert.deepEqual(reused.result, fresh.result, name);
    const routine = log => log.match(/VTP-OUTPUT:([\s\S]*?):END/)[1];
    assert.equal(routine(reused.log), routine(fresh.log), name);
    writeFileSync(file, [pre, hook, body.replace("Beta", "Gamma"), ""].join("\n"));
    const edit = await build("used", "Gamma");
    assert.notEqual(edit.result.pixelsSha256, reused.result.pixelsSha256);
    assert.deepEqual(edit.result, (await build("off", "Gamma")).result, name);
    console.log("Matched fresh, cached and edited output", name);
  }
  const root = join(projects, "dynamic");
  mkdirSync(root);
  const main = join(root, "main.tex");
  const dep = join(root, "titlepart.tex");
  const document = word => [
    "\\documentclass{article}", "\\def\\whichpart{titlepart}", "\\input{\\whichpart}",
    "\\begin{document}", "\\headline\\ " + word, "\\end{document}", "",
  ].join("\n");
  function change(word) {
    writeFileSync(dep, "\\newcommand{\\headline}{" + word + "}\n");
    utimesSync(dep, 1700000000, 1700000000);
  }
  writeFileSync(main, document("one"));
  change("Orange");
  const first = await compile(root, "record", "pending", ["Orange", "one"]);
  assert(first.state.inputs.extra["titlepart.tex"]);
  const preserve = join(first.buildDir, "vtpre-project.log");
  writeFileSync(preserve, "unrelated", { flag: "wx" });
  change("Violet");
  const revised = await compile(root, "same-length", "pending", ["Violet", "one"]);
  assert.equal(first.state.sig, revised.state.sig);
  assert.notEqual(first.result.pixelsSha256, revised.result.pixelsSha256);
  assert.equal(readFileSync(preserve, "utf8"), "unrelated");
  assert.deepEqual((await compile(root, "reused", "used", ["Violet"])).result, revised.result);
  writeFileSync(main, document("\\UnknownControlSequenceForTest"));
  const broken = await compile(root, "body-error", "incompatible", [], true);
  assert.equal(broken.state.status, "ok", "Body error poisoned the preamble cache");
  writeFileSync(main, document("after"));
  const recovered = await compile(root, "typo-fixed", "used", ["after"]);
  const format = join(recovered.buildDir, recovered.state.name + ".fmt");
  const bytes = readFileSync(format);
  const midpoint = Math.floor(bytes.length / 2);
  bytes[midpoint] ^= 1;
  utimesSync(format, 1700000000, 1700000000);
  const original = statSync(format, { bigint: true });
  writeFileSync(format, bytes);
  utimesSync(format, 1700000000, 1700000000);
  const damaged = statSync(format, { bigint: true });
  assert.equal(damaged.size, original.size);
  assert.equal(damaged.mtimeNs, original.mtimeNs);
  writeFileSync(main, document("repaired"));
  const repaired = await compile(root, "damaged", "pending", ["Violet", "repaired"]);
  assert.notEqual(repaired.result.pixelsSha256, recovered.result.pixelsSha256);
  assert(repaired.passes.every((p) => p.exitCode === 0 && !p.label.includes("cached preamble")));
  assert.deepEqual((await compile(root, "repair-reuse", "used", ["repaired"])).result, repaired.result);
  mkdirSync(join(root, "chapter"));
  const nested = "chapter/main.tex";
  writeFileSync(join(root, nested), document("nested").replace("{titlepart}", "{../titlepart}"));
  const earlier = await compile(root, "parent", "pending", ["Violet", "nested"], false, nested);
  assert(earlier.state.inputs.extra["titlepart.tex"]);
  change("Orange");
  const later = await compile(root, "parent-change", "pending", ["Orange", "nested"], false, nested);
  assert.equal(later.state.sig, earlier.state.sig);
  assert.notEqual(later.result.pixelsSha256, earlier.result.pixelsSha256);
  assert.deepEqual((await compile(root, "parent-reuse", "used", ["Orange", "nested"], false, nested)).result, later.result);
  console.log("Validated recorded inputs, unrelated outputs, body errors and a damaged format");

  // Invalid UTF-8 need not be invalid TeX. These two Latin-1 inputs look
  // identical under lossy UTF-8 decoding but produce different output.
  const legacy = join(projects, "legacy");
  mkdirSync(legacy);
  const source = join(legacy, "main.tex");
  const latin = (letter, text) => Buffer.from([
    "\\documentclass{article}", "\\usepackage[latin1]{inputenc}", "\\usepackage[T1]{fontenc}",
    "\\pagestyle{empty}", "\\newcommand{\\Stamp}{caf" + letter + "}", "\\begin{document}",
    "\\noindent Test \\Stamp{} " + text, "\\end{document}", "",
  ].join("\r\n"), "latin1");
  const put = data => {
    writeFileSync(source, data);
    utimesSync(source, 1700000000, 1700000000);
    const file = statSync(source, { bigint: true });
    return [file.size, file.mtimeNs];
  };
  const a = latin("é", "Example");
  const b = latin("è", "Example");
  assert.notDeepEqual(a, b);
  assert.equal(a.toString("utf8"), b.toString("utf8"));
  const stamp = put(a);
  const old = await compile(legacy, "latin-original", "pending", ["Test", "Example"]);
  assert.deepEqual((await compile(legacy, "latin-reuse", "used")).result, old.result);
  assert.deepEqual(put(b), stamp);
  const changed = await compile(legacy, "latin-change", "pending", ["Test", "Example"]);
  assert.notEqual(changed.state.sig, old.state.sig);
  assert.notEqual(changed.result.textLayoutSha256, old.result.textLayoutSha256);
  assert.notEqual(changed.result.pixelsSha256, old.result.pixelsSha256);
  assert.deepEqual((await compile(legacy, "latin-edited-reuse", "used")).result, changed.result);
  assert.deepEqual((await compile(legacy, "latin-full", "off")).result, changed.result);
  put(latin("è", "After"));
  const bodyEdit = await compile(legacy, "latin-body", "used", ["After"]);
  assert.notEqual(bodyEdit.result.pixelsSha256, changed.result.pixelsSha256);
  assert.deepEqual((await compile(legacy, "latin-body-full", "off")).result, bodyEdit.result);
  console.log("Validated byte-sensitive preamble changes and body reuse with Latin-1");
} finally {
  const owned = realpathSync(dir);
  assert(owned === dir && dirname(owned) === parent && /^vt-layout-[a-z0-9]{6}$/i.test(basename(owned)));
  rmSync(owned, { recursive: true, maxRetries: 3 });
}
