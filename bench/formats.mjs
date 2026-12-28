// Compare the complete release CLI on isolated copies of all templates and on DOCX round trips.
// node bench/formats.mjs REFERENCE_CLI CANDIDATE_CLI NEW_OUTPUT.jsonl [PANDOC]
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { checkPdf } from "./pdf-check.mjs";

const [before, after, output, converter] = process.argv.slice(2);
assert(before && after && process.env.TEX_BIN && output && !existsSync(output));
const programs = [before, after].map(file => realpathSync(file));
assert.notEqual(...programs);
const pandoc = converter && realpathSync(converter);
const tex = realpathSync(process.env.TEX_BIN);
const templates = join(import.meta.dirname, "..", "templates");
const temp = realpathSync(tmpdir());
const scratch = mkdtempSync(join(temp, "vt-formats-"));
const digest = data => createHash("sha256").update(data).digest("hex");
let pair = 0;

function prepare(exe, i) {
  const cwd = join(scratch, "copy-" + i);
  const profile = join(cwd, "profile");
  const projects = join(cwd, "projects");
  mkdirSync(join(profile, "config"), { recursive: true });
  mkdirSync(projects);
  const local = name => {
    const dir = join(cwd, name);
    mkdirSync(dir);
    return dir;
  };
  writeFileSync(join(profile, "config", "settings.json"), JSON.stringify({
    projectsRoot: projects, language: "en", tex: { binDir: tex }, updates: { autoCheck: false },
  }));
  const env = {
    ...process.env, VELLTEX_TEST_PROFILE: profile, VELLTEX_AGENT_DIR: join(cwd, "agent"),
    WEBVIEW2_USER_DATA_FOLDER: join(cwd, "webview"), VELLTEX_MCP_NO_LAUNCH: "1",
    TEXMFVAR: local("tex-var"), TEXMFCONFIG: local("tex-config"), TEXMFHOME: local("tex-home"),
    // LuaLaTeX checks its cache by creating a file. Use a relative path inside
    // the disposable project so TeX's normal write restrictions can stay in force.
    TEXMFCACHE: "./tex-cache", XDG_DATA_HOME: local("data"), APPDATA: local("appdata"),
  };
  const run = args => {
    const start = performance.now();
    const stdout = execFileSync(exe, args, { cwd, env, encoding: "utf8", windowsHide: true,
      timeout: 340000, maxBuffer: 16777216, stdio: ["ignore", "pipe", "pipe"] });
    return [stdout, performance.now() - start];
  };
  return { cwd, projects, run };
}

async function compare(copies, name, test) {
  const results = [];
  const first = pair++ % 2;
  for (const i of [first, 1 - first]) results[i] = await test(copies[i]);
  assert.deepEqual(results[1].checks, results[0].checks, name + " output changed");
  const record = { name, ...results[0].checks, pre: results[0].times, post: results[1].times };
  appendFileSync(output, JSON.stringify(record) + "\n");
  console.log(name, "matched", record.pages ?? "round trip");
}

async function compile({ projects, run }, name, engine, main, bib) {
  const root = join(projects, name);
  const [json, elapsedMs] = run(["compile", root, "--main", main, "--engine", engine, "--clean", "--json", "--tex", tex]);
  const result = JSON.parse(json);
  const { passes, status, warnings, errors, preambleCache, pdf, synctex, durationMs } = result;
  assert.equal(status, "success", name);
  assert.equal(errors, 0, name);
  assert(existsSync(synctex), name + " missing SyncTeX");
  const tools = passes.map(p => p.tool);
  assert(tools.includes(engine), name + " wrong engine " + tools);
  if (engine === "latex") assert(tools.includes("dvipdfmx"));
  if (bib) assert(tools.includes(bib), name + " missing " + bib);
  const requiredText = name === "chinese-ctex" ? ["论文标题", "中文学术文章", "实验结果", "结论"] : [];
  const checked = await checkPdf(pdf, requiredText);
  assert(checked.pages > 0);
  return {
    checks: { engine, status, errors, warnings, preambleCache, ...checked, requiredText,
      passes: passes.map(p => [p.tool, p.label, p.exitCode]) },
    times: { elapsedMs, durationMs },
  };
}

