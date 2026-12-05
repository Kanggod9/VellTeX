import assert from "node:assert/strict";
import { after, afterEach, beforeEach, test } from "node:test";
import { readFileSync } from "node:fs";
import { emit, TauriEvent } from "@tauri-apps/api/event";
import { mockIPC, mockWindows, clearMocks } from "@tauri-apps/api/mocks";
import { createServer } from "vite";

// Run the application's TypeScript with its normal import resolution. Only the desktop IPC is mocked.
const server = await createServer({
  configFile: false,
  server: { middlewareMode: true, hmr: false, watch: null, ws: false },
  optimizeDeps: { noDiscovery: true, include: [] },
});
after(() => server.close());
globalThis.window = Object.assign(new EventTarget(), {
  crypto: globalThis.crypto, clearTimeout, setTimeout: (...args) => setTimeout(...args).unref(),
});
globalThis.document = { title: "" };
const load = (path) => server.ssrLoadModule(path);
const documents = await load("/src/docs.ts");
const { useStore } = await load("/src/store.ts");
const { parseBib, index, clearIndex, updateFileInIndex, rebuildIndex } = await load("/src/editor/projectIndex.ts");
const { extractLatexBlock, askAI } = await load("/src/aiClient.ts");
const { defaultSettings, withDefaults } = await load("/src/settings.ts");
const initial = useStore.getInitialState();
const file = "main.tex";
const project = { path: "A", meta: { name: "A", mainFile: file } };
const state = () => useStore.getState();
beforeEach(() => {
  useStore.setState({ ...initial, project, view: "editor", openFiles: [file], activeFile: file }, true);
});
afterEach(() => {
  for (const f of documents.docs.keys()) documents.closeDoc(f);
  clearIndex();
  clearMocks();
});

test("failed saves keep the tab and prevent closing or compiling its project", async () => {
  const calls = [];
  mockIPC((cmd) => {
    calls.push(cmd);
    if (cmd === "read_text") return "old";
    if (cmd === "write_text") throw Error("disk full");
    throw Error(`unexpected command ${cmd}`);
  });
  (await documents.loadDoc("A", file)).text = "my edit";
  await assert.rejects(state().closeFile(file), /disk full/);
  assert.deepEqual(state().openFiles, [file]);
  await assert.rejects(state().saveAll(), /disk full/);
  await assert.rejects(state().closeProject(), /disk full/);
  await state().runCompile();
  assert.equal(state().project.path, "A");
  assert.equal(documents.currentText(file), "my edit");
  assert.ok(state().toasts.some(t => t.text.includes("disk full")));
  assert.ok(!calls.includes("close_project") && !calls.includes("compile"));
});

test("reopening the active project preserves pending edits", async () => {
  mockIPC(cmd => {
    if (cmd === "read_text") return "old";
    throw Error(cmd);
  });
  (await documents.loadDoc("A", file)).text = "unsaved";
  await state().openProject("A");
  assert.equal(state().toasts.length, 0);
  assert.equal(documents.currentText(file), "unsaved");
});

test("a late external read cannot replace a newer edit, even after autosave", async () => {
  const read = Promise.withResolvers();
  let content = "old";
  mockIPC(cmd => cmd === "read_text" ? content : undefined);
  const doc = await documents.loadDoc("A", file);
  content = read.promise;
  const reload = documents.reloadDocFromDisk("A", file);
  doc.text = "typed";
  await documents.flushDoc("A", file);
  read.resolve("stale");
  await reload;
  assert.equal(documents.currentText(file), "typed");
});

test("switching projects saves edits made while the next project is opening", async () => {
  const opening = Promise.withResolvers(), info = Promise.withResolvers();
  const writes = [];
  mockIPC((cmd, args) => {
    if (cmd === "read_text") return "original";
    if (cmd === "open_project") { opening.resolve(); return info.promise; }
    if (cmd === "write_text") writes.push([args.path, args.content]);
    if (cmd === "cloud_status") return { conflicts: [] };
    if (cmd === "compile") return { status: "cancelled" };
  });
  const doc = await documents.loadDoc("A", file);
  const switching = state().openProject("B");
  await opening.promise;
  doc.text = "typed during switch";
  info.resolve({ ...project, path: "B" });
  await switching;
  assert.equal(state().project.path, "B");
  assert.deepEqual(writes, [["A", "typed during switch"]]);
});

test("an unsuccessful switch restores the current project's file watcher and keeps its tabs", async () => {
  let watched = "A";
  mockIPC((cmd, args) => {
    if (cmd === "close_project") watched = null;
    if (cmd === "open_project") {
      if (args.path === "missing") throw Error("folder not found");
      watched = args.path;
      return project;
    }
  });
  await state().openProject("missing");
  assert.equal(watched, "A");
  assert.deepEqual(state().openFiles, [file]);
  assert.ok(state().toasts.some(t => t.text.includes("folder not found")));
});

