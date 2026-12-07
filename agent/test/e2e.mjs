// End-to-end test of the agent interface: speaks MCP over stdio to `<velltex> mcp` and runs a full
// editing session on a temporary project in the running VellTeX (it starts VellTeX if needed).
//
//   node agent/test/e2e.mjs <path-to-velltex-executable> [--keep] [--no-tex]
//
// Set VELLTEX_AGENT_DIR to the same folder for the app and this test to keep it away from your own
// VellTeX window. The compile and PDF steps need a TeX distribution with amsmath (--no-tex skips
// them). Exits 1 if any check fails.
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync, existsSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import readline from "node:readline";

const exe = process.argv[2];
const keep = process.argv.includes("--keep");
const withTex = !process.argv.includes("--no-tex");
if (!exe) {
  console.error("usage: node agent/test/e2e.mjs <velltex executable> [--keep] [--no-tex]");
  process.exit(2);
}

const child = spawn(exe, ["mcp"], { stdio: ["pipe", "pipe", "inherit"], env: process.env, windowsHide: true });
const rl = readline.createInterface({ input: child.stdout });
const waiting = new Map();
let nextId = 1;
let transportError;
function disconnect(error) {
  transportError = error;
  for (const request of waiting.values()) request.reject(error);
  waiting.clear();
}
child.on("error", disconnect);
child.on("close", (code, signal) => disconnect(new Error(`MCP exited (${signal ?? code})`)));
child.stdin.on("error", disconnect);
rl.on("line", (line) => {
  if (!line.trim()) return;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch (error) {
    disconnect(new Error(`Invalid JSON from MCP server: ${error.message}`));
    return;
  }
  const w = waiting.get(msg.id);
  if (w) {
    waiting.delete(msg.id);
    w.resolve(msg);
  }
});
function rpc(method, params) {
  const id = nextId++;
  if (transportError) return Promise.reject(transportError);
  return new Promise((resolve, reject) => {
    const t = setTimeout(() => {
      waiting.delete(id);
      reject(new Error(`${method} timed out`));
    }, 960_000);
    waiting.set(id, {
      resolve(msg) { clearTimeout(t); resolve(msg); },
      reject(error) { clearTimeout(t); reject(error); },
    });
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
  });
}

let failures = 0;
function check(cond, what, extra) {
  if (cond) console.log(`  ok   ${what}`);
  else {
    failures++;
    console.log(`  FAIL ${what}${extra !== undefined ? `\n       ${typeof extra === "string" ? extra : JSON.stringify(extra).slice(0, 800)}` : ""}`);
  }
}

/** Call a tool; returns { json, text, image, isError }. */
async function tool(name, args = {}) {
  const r = await rpc("tools/call", { name, arguments: args });
  if (r.error) return { isError: true, text: r.error.message };
  const c = r.result.content;
  const texts = c.filter((x) => x.type === "text").map((x) => x.text);
  let json = null;
  try {
    json = JSON.parse(texts[0]);
  } catch {}
  return { json, text: texts.join("\n"), raw: texts[texts.length - 1] ?? "", image: c.find((x) => x.type === "image"), isError: !!r.result.isError };
}