function roundTrip({ cwd, projects, run }, choice) {
  const root = join(projects, "source-" + choice);
  mkdirSync(root);
  const input = join(root, "main.tex");
  const docx = join(cwd, choice + ".docx");
  const target = join(projects, "import-" + choice);
  const args = ["--converter", choice, ...(pandoc ? ["--pandoc", pandoc] : [])];
  writeFileSync(input, [
    "\\documentclass{article}", "\\usepackage{amsmath,graphicx}", "\\begin{document}",
    "\\section{Measurements}", "\\input{part}", "\\includegraphics[width=10mm]{sample.png}", "\\end{document}",
  ].join("\n"));
  writeFileSync(join(root, "part.tex"), [
    "A café, \\textbf{bold text}, and $x^2+1$.", "",
    "\\begin{itemize}\\item One\\item Two\\end{itemize}",
    "\\begin{tabular}{lr}Label & Count \\\\ Widgets & 27 \\\\ \\end{tabular}",
  ].join("\n"));
  // A one-pixel PNG for the media round trip.
  const image = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "base64");
  writeFileSync(join(root, "sample.png"), image);
  const [exported, exportMs] = run(["docx-export", root, docx, ...args]);
  assert.equal(readFileSync(docx).subarray(0, 4).toString("hex"), "504b0304");
  const [imported, importMs] = run(["docx-import", docx, target, ...args]);
  const via = choice === "builtin" ? /built-in converter/i : /pandoc/i;
  for (const log of [exported, imported]) assert.match(log.split("converter: ")[1]?.split("\n")[0] ?? "", via);
  const text = readFileSync(join(target, "main.tex"), "utf8");
  for (const word of ["Measurements", "bold text", "One", "Two", "Widgets", "27", "includegraphics"]) assert(text.includes(word), word);
  const files = {};
  for (const name of readdirSync(target, { recursive: true }).sort()) {
    const path = join(target, name);
    if (name.endsWith(".tex") || name.endsWith(".png")) files[name.replaceAll("\\", "/")] = digest(readFileSync(path));
  }
  assert(Object.values(files).includes(digest(image)), "Missing or changed media");
  const messages = [exported, imported].map(log => log.replace(/\(\d+ ms\)/g, "").trim());
  return { checks: { choice, files, messagesSha256: digest(JSON.stringify(messages)) }, times: { exportMs, importMs } };
}

try {
  writeFileSync(output, "", { flag: "wx" });
  const copies = programs.map(prepare);
  const names = readdirSync(templates).sort();
  assert(names.length > 0);
  for (const name of names) {
    const path = join(templates, name);
    const { engine, mainFile, bibTool } = JSON.parse(readFileSync(join(path, "template.json"), "utf8"));
    await compare(copies, "template/" + name, async copy => {
      cpSync(path, join(copy.projects, name), { recursive: true, filter: file => basename(file) !== "template.json" });
      return compile(copy, name, engine, mainFile, bibTool);
    });
  }
  for (const engine of ["lualatex", "latex"]) {
    await compare(copies, "engine/" + engine, async copy => {
      cpSync(join(templates, "blank"), join(copy.projects, engine), { recursive: true, filter: file => basename(file) !== "template.json" });
      return compile(copy, engine, engine, "main.tex");
    });
  }
  for (const choice of pandoc ? ["builtin", "pandoc", "auto"] : ["builtin"]) {
    await compare(copies, "docx/" + choice, copy => roundTrip(copy, choice));
  }
} finally {
  const owned = realpathSync(scratch);
  assert(owned === scratch && dirname(owned) === temp && /^vt-formats-[a-z0-9]{6}$/i.test(basename(owned)));
  rmSync(owned, { recursive: true, maxRetries: 3 });
}
