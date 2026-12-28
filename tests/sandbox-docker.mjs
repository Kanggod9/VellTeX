// The sandbox with a real Docker engine (npm run test:sandbox). Not part of `npm test`: it needs Docker and the
// image named in VELLTEX_TEST_IMAGE.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";

const win = process.platform === "win32";
const cli = process.env.VELLTEX_CLI ?? fileURLToPath(new URL(`../src-tauri/target/debug/velltex-cli${win ? ".exe" : ""}`, import.meta.url));
const image = process.env.VELLTEX_TEST_IMAGE ?? "texlive/texlive:latest";
// Spaces, a comma and accents: all of them are special to some part of the chain.
// Docker Desktop asks once before it shares a folder: VELLTEX_TEST_DIR names one it may use.
const base = mkdtempSync(join(process.env.VELLTEX_TEST_DIR ?? tmpdir(), "velltex sandbox, é "));
after(() => rmSync(base, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }));

let n = 0;
function project(files, meta) {
  const dir = join(base, `case ${++n}`);
  const root = join(dir, "My paper");
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(join(root, name, ".."), { recursive: true });
    writeFileSync(join(root, name), text);
  }
  if (meta) {
    mkdirSync(join(root, ".velltex"), { recursive: true });
    writeFileSync(join(root, ".velltex", "project.json"), JSON.stringify(meta));
  }
  return { root, env: { ...process.env, VELLTEX_TEST_PROFILE: join(dir, "profile") } };
}
const argv = (p, extra) => ["compile", p.root, "--sandbox", "--image", image, "--json", ...extra];
function run(p, ...extra) {
  const r = spawnSync(cli, argv(p, extra), { env: p.env, encoding: "utf8", timeout: 180_000, windowsHide: true, maxBuffer: 64 * 1024 * 1024 });
  if (r.error) throw r.error;
  assert.ok(r.stdout.trim().startsWith("{"), `no report: ${r.stderr}`);
  return JSON.parse(r.stdout);
}
const doc = (body, preamble = "") => `\\documentclass{article}\n${preamble}\n\\begin{document}\n${body}\n\\end{document}\n`;
const slash = (s) => s.replace(/\\/g, "/");
const containers = () => {
  const r = spawnSync("docker", ["ps", "-aq", "--filter", "label=org.velltex.sandbox=1"], { encoding: "utf8" });
  if (r.error) throw r.error;
  return r.stdout.trim().split("\n").filter(Boolean);
};

test("compiles with a bibliography, a subfolder and the cached preamble, with this computer's paths", { concurrency: false }, () => {
  const p = project({
    "main.tex": doc("\\section{One}\\label{s}See~\\ref{s} and~\\cite{k}.\n\\input{parts/a}\n\\bibliographystyle{plain}\\bibliography{refs}", "\\usepackage{amsmath}"),
    "parts/a.tex": "From a subfolder.\n",
    "refs.bib": "@book{k, title={T}, author={A. Uthor}, publisher={P}, year={2020}}\n",
  });
  const first = run(p);
  assert.equal(first.status, "success", first.rawLog.slice(-2000));
  assert.ok(first.passes.some((x) => x.tool === "bibtex"));
  assert.ok(existsSync(first.pdf));
  assert.ok(!first.rawLog.includes("/velltex/"), "the log still has container paths");
  const synctex = gunzipSync(readFileSync(first.synctex)).toString("latin1");
  assert.ok(!synctex.includes("Input:1:/velltex/"), "SyncTeX still has container paths");
  assert.match(synctex, /parts\/a\.tex/);
  // The format built after the first compile must load in the next one.
  const second = run(p);
  assert.equal(second.status, "success");
  // The small image has no mylatexformat: there, documents compile without the cached preamble.
  if (!image.endsWith("-small")) assert.equal(second.preambleCache, "used");
  // Whoever runs VellTeX owns the output and can delete it.
  if (!win) assert.equal(lstatSync(join(first.buildDir, "main.pdf")).uid, process.getuid());
  rmSync(first.buildDir, { recursive: true });
});

test("a main file in a subfolder finds files of the project", () => {
  const p = project({ "doc/main.tex": doc("\\input{shared}\\undefinedcommand"), "shared.tex": "Shared.\n" });
  const r = run(p, "--main", "doc/main.tex");
  const errors = r.entries.filter((e) => e.level === "error");
  assert.deepEqual(errors.map((e) => [e.file, e.line]), [["doc/main.tex", 4]], JSON.stringify(errors));
});