const t0 = Date.now();
try {
  console.log("protocol");
  const init = await rpc("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "e2e", version: "1" } });
  check(init.result?.protocolVersion === "2025-06-18", "initialize negotiates the client's version", init);
  check(init.result?.serverInfo?.name === "velltex", "server info");
  child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
  const list = await rpc("tools/list", {});
  const names = list.result.tools.map((t) => t.name);
  check(names.length >= 30 && names.includes("compile") && names.includes("pdf_page_image"), `tools/list (${names.length} tools)`);
  check((await rpc("ping", {})).result !== undefined, "ping");
  check((await rpc("nope/nothing", {})).error?.code === -32601, "unknown method → -32601");

  console.log("project");
  const st0 = await tool("get_state");
  check(!st0.isError && st0.json?.app, "get_state (starts or finds VellTeX)", st0.text);
  const base = mkdtempSync(join(tmpdir(), "vt-agent-e2e-"));
  let createdPath = null;
  let savedTemplateDir = null;
  try {
  const name = `agent-e2e-${Date.now()}`;
  const created = await tool("create_project", { name, template: "article", location: base });
  check(!created.isError && created.json?.opened === name, "create_project opens it", created.text);
  createdPath = created.json?.path ?? null;
  const st = await tool("get_state");
  check(st.json?.project?.name === name && st.json?.activeFile === "main.tex", "state shows the project and main.tex", st.json);

  console.log("files");
  const bad = await tool("read_file", { file: "../outside.tex" });
  check(bad.isError, "paths outside the project are refused");
  const missingArg = await tool("read_file", {});
  check(missingArg.isError && /file/.test(missingArg.text), "missing required argument is reported", missingArg.text);
  const body = [
    "\\documentclass{article}",
    "\\usepackage{amsmath}",
    "\\begin{document}",
    "\\section{Intro}\\label{sec:intro}",
    "This is a short test document with a equation.",
    "\\begin{equation} E = mc^2 \\label{eq:e} \\end{equation}",
    "See Section~\\ref{sec:intro} and Eq.~\\eqref{eq:e}.",
    "", // part.tex starts its own paragraph, so SyncTeX maps its line back to part.tex
    "\\input{part}",
    "\\end{document}",
    "",
  ].join("\n");
  const w = await tool("write_file", { file: "main.tex", content: body });
  check(!w.isError, "write_file main.tex (open in the editor)", w.text);
  const w2 = await tool("write_file", { file: "part.tex", content: "Second part with \\undefinedmacro here.\n" });
  check(!w2.isError && w2.json?.created, "write_file creates part.tex", w2.text);
  const r = await tool("read_file", { file: "main.tex", startLine: 4, endLine: 5, lineNumbers: true });
  check(r.text.includes("4\t\\section{Intro}") && r.json?.totalLines === 11, "read_file range with line numbers", r.text);
  // Long reads come back in parts: at most 2000 lines or 100000 characters per call.
  const long = Array.from({ length: 2500 }, (_, i) => `% line ${i + 1}`).join("\n") + "\n";
  check(!(await tool("write_file", { file: "long.tex", content: long })).isError, "write_file long.tex (2500 lines)");
  const p1 = await tool("read_file", { file: "long.tex" });
  check(
    p1.json?.truncated === true && p1.json?.endLine === 2000 && p1.json?.nextStartLine === 2001 && p1.raw.split("\n").length === 2000,
    "read_file stops at 2000 lines and says where to continue",
    p1.json,
  );
  const p2 = await tool("read_file", { file: "long.tex", startLine: p1.json?.nextStartLine });
  check(!p2.json?.truncated && p2.raw.startsWith("% line 2001") && p2.raw.includes("% line 2500"), "read_file continues from nextStartLine", p2.json);
  await tool("write_file", { file: "wide.tex", content: Array.from({ length: 300 }, () => "x".repeat(999)).join("\n") });
  const p3 = await tool("read_file", { file: "wide.tex" });
  check(p3.json?.truncated === true && p3.json?.endLine === 100 && p3.raw.length <= 100_000, "read_file stops at 100000 characters", p3.json);
  const small = await tool("read_file", { file: "part.tex" });
  check(small.json && small.json.truncated === undefined && small.json.note === undefined, "short reads carry no truncation fields", small.json);
  const amb = await tool("edit_file", { file: "main.tex", edits: [{ oldText: "e", newText: "E" }] });
  check(amb.isError && /occurs/.test(amb.text), "edit_file refuses ambiguous oldText", amb.text);
  const e = await tool("edit_file", { file: "main.tex", edits: [{ oldText: "with a equation", newText: "with an equation" }] });
  check(!e.isError && e.json?.changedLines?.[0]?.[0] === 5, "edit_file reports the changed line", e.text);
  const files = await tool("list_files", { pattern: ".tex" });
  check(files.json?.files?.some((f) => f.path === "part.tex"), "list_files", files.json);
  const s = await tool("search", { query: "undefinedmacro" });
  check(s.json?.hits?.[0]?.file === "part.tex" && s.json.hits[0].line === 1, "search", s.json);

  if (withTex) {
  console.log("compile");
  const c1 = await tool("compile", {});
  check(!c1.isError && c1.json?.errors >= 1, `compile reports the error (${c1.json?.status}, ${c1.json?.durationMs} ms)`, c1.text);
  const err = c1.json?.entries?.find((x) => x.level === "error");
  check(err?.file === "part.tex" && err?.line === 1 && /Undefined control sequence/i.test(err.message), "error has file:line and message", err);
  check(!!err?.hint, "error has a suggested fix", err);
  const d = await tool("get_diagnostics", { levels: ["error"] });
  check(d.json?.entries?.[0]?.context?.includes("undefinedmacro"), "get_diagnostics has TeX context", d.json);
  const lg = await tool("get_log", { grep: "undefined control" });
  check(/Undefined control sequence/i.test(lg.text), "get_log grep", lg.text.slice(0, 300));
  await tool("edit_file", { file: "part.tex", edits: [{ oldText: "\\undefinedmacro", newText: "\\emph{emphasis}" }] });
  const c2 = await tool("compile", {});
  check(c2.json?.status === "success" && c2.json?.errors === 0 && c2.json?.pdf, `recompile succeeds (${c2.json?.durationMs} ms)`, c2.text);

  console.log("pdf");
  const info = await tool("pdf_info");
  check(info.json?.pages >= 1, "pdf_info", info.json);
  const img = await tool("pdf_page_image", { page: 1, width: 600 });
  const png = img.image && Buffer.from(img.image.data, "base64");
  check(png && png.subarray(1, 4).toString() === "PNG" && img.image.mimeType === "image/png", `pdf_page_image returns a PNG (${png?.length} bytes)`);
  if (keep && png) writeFileSync(join(base, "page1.png"), png);
  const txt = await tool("pdf_text", { fromPage: 1 });
  check(/Intro/.test(txt.text) && /emphasis/.test(txt.text) && !/\?\?/.test(txt.text), "pdf_text shows resolved references", txt.text.slice(0, 400));
  const sy = await tool("sync_to_pdf", { file: "part.tex", line: 1 });
  check(sy.json?.page === 1 && sy.json?.rects?.length >= 1, "sync_to_pdf", sy.json);
  if (sy.json?.rects?.[0]) {
    const rc = sy.json.rects[0];
    const back = await tool("sync_to_source", { page: rc.page, x: rc.x + 2, y: rc.y + rc.h / 2 });
    check(back.json?.file === "part.tex" && back.json?.line === 1, "sync_to_source round trip", back.json);
    const crop = await tool("pdf_page_image", { page: rc.page, width: 400, region: { x: rc.x, y: rc.y - 4, w: Math.max(rc.w, 100), h: rc.h + 8 } });
    check(!!crop.image, "pdf_page_image region crop");
  }
  } else console.log("compile, pdf: skipped (--no-tex)");

  console.log("checks, history, editor, refs");
  await tool("write_file", { file: "spell.tex", content: "This sentense has a speling mistake and and a repeated word.\n" });
  const chk = await tool("check_file", { file: "spell.tex" });
  check(chk.json?.findings?.some((f) => f.kind === "spelling" && f.text === "sentense"), "check_file finds spelling", chk.json);
  const wc = await tool("word_count");
  check(wc.json?.words > 5, "word_count", wc.json);
  const cp = await tool("history_checkpoint", { label: "e2e checkpoint" });
  check(!cp.isError, "history_checkpoint", cp.text);
  const hl = await tool("history_list", { file: "main.tex" });
  check(hl.json?.versions?.length >= 1, "history_list", hl.json);
  if (hl.json?.versions?.[0]) {
    const hv = await tool("history_read", { hash: hl.json.versions[0].hash });
    check(hv.text.includes("\\documentclass"), "history_read");
  }
  const op = await tool("open_file", { file: "main.tex", line: 5 });
  check(!op.isError, "open_file", op.text);
  const sel = await tool("select_text", { file: "main.tex", startLine: 5 });
  check(sel.json?.text?.startsWith("This is a short test"), "select_text", sel.json);
  const st2 = await tool("get_state");
  check(st2.json?.cursor?.selection?.text?.startsWith("This is a short test"), "get_state reports the selection", st2.json?.cursor);
  const ins = await tool("insert_text", { text: "This line was rewritten by the agent." });
  check(!ins.isError, "insert_text replaces the selection", ins.text);
  const after = await tool("read_file", { file: "main.tex", startLine: 5, endLine: 5 });
  check(after.raw.trim() === "This line was rewritten by the agent.", "editor change is saved", after.raw);
  const un = await tool("undo", { file: "main.tex" });
  const afterUndo = await tool("read_file", { file: "main.tex", startLine: 5, endLine: 5 });
  check(un.json?.undone === 1 && afterUndo.raw.startsWith("This is a short test"), "undo", { un: un.json, line: afterUndo.raw });
  const re = await tool("undo", { file: "main.tex", redo: true });
  const afterRedo = await tool("read_file", { file: "main.tex", startLine: 5, endLine: 5 });
  check(re.json?.redone === 1 && afterRedo.raw.trim() === "This line was rewritten by the agent.", "redo", { re: re.json, line: afterRedo.raw });
  const ps = await tool("project_settings", { addWords: ["Speling"], name: "Agent e2e renamed" });
  check(ps.json?.dictionary?.includes("Speling") && ps.json?.name === "Agent e2e renamed", "project_settings addWords and name", ps.json);
  const tpl = await tool("save_as_template", { name: `e2e-tpl-${Date.now()}`, category: "E2E", description: "Temporary template" });
  check(!tpl.isError && !!tpl.json?.template, "save_as_template", tpl.text);
  savedTemplateDir = tpl.json?.folder ?? null;
  const sf = await tool("show_folder", { folder: "no-such-folder" });
  check(sf.isError, "show_folder refuses a missing folder", sf.text);
  const su = await tool("setup_tex", {});
  check(!su.isError && typeof su.json?.tex?.found === "boolean" && su.json?.texliveInstall?.running === false, "setup_tex status", su.text);
  const dup = await tool("manage_project", { action: "duplicate", project: st.json?.project?.path, name: "Agent e2e copy" });
  check(dup.json?.name === "Agent e2e copy" && existsSync(dup.json?.path ?? ""), "manage_project duplicate", dup.text);
  const tr = await tool("manage_project", { action: "trash", project: st.json?.project?.path });
  check(tr.isError && /close_project/.test(tr.text), "manage_project refuses to trash the open project", tr.text);
  if (dup.json?.path) {
    const fg = await tool("manage_project", { action: "forget", project: dup.json.path });
    check(fg.json?.forgotten === "Agent e2e copy", "manage_project forget", fg.text);
    rmSync(dup.json.path, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
  }
  const sh = await tool("show", { message: "Agent end-to-end test running", rightView: "pdf" });
  check(!sh.isError, "show notification");
  const us = await tool("update_settings", { patch: { agent: { enabled: false } } });
  check(us.isError, "agent settings cannot be changed by an agent");
  if (withTex) {
    const out = join(base, "exports", "new folder", "out.pdf");
    const ex = await tool("export", { format: "pdf", dest: out });
    check(!ex.isError && existsSync(out), "export pdf into a folder that did not exist", ex.text);
    const again = await tool("export", { format: "pdf", dest: out });
    check(again.isError && /overwrite/.test(again.text), "export refuses to replace a file", again.text);
    const replaced = await tool("export", { format: "pdf", dest: out, overwrite: true });
    check(!replaced.isError, "export replaces it with overwrite", replaced.text);
  }

  console.log("cleanup");
  const cl = await tool("close_project");
  check(cl.json?.closed === true, "close_project");
  } finally {
    if (!keep) {
      await tool("close_project").catch(() => {});
      if (createdPath) await tool("manage_project", { action: "forget", project: createdPath }).catch(() => {});
      if (savedTemplateDir) {
        try { rmSync(savedTemplateDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 }); } catch {}
      }
      try {
        rmSync(base, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
      } catch (e) {
        console.log(`  note: could not remove ${base} (${e.code}); delete it later`);
      }
    } else console.log(`  kept ${base}`);
  }
} catch (e) {
  failures++;
  console.error("  FAIL", e);
} finally {
  child.stdin.end();
  child.kill();
}
console.log(failures ? `\n${failures} failure(s)` : `\nall passed in ${((Date.now() - t0) / 1000).toFixed(1)} s`);
process.exit(failures ? 1 : 0);