test("a closed document's queued write uses the captured document", async () => {
  const writes = [];
  const started = Promise.withResolvers();
  const gate = Promise.withResolvers();
  mockIPC((cmd, args) => {
    if (cmd === "read_text") return args.path;
    writes.push([args.path, args.content]);
    if (writes.length === 1) { started.resolve(); return gate.promise; }
  });
  const a = await documents.loadDoc("A", file);
  a.text = "first save";
  const first = documents.flushDoc("A", file);
  await started.promise;
  a.text = "edited A";
  const save = documents.flushDoc("A", file);
  documents.closeDoc(file);
  const doc = await documents.loadDoc("B", file);
  gate.resolve();
  await Promise.all([first, save]);
  assert.deepEqual(writes, [["A", "first save"], ["A", "edited A"]]);
  assert.equal(doc.savedText, "B");
});

test("a late file load cannot install its buffer over another project's", async () => {
  const read = Promise.withResolvers();
  mockIPC((cmd, args) => args.path === "A" ? read.promise : "B");
  const old = documents.loadDoc("A", file);
  documents.closeDoc(file);
  await documents.loadDoc("B", file);
  read.resolve("A");
  await old;
  assert.equal(documents.currentText(file), "B");
});

test("save all includes edits made during a write and a clean save preserves the compile revision", async () => {
  const started = Promise.withResolvers(), gate = Promise.withResolvers();
  const writes = [];
  mockIPC((cmd, args) => {
    if (cmd === "read_text") return "original";
    writes.push(args.content);
    if (writes.length === 1) { started.resolve(); return gate.promise; }
  });
  const doc = await documents.loadDoc("A", file);
  doc.text = "first edit";
  const save = state().saveAll();
  await started.promise;
  doc.text = "second edit";
  gate.resolve();
  await save;
  assert.deepEqual(writes, ["first edit", "second edit"]);
  const revision = state().dirtyTick;
  await state().saveAll();
  assert.equal(state().dirtyTick, revision);
});

test("a PDF read completing after Stop cannot publish its result", async () => {
  const started = Promise.withResolvers();
  const pdf = Promise.withResolvers();
  mockIPC(cmd => {
    if (cmd === "compile") return { status: "success", entries: [], pdf: "old.pdf" };
    if (cmd === "read_pdf") { started.resolve(); return pdf.promise; }
    if (cmd === "cancel_compile") return true;
    throw Error(cmd);
  });
  const compile = state().runCompile();
  await started.promise;
  await state().stopCompile();
  pdf.resolve(new ArrayBuffer(1));
  await compile;
  assert.equal(state().compile.pdfPath, null);
});

test("an automatic compile cannot replace an explicit compile while it saves", async () => {
  const saving = Promise.withResolvers(), saved = Promise.withResolvers();
  const modes = [];
  mockIPC((cmd, args) => {
    if (cmd === "read_text") return "original";
    if (cmd === "write_text") { saving.resolve(); return saved.promise; }
    if (cmd === "compile") {
      modes.push(args.options.clean);
      return { status: "failure", entries: [], rawLog: "undefined macro" };
    }
    throw Error(cmd);
  });
  (await documents.loadDoc("A", file)).text = "edited";
  const explicit = state().runCompile({ clean: true });
  await saving.promise;
  const automatic = state().runCompile({ auto: true });
  saved.resolve();
  const [result] = await Promise.all([explicit, automatic]);
  assert.equal(result?.rawLog, "undefined macro");
  assert.equal(modes[0], true);
});

test("a preview read error preserves the TeX diagnostics and log", async () => {
  const failure = { status: "error", entries: [{ level: "error", line: 1 }], rawLog: "undefined macro", pdf: "partial.pdf" };
  mockIPC(cmd => {
    if (cmd === "compile") return failure;
    if (cmd === "read_pdf") throw Error("PDF unavailable");
    throw Error(cmd);
  });
  assert.deepEqual(await state().runCompile(), failure);
  assert.deepEqual(state().compile.result, failure);
  assert.equal(state().compile.pdfPath, null);
  assert.ok(state().toasts.some(t => t.text.includes("PDF unavailable")));
});

test("project indexing keeps bibliography fields inside their entry", () => {
  const long = "x".repeat(3200);
  const [first, second] = parseBib("refs.bib", `@book{a,title={First}}\n@article(b,abstract={${long}},author="Ada",year={2025})`);
  assert.equal(first.author, "");
  assert.equal(second.author, "Ada");
  assert.equal(second.year, "2025");
});