test("a hostile document gets nowhere, even with shell-escape", () => {
  const p = project({
    "main.tex": doc("Hi.\\immediate\\write18{sh ./attack.sh}"),
    "attack.sh": [
      "exec > /velltex/build/report.txt 2>&1",
      "echo uid=$(id -u) caps=$(grep CapEff /proc/self/status | cut -f2)",
      "touch /velltex/project/planted && echo WROTE-PROJECT",
      "touch /usr/planted && echo WROTE-SYSTEM",
      "ls -A /velltex/project/.git | grep . && echo SAW-GIT",
      "ls /sys/class/net | grep -E '^(eth|en)' && echo HAS-NETWORK",
      "getent hosts example.com && echo RESOLVED",
      "ln -s /velltex/project/main.tex /velltex/build/main.vt-idxsig",
      "ln -s /etc /velltex/build/_view",
      "mkfifo /velltex/build/main.blg",
      "echo done",
    ].join("\n"),
    ".git/config": "[remote]\n  url = https://user:token@example.com\n",
  });
  const r = run(p, "--shell-escape");
  const bd = r.buildDir;
  assert.ok(["success", "error"].includes(r.status), r.rawLog.slice(-1500));
  const report = readFileSync(join(bd, "report.txt"), "utf8");
  assert.match(report, /caps=\s*0000000000000000/);
  assert.match(report, /done\s*$/, "the attack did not run to its end");
  for (const bad of ["WROTE-PROJECT", "WROTE-SYSTEM", "SAW-GIT", "HAS-NETWORK", "RESOLVED"]) assert.ok(!report.includes(bad), report);
  assert.ok(!existsSync(join(p.root, "planted")));
  for (const f of readdirSync(bd)) assert.ok(!lstatSync(join(bd, f)).isSymbolicLink(), f);
});

test("files outside the project cannot be read", () => {
  const p = project({ "main.tex": "" });
  const secret = join(p.root, "..", "secret.tex");
  writeFileSync(secret, "TOP-SECRET-TEXT");
  let link = "";
  try {
    symlinkSync(secret, join(p.root, "link.tex"));
    link = "\\IfFileExists{link.tex}{\\typeout{READ-LINK}\\input{link}}{}";
  } catch { /* Windows without the right to create links */ }
  writeFileSync(join(p.root, "main.tex"), doc(`\\IfFileExists{../secret.tex}{\\typeout{READ-PARENT}}{}\\IfFileExists{${slash(secret)}}{\\typeout{READ-ABSOLUTE}}{}${link}Ok.`));
  const r = run(p);
  assert.equal(r.status, "success", r.rawLog.slice(-1500));
  assert.doesNotMatch(r.rawLog.replace(/\\typeout\{[^}]*\}/g, ""), /READ-(PARENT|ABSOLUTE|LINK)/);
});

test("switching between local and sandbox never mixes build files", () => {
  const p = project({ "main.tex": doc("Hi.") });
  const r = run(p);
  const note = `${r.buildDir}.runner`;
  assert.match(readFileSync(note, "utf8"), /^sha256:/);
  writeFileSync(join(r.buildDir, "stale.aux"), "x");
  writeFileSync(note, "sha256:another-image");
  assert.equal(run(p).status, "success");
  assert.ok(!existsSync(join(r.buildDir, "stale.aux")));
});

test("a runaway document is stopped and leaves no container", { timeout: 120_000 }, async () => {
  const before = containers();
  const p = project({ "main.tex": doc("\\def\\x{\\x}\\x") });
  const child = spawn(cli, argv(p, ["--timeout", "10"]), { env: p.env, windowsHide: true, stdio: ["ignore", "pipe", "ignore"] });
  let out = "";
  child.stdout.on("data", (d) => { out += d; });
  await new Promise((r) => child.on("exit", r));
  assert.equal(JSON.parse(out).status, "timeout");
  assert.deepEqual(containers(), before);
});

test("without Docker nothing is compiled", { skip: process.platform === "linux" && "docker is in /usr/bin" }, () => {
  const p = project({ "main.tex": doc("Hi.") });
  const bin = join(base, "empty");
  mkdirSync(bin, { recursive: true });
  chmodSync(bin, 0o755);
  const env = { ...p.env, PATH: [bin, win ? "C:\\Windows\\System32" : "/bin"].join(delimiter), Path: undefined, DOCKER_HOST: "tcp://127.0.0.1:1" };
  const r = spawnSync(cli, argv(p, []), { env, encoding: "utf8", timeout: 60_000, windowsHide: true });
  assert.notEqual(r.status, 0);
  assert.match(r.stderr, /Nothing was compiled/);
  assert.ok(!existsSync(join(p.env.VELLTEX_TEST_PROFILE, "data", "builds")));
});
