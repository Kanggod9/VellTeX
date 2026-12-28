// Windows. Launch a fresh release build, exercise the real WebView, then close only that process.
// node bench/desktop.mjs PATH_TO_VELLTEX.exe suite NEW_OUTPUT.json
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import puppeteer from "puppeteer-core";

const [exeArg, workload = "suite", output, projectTemp] = process.argv.slice(2);
// Compare two schedules in the same UI. A delay after dispatch changes the
// effective typing rate when the time taken to process a key changes.
const schedule = /^(paced|relative)-(search|pages|small)$/.exec(workload);
const mode = schedule ? { search: "flows", pages: "large-main", small: "small" }[schedule[2]] : workload;
const observeKeys = !!schedule || mode === "input";
assert(process.platform === "win32" && exeArg && process.env.TEX_BIN, "Requires Windows, embedded VellTeX and TEX_BIN");
assert(schedule || ["suite", "stress", "flows", "profile", "large-main", "profile-main", "startup", "cadence", "input", "tools", "tree", "preview", "profile-pdf", "io", "endurance", "edits", "memory", "cjk"].includes(mode));
const preview = mode === "preview" || mode === "profile-pdf";
const largeMain = preview || mode === "large-main" || mode === "profile-main";
const profileRun = mode === "profile" || mode === "profile-main";
assert(output && !existsSync(output), "Supply a new output file");
const exe = realpathSync(exeArg);
const temp = realpathSync(tmpdir());
// Isolate project storage from WebView startup I/O. Even when a parent is
// supplied, write only to a new private subdirectory, never to a real project.
assert(!projectTemp || mode === "suite" || mode === "stress");
const projectParent = projectTemp ? realpathSync(projectTemp) : temp;
const scratch = mkdtempSync(join(temp, "vt-desktop-"));
const projectScratch = projectTemp ? mkdtempSync(join(projectParent, "vt-projects-")) : scratch;
const projects = join(projectScratch, "projects");
const profile = join(scratch, "profile");
const agent = join(scratch, "agent");
for (const path of [projects, join(profile, "config"), agent]) mkdirSync(path, { recursive: true });
const inherited = { ...process.env };
if (projectTemp) inherited.GIT_CEILING_DIRECTORIES = projectScratch;
if (mode === "tools") {
  // Never inherit a work tree, index, credentials or hooks from the invoking repository.
  for (const key of Object.keys(inherited)) if (/^GIT_/i.test(key)) delete inherited[key];
  inherited.GIT_CEILING_DIRECTORIES = scratch;
  inherited.GIT_CONFIG_GLOBAL = join(scratch, "gitconfig");
  inherited.GIT_TEMPLATE_DIR = join(scratch, "empty-templates");
  mkdirSync(inherited.GIT_TEMPLATE_DIR);
  writeFileSync(inherited.GIT_CONFIG_GLOBAL, "[user]\nname = Fixture\nemail = test@example.invalid\n");
}
writeFileSync(join(profile, "config", "settings.json"), JSON.stringify({
  projectsRoot: projects, language: "en", tex: { binDir: resolve(process.env.TEX_BIN) }, updates: { autoCheck: false },
}));
const now = () => performance.now();
let app, browser, page, local, results;

async function wait(check, name, timeout = 90000) {
  const end = now() + timeout;
  while (now() < end) {
    assert.equal(app.exitCode, null, "Test app exited");
    const result = await check();
    if (result) return result;
    await sleep(20);
  }
  throw Error("Timed out waiting for " + name);
}

async function tool(name, args = {}) {
  const res = await fetch(`http://127.0.0.1:${local.port}/v1/tools/${name}`, {
    method: "POST", headers: { Authorization: "Bearer " + local.token, "Content-Type": "application/json" },
    body: JSON.stringify(args), signal: AbortSignal.timeout(120000), redirect: "error",
  });
  const answer = await res.json();
  assert(answer.ok, name + " failed: " + answer.error);
  return answer.result;
}

function ipc(command, args = {}) {
  return page.evaluate(([cmd, a]) => window.__TAURI_INTERNALS__.invoke(cmd, a), [command, args]);
}

async function measure(name, count, fn) {
  const samples = results[name] = [];
  let answer;
  for (let i = 0; i < count; i++) {
    const t = now();
    answer = await fn(i);
    samples.push(now() - t);
  }
  return answer;
}