test("macro indexing ignores comments and counts every parameter", () => {
  updateFileInIndex(file, "% \\def\\hidden{no}\n\\def\\pair#1#2{#1+#2}");
  assert.deepEqual(index.macros.map(m => [m.name, m.args]), [["pair", 2]]);
});

test("clearing the project index invalidates pending reads including their fallback cache", async () => {
  const read = Promise.withResolvers();
  mockIPC((cmd, args) => { if (args.path === "A") return read.promise; throw Error("offline"); });
  const tree = { children: [{ isDir: false, path: file }] };
  const old = rebuildIndex("A", tree);
  clearIndex();
  read.resolve("\\label{private-to-A}");
  await old;
  await rebuildIndex("B", tree);
  assert.deepEqual(index.labels, []);
});

test("coaching extracts the LaTeX fence after another language and handles CRLF", () => {
  const fence = "```";
  assert.equal(extractLatexBlock([fence+"json", "{}", fence, "Explanation", fence+"latex", "x", fence].join("\r\n")), "x");
  assert.equal(extractLatexBlock(fence+"python\npass\n"+fence), null);
});

test("stopping while the AI listener is starting avoids sending a chat request", async () => {
  const listener = Promise.withResolvers();
  const calls = [];
  mockIPC(cmd => {
    calls.push(cmd);
    if (cmd === "plugin:event|listen") return listener.promise;
    if (cmd === "ai_chat") return { text: "unexpected" };
  });
  const signal = {};
  const answer = askAI("help", [], () => {}, signal);
  signal.cancel?.();
  listener.resolve(1);
  const done = await answer;
  assert.equal(done.stopReason, "cancelled");
  assert.ok(!calls.includes("ai_chat"));
});

test("malformed stored preferences fall back while valid legacy settings survive", () => {
  const stored = withDefaults({ editor: { wrap: false, fontSize: "bad" }, lint: { userWords: "broken" }, recentProjects: 3 });
  assert.equal(stored.editor.wrap, false);
  assert.equal(stored.editor.fontSize, defaultSettings.editor.fontSize);
  assert.deepEqual(stored.lint.userWords, []);
  assert.deepEqual(stored.recentProjects ?? [], []);
});

test("AI coaching receives only its own stream and disposes the listener", async () => {
  const chunks = [];
  const signal = {};
  let requestId;
  mockIPC(async (cmd, args) => {
    assert.equal(cmd, "ai_chat");
    requestId = args.requestId;
    await emit("ai-delta", { requestId: "unrelated", text: "wrong" });
    await emit("ai-delta", { requestId, text: "hello" });
    return { requestId, text: "hello", stopReason: "end_turn" };
  }, { shouldMockEvents: true });
  assert.equal((await askAI("help", [], text => chunks.push(text), signal)).text, "hello");
  await emit("ai-delta", { requestId, text: "late" });
  assert.deepEqual(chunks, ["hello"]);
  assert.equal(signal.cancel, undefined);
});

test("every frontend IPC wrapper calls a registered desktop command", async () => {
  const rust = readFileSync(new URL("../src-tauri/src/main.rs", import.meta.url), "utf8");
  const registry = /generate_handler!\[([\s\S]*?)\]/.exec(rust)[1];
  const names = new Set(registry.split(",").map(s => s.trim().split("::").at(-1)));
  const { api, setupApi } = await load("/src/api.ts");
  const called = [];
  mockIPC(cmd => { called.push(cmd); assert.ok(names.has(cmd), cmd); });
  const methods = [...Object.values(api), ...Object.values(setupApi)];
  for (const fn of methods) await fn();
  assert.equal(called.length, methods.length);
});

test("the native close request keeps an unsaved draft open and succeeds on retry", async () => {
  const calls = [];
  let diskFull = true;
  mockWindows("main");
  mockIPC((cmd, args) => {
    if (cmd === "get_settings") return {};
    if (cmd === "read_text") return "old";
    if (cmd === "write_text") {
      calls.push(["write", args.content]);
      if (diskFull) throw Error("disk full");
    }
    if (cmd === "plugin:window|destroy") calls.push(["close", args.label]);
  }, { shouldMockEvents: true });
  await state().init();
  const doc = await documents.loadDoc("A", file);
  doc.text = "draft";
  async function requestClose() {
    await emit(TauriEvent.WINDOW_CLOSE_REQUESTED);
    // The Tauri mock delivers the event synchronously and its async handler finishes separately.
    await new Promise(resolve => setImmediate(resolve));
  }
  await requestClose();
  assert.deepEqual(calls, [["write", "draft"]]);
  assert.ok(documents.isDirty(file));
  diskFull = false;
  await requestClose();
  assert.deepEqual(calls, [["write", "draft"], ["write", "draft"], ["close", "main"]]);
  assert.equal(doc.savedText, "draft");
});