async function launch() {
  results = { mode: workload };
  if (projectTemp) results.separateProjectFolder = true;
  browser = page = local = undefined;
  const listener = createServer().listen(0, "127.0.0.1");
  await once(listener, "listening");
  const port = listener.address().port;
  listener.close();
  await once(listener, "close");
  const start = now();
  app = spawn(exe, [], {
    cwd: dirname(exe), windowsHide: true, stdio: "ignore",
    env: {
      ...inherited, VELLTEX_TEST_PROFILE: profile, VELLTEX_AGENT_DIR: agent, VELLTEX_MCP_NO_LAUNCH: "1",
      VELLTEX_AGENT: "1", VELLTEX_DEVTOOLS_PORT: String(port), WEBVIEW2_USER_DATA_FOLDER: join(scratch, "webview"),
      TEMP: scratch, TMP: scratch,
    },
  });
  const closed = once(app, "exit");
  try {
    const registration = join(agent, "instances", app.pid + ".json");
    local = await wait(() => {
      try { return JSON.parse(readFileSync(registration, "utf8")); } catch { return null; }
    }, "registration");
    assert.equal(local.pid, app.pid);
    assert(Number.isInteger(local.port) && local.port > 0 && local.port <= 65535);
    results.registrationMs = now() - start;
    await wait(async () => {
      try {
        const res = await fetch(`http://127.0.0.1:${local.port}/v1/hello`, {
          headers: { Authorization: "Bearer " + local.token }, redirect: "error", signal: AbortSignal.timeout(3000),
        });
        const hello = await res.json();
        return hello.pid === app.pid && hello.ready;
      } catch { return false; }
    }, "this instance's agent");
    results.readyMs = now() - start;
    browser = await puppeteer.connect({ browserURL: "http://127.0.0.1:" + port, defaultViewport: null });
    const current = await wait(async () => (await browser.pages()).find(p => /^https?:\/\/tauri\.localhost\//.test(p.url())), "WebView");
    // Never send test commands or close an unrelated WebView.
    const settings = await current.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_settings"));
    assert.equal(settings.projectsRoot, projects);
    page = current;
    await page.waitForSelector(".dash");
    results.dashboardMs = now() - start;
    results.navigation = await page.evaluate(() => {
      const n = performance.getEntriesByType("navigation")[0];
      return [performance.now(), n.responseEnd, n.domInteractive, n.domContentLoadedEventEnd, n.loadEventEnd];
    });
    results.paint = await page.evaluate(() => performance.getEntriesByType("paint").map(e => [e.name, e.startTime]));
    const state = await wait(async () => {
      const s = await tool("get_state");
      return s.tex !== "checking" && s;
    }, "TeX detection");
    results.texReadyMs = now() - start;
    results.envInfoMs = await page.evaluate(() => performance.getEntriesByType("resource")
      .filter(r => new URL(r.name).pathname === "/env_info").map(r => r.duration));
    assert.equal(state.view, "dashboard");
    assert(!state.project && state.tex);
    results.version = state.app.version;
    results.tex = state.tex.name;
    if (mode === "startup") {
      results.timings = await page.evaluate(() => {
        const n = performance.getEntriesByType("navigation")[0];
        return Object.fromEntries(["fetchStart", "domainLookupStart", "domainLookupEnd", "connectStart",
          "secureConnectionStart", "connectEnd", "requestStart", "responseStart", "responseEnd",
          "domInteractive", "domContentLoadedEventEnd", "loadEventEnd", "transferSize"].map(k => [k, n[k]]));
      });
      results.assets = await page.evaluate(() => performance.getEntriesByType("resource")
        .filter(r => new URL(r.name).hostname === "tauri.localhost")
        .map(r => ({ asset: new URL(r.name).pathname, startMs: r.startTime, responseMs: r.responseStart, endMs: r.responseEnd })));
    } else if (mode === "io") {
      await calibrateReads();
    } else if (mode === "tools") {
      await checkTools();
    } else if (mode === "cjk") {
      await checkCjk();
    } else if (mode === "memory") {
      await sampleProcesses(start);
    } else {
      await run(start);
    }
    return results;
  } finally {
    if (page && !page.isClosed()) {
      await ipc("plugin:window|destroy", { label: "main" }).catch(() => {});
    }
    browser?.disconnect();
    if (app.exitCode === null) await Promise.race([closed, sleep(3500, null, { ref: false })]);
    if (app.exitCode === null) app.kill();
    await closed;
  }
}

try {
  const report = await launch();
  if (mode === "startup") {
    report.reopens = [];
    for (let i = 0; i < 2; i++) {
      await sleep(1500);
      report.reopens.push(await launch());
    }
  }
  writeFileSync(output, JSON.stringify(report, null, 2) + "\n", { flag: "wx" });
  console.log(mode, output);
} finally {
  try {
    await removeRun(scratch, temp, /^vt-desktop-[a-z0-9]{6}$/i);
  } finally {
    if (projectTemp) await removeRun(projectScratch, projectParent, /^vt-projects-[a-z0-9]{6}$/i);
  }
}

async function removeRun(path, parent, pattern) {
  // On Windows the WebView subprocesses may still have database files open
  // for a short time after the desktop process exits.
  const deadline = now() + 45000;
  while (existsSync(path)) {
    const owned = realpathSync(path);
    assert(owned === path && dirname(owned) === parent && pattern.test(basename(owned)));
    try {
      rmSync(owned, { recursive: true, maxRetries: 1 });
      break;
    } catch (error) {
      if (now() >= deadline || !["EBUSY", "EPERM", "ENOTEMPTY", "EACCES"].includes(error.code)) throw error;
      await sleep(1000);
    }
  }
}

function partName(i) {
  return "part-" + String(i).padStart(5, "0") + ".tex";
}
// Runs in the WebView only in the input diagnostic. Observe the actual characters
// in the first line, then the frame callback following that DOM change. Neither
// timestamp includes the compositor presenting pixels on the physical display.
function observeInput(suffix) {
  const editor = document.activeElement;
  const down = [], dom = [], frame = [];
  const onKey = e => { if (e.key === "x") down.push(performance.now()); };
  const line = () => editor.querySelector(".cm-line")?.textContent;
  if (line() !== "% " + suffix) throw new Error("Unexpected starting line");
  const pattern = suffix === "title" ? /^% (x+)title$/ : /^% (x+)chapter$/;
  const observer = new MutationObserver(() => {
    if (dom.length === down.length) return;
    const count = pattern.exec(line())?.[1].length;
    if (!count || count > down.length) return;
    const changed = performance.now();
    while (dom.length < count) {
      const i = dom.length;
      dom.push(changed - down[i]);
      requestAnimationFrame(() => { frame[i] = performance.now() - down[i]; });
    }
  });
  observer.observe(editor, { subtree: true, childList: true, characterData: true });
  window.addEventListener("keydown", onKey, true);
  window.vtInput = { frame, finish() {
    observer.disconnect();
    window.removeEventListener("keydown", onKey, true);
    if (line() !== "% " + "x".repeat(down.length) + suffix) throw new Error("Unexpected final line");
    return { dom, frame, down: down.map(t => t - down[0]) };
  } };
}

function generate(label, count) {
  const root = join(projects, label);
  mkdirSync(join(root, ".velltex"), { recursive: true });
  writeFileSync(join(root, ".velltex", "project.json"), JSON.stringify({
    name: label, mainFile: "main.tex", engine: "pdflatex",
  }));
  const pages = Array.from({ length: count ? 12 : 1 }, (_, i) =>
    `\\section{Results ${i}}\\label{sec:${i}}\n` + "The measured frequency of the signal is $x^2 + y^2$. ".repeat(14) + "\n"
  );
  const section = !count ? "" : Array.from({ length: 1000 }, (_, i) =>
    `\\section{Section ${i}}\\label{sec:large${i}}\nThe measured frequency of the signal is $x^2 + y^2$.\n\n` +
    "% Comment about the frequencies of the different components of the signal.\n".repeat(17)
  ).join("");
  const body = largeMain ? section : pages.join("\\newpage\n");
  writeFileSync(join(root, "main.tex"),
    "% title\n\\documentclass{article}\n\\usepackage{amsmath}\n\\begin{document}\n" + body + "\\end{document}\n");
  if (count) {
    writeFileSync(join(root, "chapter.tex"), "% chapter\n" + section);
    writeFileSync(join(root, "dense.txt"), ("Δx 🦀 ".repeat(50) + " needle ").repeat(2000));
    for (let i = 0; i < count; i++) {
      writeFileSync(join(root, partName(i)), `\\section{Section ${i}}\nThe signal is visible. \\label{lab:${i}}\n`);
    }
  }
  return root;
}

async function checkTools() {
  const path = generate("tools", 500);
  const plain = await measure("unversionedMs", 7, () => ipc("git_status", { path }));
  assert(plain.gitAvailable && !plain.isRepo && plain.userName === "Fixture");
  // The repository exists only in this new test directory. No commits or remotes.
  await ipc("git_action", { path, action: "init" });
  assert(existsSync(join(path, ".git", "HEAD")));
  const status = await measure("gitStatusMs", 11, () => ipc("git_status", { path }));
  assert(status.isRepo && status.branch === "main" && status.userEmail === "test@example.invalid");
  assert.equal(status.remotes.length, 0);
  assert.equal(status.files.filter(f => f.status === "??" && f.path.endsWith(".tex")).length, 502);
  const cached = await measure("envCachedMs", 7, () => ipc("env_info", { refresh: false }));
  const fresh = await measure("envRefreshMs", 5, () => ipc("env_info", { refresh: true }));
  assert.deepEqual(fresh.tex, cached.tex);
  assert.equal(fresh.tex.name, results.tex);
}

// Requires the batch command. Compare transports in the same WebView, with
// the order reversed on alternate rounds and every response checked in place.
async function calibrateReads() {
  const path = generate("io", 512);
  const files = Array.from({ length: 512 }, (_, i) => partName(i));
  const sizes = [[1, 512], [32, 1], [32, 2], [32, 4], [32, 8], [32, 16], [8, 32], [16, 8], [4, 32], [1, 32]];
  for (let round = 0; round < 4; round++) {
    const times = results["io" + round] = [];
    for (const [size, workers] of sizes) {
      const ms = await page.evaluate(async ({ path, files, size, workers }) => {
        const invoke = window.__TAURI_INTERNALS__.invoke;
        let next = 0, total = 0;
        const start = performance.now();
        async function read() {
          while (next < files.length) {
            const i = next;
            next += size;
            const batch = files.slice(i, i + size);
            const data = size === 1
              ? [await invoke("read_text", { path, file: batch[0] })]
              : await invoke("read_index_files", { path, files: batch });
            if (data.length !== batch.length || data.some((s, k) => !s?.includes("lab:" + (i + k) + "}"))) {
              throw Error("Unexpected file order or contents");
            }
            total += data.length;
          }
        }
        await Promise.all(Array.from({ length: workers }, read));
        if (total !== files.length) throw Error("Incomplete read");
        return performance.now() - start;
      }, { path, files, size, workers });
      times.push([size, workers, ms]);
    }
    sizes.reverse();
  }
}

// Sample only the test app and its WebView. Keep continuous counter collection
// out of all latency runs. Both the set of processes and sample intervals matter.
async function sampleProcesses(launched) {
  const cdp = await browser.target().createCDPSession();
  const ids = async () => [app.pid, ...(await cdp.send("SystemInfo.getProcessInfo"))
    .processInfo.map(p => p.id).sort((a, b) => a - b)];
  const targets = await ids();
  const stop = join(scratch, "done");
  const script = join(import.meta.dirname, "desktop-processes.ps1");
  const child = spawn(process.env.VT_PWSH || "powershell.exe", [
    "-NoProfile", "-File", script, "-Ids", targets.join(","), "-StopFile", stop,
  ], { windowsHide: true, stdio: ["ignore", "pipe", "inherit"] });
  const closed = once(child, "close");
  let data = "";
  child.stdout.on("data", buf => { data += buf; });
  try {
    await wait(() => {
      assert.equal(child.exitCode, null, "Sampler stopped early");
      return data.includes("\n");
    }, "resource counters");
    await run(launched);
    await sleep(600);
    assert.deepEqual(await ids(), targets, "Process set changed during memory sampling");
  } finally {
    writeFileSync(stop, "", { flag: "wx" });
    const [code] = await closed;
    assert.equal(code, 0);
  }
  const samples = data.trim().split(/\r?\n/).map(line => JSON.parse(line));
  assert(samples.length > 2 && samples.every(row => row.count === targets.length && row.privateMiB > 0));
  results.samples = samples;
}

// Use the normal XeLaTeX route and the embedded PDF viewer. This exercises
// installed font data, the text layer, PDF search and the agent independently.
async function checkCjk() {
  const src = join(import.meta.dirname, "..", "templates", "chinese-ctex");
  const target = join(projects, "chinese-ctex");
  const { mainFile, engine, bibTool } = JSON.parse(readFileSync(join(src, "template.json"), "utf8"));
  assert.equal(engine, "xelatex");
  cpSync(src, target, { recursive: true, filter: p => basename(p) !== "template.json" });
  mkdirSync(join(target, ".velltex"), { recursive: true });
  writeFileSync(join(target, ".velltex", "project.json"), JSON.stringify({ name: "CJK", mainFile, engine, bibTool }));
  const errors = [];
  page.on("console", message => {
    if (/cMapUrl|loadFont|font loading/i.test(message.text())) errors.push("font");
  });
  page.on("pageerror", error => errors.push(error.name));
  const opened = await tool("open_project", { path: target });
  assert.equal(opened.path.toLowerCase(), target.toLowerCase());
  await page.waitForSelector(".pdf-page canvas", { timeout: 150000 });
  await wait(async () => !(await tool("get_state")).compile.running, "finish build");
  assert.equal((await tool("get_state")).compile.lastStatus, "success");
  const terms = ["论文标题", "中文学术文章", "实验结果", "结论", "ctexart"];
  const containsAll = text => terms.every(term => text.replace(/\s+/gu, "").includes(term));
  assert(containsAll((await tool("read_file", { file: mainFile }))._text));
  await page.waitForFunction(() => document.querySelectorAll(".pdf-page").length === 2);
  const layers = [];
  for (const n of [1, 2]) {
    const selector = '.pdf-page[data-page="' + n + '"]';
    await page.$eval(selector, el => el.scrollIntoView());
    await page.waitForFunction(s => document.querySelector(s + " canvas")?.width &&
      document.querySelector(s + " .textLayer")?.textContent.length, {}, selector);
    layers.push(await page.$eval(selector + " .textLayer", el => el.textContent));
  }
  assert(containsAll(layers.join(" ")), "Composite text missing in the PDF viewer");
  const agentText = (await tool("pdf_text", { fromPage: 1, toPage: 2 }))._text;
  assert(containsAll(agentText), "Composite text missing in the agent");
  // Enter the first character as soon as the input is mounted. A deferred
  // select() used to replace that character when the next key arrived.
  await page.evaluate(() => {
    const observer = new MutationObserver(() => {
      const input = document.querySelector(".pdf-findbar input");
      if (!input) return;
      observer.disconnect();
      input.focus();
      document.execCommand("insertText", false, "c");
    });
    observer.observe(document.documentElement, { subtree: true, childList: true });
  });
  await page.click('button[title^="Find in PDF"]');
  await page.waitForSelector(".pdf-findbar input", { visible: true });
  await page.waitForFunction(() => document.querySelector(".pdf-findbar input")?.value === "c");
  await sleep(85);
  await page.keyboard.type("texart");
  assert.equal(await page.$eval(".pdf-findbar input", input => input.value), "ctexart");
  await page.keyboard.down("Control");
  await page.keyboard.down("Shift");
  await page.keyboard.press("p");
  await page.keyboard.up("Shift");
  await page.keyboard.up("Control");
  assert.deepEqual(await page.$eval(".pdf-findbar input", input =>
    [input === document.activeElement, input.selectionStart, input.selectionEnd]), [true, 0, 7]);
  await page.keyboard.press("Escape");
  await page.waitForSelector(".pdf-findbar input", { hidden: true });
  await page.click('button[title^="Find in PDF"]');
  await page.waitForSelector(".pdf-findbar input", { visible: true });
  assert.deepEqual(await page.$eval(".pdf-findbar input", input =>
    [input === document.activeElement, input.value]), [true, ""]);
  for (const term of terms) {
    await page.$eval(".pdf-findbar input", el => el.select());
    await page.keyboard.type(term);
    await page.waitForFunction(needle => {
      const active = Array.from(document.querySelectorAll(".pdf-search-hl.active"));
      return active.map(node => node.textContent).join("") === needle;
    }, {}, term);
    const selected = await page.evaluate(() => {
      const spans = document.querySelectorAll(".pdf-search-hl.active");
      const selection = window.getSelection();
      const range = document.createRange();
      range.setStartBefore(spans[0]);
      range.setEndAfter(spans[spans.length - 1]);
      selection.removeAllRanges();
      selection.addRange(range);
      const picked = selection.toString();
      selection.removeAllRanges();
      return picked;
    });
    assert.equal(selected.replace(/\s+/gu, ""), term);
  }
  assert.deepEqual(errors, []);
  const han = text => text.match(/\p{Script=Han}/gu)?.length ?? 0;
  assert.equal(han(layers.join("")), han(agentText));
  results.cjk = { engine, han: layers.map(han), agentHan: han(agentText), terms: terms.length, errors };
}

async function run(launched) {
  const errors = [];
  page.on("pageerror", e => errors.push(e.message.slice(0, 140)));
  const cdp = await page.createCDPSession();
  await cdp.send("Performance.enable");
  const metrics = async () => Object.fromEntries((await cdp.send("Performance.getMetrics")).metrics.map(m => [m.name, m.value]));
  const browserCdp = await browser.target().createCDPSession();
  const cpu = async () => (await browserCdp.send("SystemInfo.getProcessInfo")).processInfo;
  results.dashboardHeapMiB = (await metrics()).JSHeapUsedSize / 1048576;
  await page.evaluate(() => {
    performance.setResourceTimingBufferSize(20000);
    window.indexEvents = [];
    window.addEventListener("vt-index-updated", () => window.indexEvents.push(performance.now()));
    window.longTasks = [];
    new PerformanceObserver(list => {
      for (const entry of list.getEntries()) window.longTasks.push(entry.duration);
    }).observe({ type: "longtask" });
  });
  const resources = () => page.evaluate(() => {
    const counts = {};
    for (const r of performance.getEntriesByType("resource")) {
      const url = new URL(r.name);
      if (url.hostname === "ipc.localhost") counts[url.pathname] = (counts[url.pathname] ?? 0) + 1;
    }
    return counts;
  });
  async function memory(label) {
    const ids = [app.pid, ...(await cpu()).map(p => p.id)];
    results[label + "HeapMiB"] = (await metrics()).JSHeapUsedSize / 1048576;
    const script = join(import.meta.dirname, "desktop-processes.ps1");
    const child = spawn(process.env.VT_PWSH || "powershell.exe", ["-NoProfile", "-File", script, "-Ids", ids.join(",")],
      { windowsHide: true, stdio: ["ignore", "pipe", "inherit"] });
    let data = "";
    child.stdout.on("data", buf => { data += buf; });
    const [code] = await once(child, "close");
    assert.equal(code, 0);
    results[label + "Memory"] = JSON.parse(data);
  }

  async function load(label, path) {
    await page.evaluate(() => {
      window.indexEvents = [];
      window.longTasks = [];
      performance.clearResourceTimings();
    });
    const t = now();
    const webStart = await page.evaluate(() => performance.now());
    const answer = await tool("open_project", { path });
    results[label + "OpenMs"] = now() - t;
    assert.equal(answer.path.toLowerCase(), path.toLowerCase());
    await page.waitForSelector(".cm-content");
    // The project switch clears the previous index before the initial rebuild publishes.
    await page.waitForFunction(() => window.indexEvents.length >= 2, { timeout: 60000 });
    results[label + "IndexMs"] = await page.evaluate(t => window.indexEvents[1] - t, webStart);
    const calls = await resources();
    results[label + "IndexIPC"] = (calls["/read_text"] ?? 0) + (calls["/read_index_files"] ?? 0);
    results[label + "IndexBatches"] = calls["/read_index_files"] ?? 0;
    await page.waitForSelector(".pdf-page canvas", { timeout: 90000 });
    results[label + "PdfVisibleMs"] = now() - t;
    if (label === "small" || results.smallPdfVisibleMs === undefined) results.launchToCanvasMs = now() - launched;
    const state = await tool("get_state");
    assert.equal(state.compile.lastStatus, "success");
    assert(state.compile.autoCompile);
    results[label + "Pages"] = await page.$$eval(".pdf-page", rows => rows.length);
    results[label + "OpenLongTasksMs"] = await page.evaluate(() => window.longTasks.slice(0, 20));
    const reads = await page.evaluate(t => {
      const indexReady = window.indexEvents[1];
      const entries = performance.getEntriesByType("resource").filter(r => {
        const url = new URL(r.name);
        return url.hostname === "ipc.localhost" && ["/read_text", "/read_index_files"].includes(url.pathname)
          && r.startTime >= t && r.responseEnd <= indexReady;
      });
      if (!entries.length) return null;
      const first = Math.min(...entries.map(r => r.startTime)), last = Math.max(...entries.map(r => r.responseEnd));
      return [first - t, last - first, indexReady - last];
    }, webStart);
    if (reads) [results[label + "FirstReadMs"], results[label + "ReadSpanMs"], results[label + "AfterReadsMs"]] = reads;
    results[label + "OpenRequests"] = await page.evaluate(t => {
      const phases = [];
      for (const r of performance.getEntriesByType("resource")) {
        const url = new URL(r.name);
        if (url.hostname !== "ipc.localhost") continue;
        if (["/open_project", "/collab_resume", "/file_tree", "/compile", "/read_pdf"].includes(url.pathname)) {
          phases.push({ name: url.pathname, startMs: r.startTime - t, endMs: r.responseEnd - t });
        }
      }
      return phases;
    }, webStart);
  }

  async function type(label, file, n, previous = 0) {
    const original = schedule && readFileSync(join(projects, label, file), "utf8");
    await tool("select_text", { file, startLine: 1, startColumn: 3, endLine: 1, endColumn: 3 });
    await sleep(750);
    await page.waitForFunction(() => document.activeElement?.classList.contains("cm-content"));
    assert.equal(await page.evaluate(() => document.visibilityState), "visible");
    await page.evaluate(() => {
      window.vtTimes = [];
      window.longTasks = [];
      window.vtKey = e => {
        if (e.key !== "x") return;
        const t = performance.now();
        requestAnimationFrame(() => window.vtTimes.push(performance.now() - t));
      };
      window.addEventListener("keydown", window.vtKey, true);
    });
    if (observeKeys) await page.evaluate(observeInput, file === "main.tex" ? "title" : "chapter");
    if (profileRun) {
      await cdp.send("Profiler.enable");
      await cdp.send("Profiler.start");
    }
    const p0 = await cpu(), before = await metrics();
    const send = [];
    const paced = mode === "cadence" || schedule?.[1] === "paced";
    let due = now();
    for (let i = 0; i < n; i++) {
      const started = now();
      await page.keyboard.press("x");
      send.push(now() - started);
      // Vary the cadence independently of dispatch time and display refresh.
      // Match the typical rate of the diagnostic's 40 ms post-dispatch wait.
      due += schedule ? 40 + (i * 7) % 17 : 45 + (i * 37) % 49;
      await sleep(paced ? Math.max(0, due - now()) : 40);
    }
    const m = await metrics(), p1 = await cpu();
    if (profileRun) {
      const data = await cdp.send("Profiler.stop");
      writeFileSync(output + "." + label + ".cpuprofile", JSON.stringify(data.profile), { flag: "wx" });
      await cdp.send("Profiler.disable");
    }
    await page.waitForFunction(n => window.vtTimes.length === n, {}, n);
    results[label + "KeyToFrameMs"] = await page.evaluate(() => {
      window.removeEventListener("keydown", window.vtKey, true);
      return window.vtTimes;
    });
    results[label + "KeyDispatchMs"] = send;
    if (observeKeys) {
      await page.waitForFunction(n => window.vtInput.frame.length === n, {}, n);
      const { dom, frame, down } = await page.evaluate(() => window.vtInput.finish());
      assert.equal(dom.length, n);
      assert(dom.every((t, i) => Number.isFinite(t) && t >= 0 && frame[i] >= t));
      results[label + "KeyToDomMs"] = dom;
      results[label + "KeyToUpdatedFrameMs"] = frame;
      if (schedule) results.downMs = down;
    }
    results[label + "LongTasksMs"] = await page.evaluate(() => window.longTasks);
    const fields = ["TaskDuration", "ScriptDuration", "LayoutDuration", "RecalcStyleDuration",
      "LayoutCount", "RecalcStyleCount", "JSHeapUsedSize", "Nodes"];
    results[label + "Metrics"] = Object.fromEntries(fields.map(k => [k, m[k] - before[k]]));
    results[label + "WebviewCpuMs"] = p1.map(p => [
      p.type, 1000 * (p.cpuTime - (p0.find(x => x.id === p.id)?.cpuTime ?? p.cpuTime)),
    ]);
    const prefix = "% " + "x".repeat(previous + n);
    const r = await tool("read_file", { file, startLine: 1, endLine: 1 });
    assert(r._text.startsWith(prefix));
    await wait(() => readFileSync(join(projects, label, file), "utf8").startsWith(prefix), "autosave");
    await sleep(1150);
    await wait(async () => !(await tool("get_state")).compile.running, "auto compile");
    assert.equal((await tool("get_state")).compile.lastStatus, "success");
    if (schedule) {
      assert.equal(readFileSync(join(projects, label, file), "utf8"), prefix + original.slice(2));
      results.verifiedSave = true;
    }
  }

  if (mode === "edits") {
    const { exerciseEdits } = await import("./edits.mjs");
    await exerciseEdits({ path: generate("bulk", 0), results, load, tool, ipc, measure, wait });
    await tool("close_project");
    assert.equal((await tool("get_state")).view, "dashboard");
    assert.deepEqual(errors, []);
    return;
  }
  if (mode === "small") {
    await load("small", generate("small", 0));
    await type("small", "main.tex", 120);
    await tool("close_project");
    assert.equal((await tool("get_state")).view, "dashboard");
    assert.deepEqual(errors, []);
    return;
  }
  if (mode === "suite" || mode === "profile") {
    await load("small", generate("small", 0));
    await type("small", "main.tex", 24);
  }
  const count = mode === "stress" || mode === "tree" || mode === "memory" ? 2000 : 500;
  const path = generate("large", count);
  await load("large", path);
  await sleep(1400);
  if (preview) {
    assert.equal(results.largePages, 100);
    const { exercisePreview } = await import("./preview.mjs");
    await memory("before");
    await exercisePreview({ page, tool, results, metrics, cdp, output });
    await memory("after");
    await tool("close_project");
    assert.equal((await tool("get_state")).view, "dashboard");
    assert.deepEqual(errors, []);
    return;
  }
  const file = largeMain ? "main.tex" : "chapter.tex";
  if (!largeMain) {
    const opened = await measure("openChapterMs", 1, () => tool("open_file", { file, line: 1, column: 3 }));
    assert.equal(opened.opened, file);
  }
  await page.waitForFunction(() => document.querySelectorAll(".outline-row").length === 1000);
  assert.equal(await page.$$eval(".tree-row", rows => rows.length), count + 3);
  await sleep(1200);
  if (mode === "tree") {
    const { exerciseTree } = await import("./tree.mjs");
    await exerciseTree(page, path, results, metrics);
    await tool("close_project");
    assert.equal((await tool("get_state")).view, "dashboard");
    assert.deepEqual(errors, []);
    return;
  }
  if (mode === "flows") await checkFlows(file);
  await memory("before");
  if (mode === "endurance") {
    // This separate memory experiment keeps lint, undo, autosave and auto-compile
    // enabled. Request GC only between bursts, outside the typing measurements.
    const original = readFileSync(join(path, file), "utf8");
    assert(original.startsWith("% chapter"));
    const cycles = results.cycles = [];
    for (let round = 0; round <= 8; round++) {
      if (round) {
        await type("large", file, 75, 75 * (round - 1));
        const expected = "% " + "x".repeat(75 * round) + original.slice(2);
        assert.equal(readFileSync(join(path, file), "utf8"), expected);
        assert.equal(await page.$$eval(".outline-row", rows => rows.length), 1000);
        await sleep(800);
      }
      const heapMiB = (await metrics()).JSHeapUsedSize / 1048576;
      await cdp.send("HeapProfiler.collectGarbage");
      const after = await metrics();
      cycles.push({
        keys: round * 75, heapMiB, retainedMiB: after.JSHeapUsedSize / 1048576,
        nodes: after.Nodes, listeners: after.JSEventListeners,
        scriptMs: round ? results.largeMetrics.ScriptDuration * 1000 : 0,
        keyToFrameMs: round ? results.largeKeyToFrameMs : [],
      });
    }
  } else {
    await type("large", file, mode === "cadence" || observeKeys ? 120 : 32);
  }
  await memory("after");
  if (mode === "flows") {
    assert.equal(await page.$$eval(".search-hit", rows => rows.length), 2000);
    await tool("update_settings", { patch: { language: "de" } });
    await page.waitForFunction(() => [...document.querySelectorAll(".panel-head h3")].some(e => e.textContent === "Projekt durchsuchen"));
    await tool("update_settings", { patch: { language: "en" } });
    await page.waitForSelector('input[placeholder^="Search in all files"]');
    assert.equal(await page.$$eval(".search-hit", rows => rows.length), 2000);
    results.searchLanguageAndTyping = true;
  }
  if (mode === "suite" || mode === "stress") {
    await operations(path, file);
    results.ipcCounts = await resources();
  }
  await tool("close_project");
  assert.equal((await tool("get_state")).view, "dashboard");
  assert.deepEqual(errors, []);
}

async function checkFlows(file) {
  await page.click('.tree-row[title="main.tex"]');
  await page.waitForSelector('.tree-row.active[title="main.tex"]');
  await page.waitForFunction(() => document.querySelectorAll(".outline-row").length === 12);
  await page.click('.tree-row[title="chapter.tex"]');
  await page.waitForSelector('.tree-row.active[title="chapter.tex"]');
  await page.waitForFunction(() => document.querySelectorAll(".outline-row").length === 1000);
  const headings = titles => page.waitForFunction(titles =>
    titles.every(s => [...document.querySelectorAll(".panel-head h3")].some(e => e.textContent === s)), {}, titles);
  await tool("update_settings", { patch: { language: "de" } });
  await headings(["Dateien", "Gliederung der Datei"]);
  await tool("update_settings", { patch: { language: "en" } });
  await headings(["Files", "File outline"]);
  await page.$$eval(".outline-row", rows => rows[500].click());
  await wait(async () => (await tool("get_state")).cursor?.line === 10002, "outline navigation");
  const edit = await tool("edit_file", { file, edits: [{ oldText: "Section 500}", newText: "Updated 500}" }] });
  assert.deepEqual(edit.changedLines, [[10002, 10002]]);
  const title = t => page.waitForFunction(s => document.querySelectorAll(".outline-row")[500]?.textContent === s, {}, t);
  await title("Updated 500");
  await tool("undo", { file });
  await title("Section 500");
  await tool("undo", { file, redo: true });
  await title("Updated 500");
  await tool("undo", { file });
  await title("Section 500");
  results.treeLocaleNavUndo = true;
  await page.click('button[title^="Search project"]');
  const search = 'input[placeholder^="Search in all files"]';
  await page.waitForSelector(search);
  await page.type(search, "needle");
  const started = now();
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelectorAll(".search-hit").length === 2000);
  results.showHitsMs = now() - started;
  assert.equal(await page.$$eval(".search-hit mark", ms => ms.length === 2000 && ms.every(m => m.textContent === "needle")), true);
  await sleep(500);
}

async function operations(path, file) {
  const read = await measure("agentReadMs", 11, () => tool("read_file", {
    file, startLine: 19990, endLine: 19994, lineNumbers: true,
  }));
  assert.equal(read.totalLines, 20002);
  assert.equal(read._text.split("\n").length, 5);
  await measure("stateMs", 11, () => tool("get_state"));
  const hits = await measure("searchIpcMs", 5, () => ipc("search_project", {
    path, query: "needle", caseSensitive: true, wholeWord: false, regex: false,
  }));
  assert.equal(hits.length, 2000);
  assert.equal(hits[1999].to, ("Δx 🦀 ".repeat(50) + " needle ").length * 2000 - 1);
  const hit = await measure("searchAgentMs", 3, () => tool("search", { query: "needle", limit: 200 }));
  assert.equal(hit.total, 2000);
  assert.equal(hit.hits.length, 200);
  await measure("agentFilesMs", 7, () => tool("list_files"));
  await measure("agentLintMs", 3, () => tool("check_file", { file }));
  await measure("agentCountMs", 7, () => tool("word_count"));
  await measure("fileTreeIpcMs", 7, () => ipc("file_tree", { path }));
  await measure("smallReadIpcMs", 7, () => ipc("read_text", { path, file: "main.tex" }));
  await measure("largeReadIpcMs", 7, () => ipc("read_text", { path, file }));
  await measure("concurrentRead32Ms", 7, () => Promise.all(
    Array.from({ length: 32 }, (_, i) => ipc("read_text", { path, file: partName(i) }))));
  await measure("ipcEmptyMs", 7, () => ipc("get_settings"));
  const text = await measure("pdfTextMs", 3, () => tool("pdf_text", { fromPage: 1, toPage: 3 }));
  assert(text._text.includes("frequency"));
  const img = await measure("pdfRenderMs", 3, () => tool("pdf_page_image", { page: 1, width: 700 }));
  assert(img._image.data.startsWith("iVBOR"));
  const comp = await measure("compileMs", 3, () => tool("compile"));
  assert.equal(comp.status, "success");
  results.compilePasses = comp.passes;
}
