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
globalThis.document = { title: "", documentElement: { style: {} } };
const load = (path) => server.ssrLoadModule(path);
const documents = await load("/src/docs.ts");
const { useStore } = await load("/src/store.ts");
const { parseBib, index, clearIndex, updateFileInIndex, rebuildIndex, reindexFromDisk } = await load("/src/editor/projectIndex.ts");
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

test("include lists reuse unedited text, keep order and ignore commented commands", async () => {
  const { extractIncludes } = await load("/src/editor/latex.ts");
  const { Text } = await load("@codemirror/state");
  let reads = 0;
  const leaf = text => ({ children: null, toString() { reads++; return text; } });
  const left = leaf("\\include {one} \\include{two}\r\n% \\include{ignored}");
  const right = leaf("\\include{one}\\% \\include{three}\n\\\\% \\include{ignored}");
  const branch = (...children) => ({ children, toString() { throw Error("flattened a branch"); } });
  const original = branch(left, right);
  assert.deepEqual(extractIncludes(original), ["one", "two", "three"]);
  assert.deepEqual(extractIncludes(branch(leaf("\\include {two}"), right)), ["two", "one", "three"]);
  assert.deepEqual(extractIncludes(original), ["one", "two", "three"]);
  assert.equal(reads, 3);

  const lines = Array(3000).fill("prose");
  lines[15] = "\\include{top}";
  lines[2300] = "\\include{bottom}";
  const doc = Text.of(lines);
  const edited = doc.replace(doc.line(16).from, doc.line(16).to, Text.of(["% removed", "\\include{new}"]));
  assert.deepEqual(extractIncludes(doc), ["top", "bottom"]);
  assert.deepEqual(extractIncludes(edited), ["new", "bottom"]);
  assert.deepEqual(extractIncludes(edited), extractIncludes(edited.toString()));
});

test("folds preserve boundaries, comments and nested environments without a lookup for every line", async () => {
  const { latex } = await load("/src/editor/latex.ts");
  const { EditorState, Text } = await import("@codemirror/state");
  const { foldService } = await import("@codemirror/language");
  const fold = EditorState.create({ extensions: latex(false) }).facet(foldService)[0];
  function range(lines) {
    const doc = Text.of(lines);
    let calls = 0;
    const counted = Object.create(doc);
    counted.line = n => { calls++; return doc.line(n); };
    const result = fold({ doc: counted }, 0, doc.line(1).to);
    assert.ok(calls <= 3);
    return result?.to ?? null;
  }
  const start = "\\begin{x}", end = "\\end{x}";
  const inside = [start, "% \\end{x}", start, end, "body"];
  assert.equal(range([...inside, "  " + end]), inside.join("\n").length + 3);
  assert.equal(range([start, ...Array(4999).fill("a"), end]), start.length + 9999);
  assert.equal(range([start, ...Array(5000).fill("a"), end]), null);
  assert.equal(range(["\\section{A}", "text", " % note", " ", "", "\\section{B}"]), "\\section{A}\ntext\n % note".length);
  assert.equal(range(["\\section{A}"]), null);
});

test("dirty checks serialize each immutable snapshot at most once and follow saved text across undo", async () => {
  const { EditorState } = await load("@codemirror/state");
  const text = "🧭\n" + "a\n".repeat(5000);
  const writes = [];
  let finish;
  mockIPC((cmd, args) => {
    if (cmd === "read_text") return text;
    if (cmd === "write_text") {
      writes.push(args.content);
      return new Promise((resolve) => { finish = resolve; });
    }
    throw Error(cmd);
  });
  const d = await documents.loadDoc(project.path, file);
  const initial = EditorState.create({ doc: text });
  let copies = 0;
  const count = (state) => {
    const render = state.doc.toString.bind(state.doc);
    state.doc.toString = () => { copies++; return render(); };
    return state;
  };
  d.state = count(initial);
  for (let i = 0; i < 10; i++) {
    assert.equal(documents.isDirty(file), false);
    assert.equal(documents.currentText(file), text);
  }
  assert.equal(copies, 1);
  d.state = count(initial.update({ changes: { from: 3, insert: "a" } }).state);
  assert.equal(documents.isDirty(file), true);
  assert.equal(copies, 1, "different lengths require no string copy");
  d.state = count(initial.update({ changes: { from: 3, to: 4, insert: "b" } }).state);
  assert.equal(documents.isDirty(file), true);
  assert.equal(copies, 2);
  const saving = documents.flushDoc(project.path, file);
  await new Promise(setImmediate);
  d.state = initial;
  assert.equal(documents.isDirty(file), false);
  finish();
  await saving;
  assert.equal(copies, 2);
  assert.equal(d.savedText, text.replace("a", "b"));
  assert.deepEqual(writes, [d.savedText]);
  assert.equal(documents.isDirty(file), true);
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

test("index reuse preserves tree order, version events, re-reads and the newest open text", async () => {
  let reads = 0, events = 0;
  const bump = () => events++;
  window.addEventListener("vt-index-updated", bump);
  const content = { "a.tex": "\\label{a}", "b.tex": "\\label{b}", "r.bib": "@book{r, year={2026}}" };
  mockIPC((cmd, args) => {
    assert.equal(cmd, "read_text");
    reads++;
    return content[args.file];
  });
  const tree = (...paths) => ({ children: paths.map((path) => ({ path, isDir: false })) });
  const version = index.version;
  try {
    await rebuildIndex(project.path, tree("a.tex", "b.tex", "r.bib"));
    const [a, b] = index.labels;
    const [r] = index.bib;
    updateFileInIndex("a.tex", content["a.tex"]);
    await rebuildIndex(project.path, tree("b.tex", "r.bib", "a.tex"));
    assert.equal(index.labels[0], b);
    assert.equal(index.labels[1], a);
    assert.equal(index.bib[0], r);
    assert.equal(reads, 6);
    assert.equal(index.version, version + 3);
    assert.equal(events, 3);
    const d = await documents.loadDoc(project.path, "a.tex");
    content["r.bib"] = "@book{s, date={2025-01}}";
    const pending = rebuildIndex(project.path, tree("a.tex", "r.bib"));
    d.text = "\\label{c} % \\label{ignore}";
    await pending;
    assert.deepEqual(index.labels.map((l) => l.label), ["c"]);
    assert.deepEqual(index.bib.map((r) => [r.key, r.year]), [["s", "2025"]]);
    assert.equal(events, 4);
  } finally {
    window.removeEventListener("vt-index-updated", bump);
  }
});

test("an index rebuild forgets deleted paths but keeps unreadable files still in the tree", async () => {
  const source = "removed.tex", bibliography = "removed.bib", kept = "kept.tex", other = "other.bib";
  const tree = (...paths) => ({ children: paths.map((path) => ({ path, isDir: false })) });
  const full = tree(source, kept, bibliography, other);
  const disk = new Map([
    [source, "\\label{old}\\def\\former{old}"],
    [bibliography, "@book{obsolete, year={2024}}"],
    [kept, "\\label{kept}"],
    [other, "@book{current, year={2026}}"],
  ]);
  mockIPC((cmd, args) => {
    if (cmd === "read_index_files") return args.files.map((name) => disk.get(name) ?? null);
    if (!disk.has(args.file)) throw Error("unreadable");
    return disk.get(args.file);
  });
  await rebuildIndex(project.path, full);
  assert.deepEqual(index.labels.map((item) => item.label), ["old", "kept"]);
  assert.equal(index.macros[0].name, "former");
  assert.deepEqual(index.bib.map((item) => item.key), ["obsolete", "current"]);
  disk.clear();
  await rebuildIndex(project.path, tree(kept, other));
  // Different files can be created under the deleted names. A failed read
  // must not resurrect the removed labels, commands or citations.
  for (const entries of [full, tree(source, bibliography, kept)]) {
    await rebuildIndex(project.path, entries);
    assert.deepEqual(index.labels.map((item) => item.label), ["kept"]);
    assert.deepEqual(index.macros, []);
    assert.deepEqual(index.bib.map((item) => item.key), entries === full ? ["current"] : []);
  }
  disk.set(source, "\\label{new}");
  disk.set(bibliography, "@article{replacement, year={2026}}");
  await rebuildIndex(project.path, full);
  assert.deepEqual(index.labels.map((item) => item.label), ["new", "kept"]);
  assert.deepEqual(index.bib.map((item) => item.key), ["replacement"]);
});

test("a superseded tree rebuild cannot discard pending fallback data", async () => {
  const other = "stall.tex";
  const slow = Promise.withResolvers();
  const tree = (...paths) => ({ children: paths.map((path) => ({ path, isDir: false })) });
  updateFileInIndex(file, "\\label{retained}");
  mockIPC((cmd, args) => {
    if (args.file === other) return slow.promise;
    throw Error("temporary read failure");
  });
  const pending = rebuildIndex(project.path, tree(other));
  await rebuildIndex(project.path, tree(file));
  slow.resolve("\\label{late}");
  await pending;
  assert.deepEqual(index.labels.map((item) => item.label), ["retained"]);
  assert.deepEqual(index.files, [file]);
});

test("duplicate normalized paths reuse the new parse during an index rebuild", async () => {
  const tex = "a/b.tex", bib = "a/r.bib";
  updateFileInIndex(tex, "\\label{old}");
  updateFileInIndex(bib, "@book{old, title={Old}}");
  const paths = [tex, tex, bib, bib];
  const tree = { children: paths.map((path) => ({ path, isDir: false })) };
  mockIPC((cmd, args) => {
    assert.equal(cmd, "read_index_files");
    assert.deepEqual(args.files, paths);
    return args.files.map((path) => path === tex ? "\\label{new}" : "@book{new, title={New}}");
  });
  for (let pass = 0; pass < 2; pass++) {
    await rebuildIndex(project.path, tree);
    assert.deepEqual(index.files, paths);
    assert.deepEqual(index.labels.map((item) => item.label), ["new"]);
    assert.deepEqual(index.bib.map((item) => item.key), ["new"]);
  }
});

test("large index rebuilds use bounded batches, exclude open files and publish once in tree order", async () => {
  const names = Array.from({ length: 513 }, (_, n) => `part-${n}.tex`);
  const tree = { children: names.map((path) => ({ path, isDir: false })) };
  const label = (file) => `\\label{${file}}`;
  let batches = 0, active = 0, peak = 0;
  const requested = [];
  mockIPC(async (cmd, args) => {
    if (cmd === "read_text") return label(args.file);
    assert.equal(cmd, "read_index_files");
    assert.equal(args.path, project.path);
    batches++;
    peak = Math.max(peak, ++active);
    requested.push(...args.files);
    assert.ok(args.files.length <= 32);
    await new Promise(setImmediate);
    active--;
    return args.files.map(label);
  });
  const open = await documents.loadDoc(project.path, names[11]);
  open.text = label("unsaved");
  const version = index.version;
  await rebuildIndex(project.path, tree);
  assert.equal(index.version, version + 1);
  assert.equal(batches, 16);
  assert.ok(peak <= 8);
  assert.deepEqual(requested, names.filter((f) => f !== names[11]));
  assert.deepEqual(index.labels.map((l) => l.label), names.map((f, i) => i === 11 ? "unsaved" : f));
});

test("index batches preserve cached failures and handle short replies and unavailable transport", async () => {
  const names = ["a.tex", "b.tex", "c.tex", "d.sty", "e.cls", "f.ltx", "g.bib"];
  const tree = { children: names.map((path) => ({ path, isDir: false })) };
  const singles = [];
  updateFileInIndex("a.tex", "\\label{cached}");
  mockIPC((cmd, args) => {
    if (cmd === "read_index_files") {
      if (args.files[0] === "a.tex") return [null, "", "\\label{third}"];
      throw Error("transport unavailable");
    }
    assert.equal(cmd, "read_text");
    singles.push(args.file);
    return args.file === "g.bib" ? "@book{g, year={2001}}" : `\\label{${args.file}}`;
  });
  await rebuildIndex(project.path, tree);
  assert.deepEqual(singles, names.slice(3));
  assert.deepEqual(index.labels.map((l) => l.label), ["cached", "third", "d.sty", "e.cls", "f.ltx"]);
  assert.deepEqual(index.bib.map((b) => b.key), ["g"]);
});

test("a cancelled index rebuild never starts another batch or publishes a late response", async () => {
  const children = Array.from({ length: 600 }, (_, n) => ({ path: `${n}.tex`, isDir: false }));
  let finish;
  const gate = new Promise((resolve) => { finish = resolve; });
  let reads = 0;
  mockIPC(async (_, args) => {
    reads++;
    await gate;
    return args.files.map(() => "\\label{late}");
  });
  const pending = rebuildIndex(project.path, { children });
  const started = reads;
  assert.ok(started > 0 && started <= 8);
  clearIndex();
  const version = index.version;
  finish();
  await pending;
  assert.equal(reads, started);
  assert.equal(index.version, version);
  assert.deepEqual(index.labels, []);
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

test("a large file can publish more labels than the JavaScript argument limit", () => {
  const count = 150_000;
  updateFileInIndex(file, "\\label{repeated}\n".repeat(count - 1) + "\\label{end}");
  assert.equal(index.labels.length, count);
  assert.equal(index.labels.at(-1).label, "end");
  assert.equal(index.labels.at(-1).line, count);
});

test("a pending index rebuild keeps single-file updates received after its disk snapshot", async () => {
  const read = Promise.withResolvers();
  const paths = [file, "b.tex", "c.tex", "source.bib"];
  mockIPC(() => read.promise);
  const pending = rebuildIndex("A", { children: paths.map((path) => ({ path, isDir: false })) });
  updateFileInIndex(file, "\\label{edited}");
  updateFileInIndex("source.bib", "@book{edited, year={2026}}");
  read.resolve(["\\label{stale}", "\\label{b}", "", "@book{old, year={2024}}"]);
  await pending;
  assert.deepEqual(index.labels.map((l) => l.label), ["edited", "b"]);
  assert.deepEqual(index.bib.map((b) => b.key), ["edited"]);
});

test("a late disk index response respects newer reads and newly opened documents", async () => {
  const first = Promise.withResolvers(), second = Promise.withResolvers(), third = Promise.withResolvers();
  const reads = [first, second, third];
  mockIPC(() => reads.shift()?.promise ?? "\\label{opened}");
  const start = async () => {
    reindexFromDisk("A", [file], 0);
    await new Promise((resolve) => setTimeout(resolve, 5));
  };
  await start();
  await start();
  second.resolve("\\label{new}");
  await new Promise(setImmediate);
  first.resolve("\\label{old}");
  await new Promise(setImmediate);
  assert.deepEqual(index.labels.map((l) => l.label), ["new"]);
  await start();
  (await documents.loadDoc("A", file)).text = "\\label{unsaved}";
  third.resolve("\\label{disk}");
  await new Promise(setImmediate);
  assert.deepEqual(index.labels.map((l) => l.label), ["unsaved"]);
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

test("overlapping updateMeta calls are serialized and preserve all fields", async () => {
  const gates = [Promise.withResolvers(), Promise.withResolvers()];
  const saved = [];
  let idx = 0;
  mockIPC((cmd, args) => {
    if (cmd === "update_project_meta") {
      const meta = structuredClone(args.meta);
      saved.push(meta);
      return gates[idx++]?.promise.then(() => ({ ...project, meta }));
    }
    throw Error(`unexpected ${cmd}`);
  });
  const first = state().updateMeta({ engine: "xelatex" });
  const second = state().updateMeta({ name: "Renamed" });
  gates[0].resolve();
  await new Promise((r) => setImmediate(r));
  gates[1].resolve();
  await Promise.all([first, second]);
  assert.equal(state().project.meta.engine, "xelatex");
  assert.equal(state().project.meta.name, "Renamed");
  assert.equal(globalThis.document.title, "Renamed — VellTeX");
  assert.equal(saved.length, 2);
  assert.equal(saved[1].engine, "xelatex");
  assert.equal(saved[1].name, "Renamed");
});

test("fs-changed and preamble-cache isolate projects and recover from per-file read failures", async () => {
  // Load a fresh store instance so listeners register against this test's mocked Tauri event bus.
  const freshServer = await createServer({
    configFile: false,
    server: { middlewareMode: true, hmr: false, watch: null, ws: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const freshDocs = await freshServer.ssrLoadModule("/src/docs.ts");
    const { useStore: freshStore } = await freshServer.ssrLoadModule("/src/store.ts");
    mockWindows("main");
    const disk = new Map([["a.tex", "a-v1"], ["b.tex", "b-v1"]]);
    mockIPC((cmd, args) => {
      if (cmd === "get_settings") return {};
      if (cmd === "read_text") {
        if (!disk.has(args.file)) throw Error(`ENOENT ${args.file}`);
        return disk.get(args.file);
      }
      if (cmd === "file_tree") return { name: "A", path: "", isDir: true, size: 0, children: [] };
      if (cmd === "env_info") return { os: "windows" };
      if (cmd === "warm_linter") return undefined;
    }, { shouldMockEvents: true });
    freshStore.setState({ ...freshStore.getInitialState(), project, view: "editor", openFiles: ["a.tex", "b.tex"], activeFile: "a.tex" }, true);
    await freshStore.getState().init();
    await freshDocs.loadDoc("A", "a.tex");
    await freshDocs.loadDoc("A", "b.tex");
    disk.delete("a.tex");
    disk.set("b.tex", "b-v2");
    const beforeTick = freshStore.getState().dirtyTick;
    await emit("fs-changed", { root: "A", paths: ["a.tex", "b.tex"] });
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(freshDocs.currentText("b.tex"), "b-v2");
    assert.ok(freshStore.getState().dirtyTick > beforeTick);

    freshStore.setState({ compile: { ...freshStore.getState().compile, preambleCache: "off" } });
    await emit("preamble-cache", { project: "OTHER", ok: true, ms: 50 });
    await new Promise((r) => setImmediate(r));
    assert.equal(freshStore.getState().compile.preambleCache, "off");
    await emit("preamble-cache", { project: "A", ok: true, ms: 50 });
    await new Promise((r) => setImmediate(r));
    assert.equal(freshStore.getState().compile.preambleCache, "ready");
    for (const f of freshDocs.docs.keys()) freshDocs.closeDoc(f);
  } finally {
    await freshServer.close();
  }
});

test("joinPath preserves Windows UNC prefixes when running on Windows", async () => {
  const prevNav = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "navigator", { value: { userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)" }, configurable: true });
  const winServer = await createServer({
    configFile: false,
    server: { middlewareMode: true, hmr: false, watch: null, ws: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const { joinPath, OS } = await winServer.ssrLoadModule("/src/platform.ts");
    assert.equal(OS, "windows");
    assert.equal(joinPath("\\\\server\\share\\dir", "sub/file.tex"), "\\\\server\\share\\dir\\sub\\file.tex");
    assert.equal(joinPath("C:\\Users\\demo\\", "paper/main.tex"), "C:\\Users\\demo\\paper\\main.tex");
  } finally {
    await winServer.close();
    if (prevNav) Object.defineProperty(globalThis, "navigator", prevNav);
  }
});

test("cloud folder labels tell apart several folders of one provider", async () => {
  const { cloudFolderLabels } = await load("/src/platform.ts");
  // One folder per provider: just the provider.
  assert.deepEqual(
    cloudFolderLabels([{ provider: "OneDrive", path: "C:\\Users\\ann\\OneDrive" }, { provider: "Dropbox", path: "C:\\Users\\ann\\Dropbox" }]),
    ["OneDrive", "Dropbox"],
  );
  // A work OneDrive next to the personal one, whose folder name has no account part: that one shows its path.
  assert.deepEqual(
    cloudFolderLabels([
      { provider: "OneDrive", path: "D:\\OneDrive - Fabrikam" },
      { provider: "OneDrive", path: "C:\\Users\\ann\\OneDrive" },
      { provider: "Dropbox", path: "C:\\Users\\ann\\Dropbox" },
    ]),
    ["OneDrive – Fabrikam", "OneDrive (C:\\Users\\ann\\OneDrive)", "Dropbox"],
  );
  // macOS File Provider folders, Dropbox team folders, and two Google Drive letters on Windows.
  assert.deepEqual(
    cloudFolderLabels([
      { provider: "OneDrive", path: "/Users/ann/Library/CloudStorage/OneDrive-Personal" },
      { provider: "OneDrive", path: "/Users/ann/Library/CloudStorage/OneDrive-Contoso" },
      { provider: "Google Drive", path: "/Users/ann/Library/CloudStorage/GoogleDrive-ann@example.com/My Drive" },
      { provider: "Google Drive", path: "/Users/ann/Library/CloudStorage/GoogleDrive-ann@contoso.com/My Drive" },
      { provider: "Dropbox", path: "/Users/ann/Dropbox (Personal)" },
      { provider: "Dropbox", path: "/Users/ann/Dropbox (Contoso)" },
    ]),
    [
      "OneDrive – Personal", "OneDrive – Contoso",
      "Google Drive – ann@example.com", "Google Drive – ann@contoso.com",
      "Dropbox – Personal", "Dropbox – Contoso",
    ],
  );
  assert.deepEqual(
    cloudFolderLabels([{ provider: "Google Drive", path: "G:\\My Drive" }, { provider: "Google Drive", path: "H:\\My Drive" }]),
    ["Google Drive (G:\\My Drive)", "Google Drive (H:\\My Drive)"],
  );
  // Names that match apart from case do not tell the folders apart either.
  assert.deepEqual(
    cloudFolderLabels([{ provider: "OneDrive", path: "C:\\Users\\ann\\OneDrive - Contoso" }, { provider: "OneDrive", path: "D:\\OneDrive - CONTOSO" }]),
    ["OneDrive (C:\\Users\\ann\\OneDrive - Contoso)", "OneDrive (D:\\OneDrive - CONTOSO)"],
  );
});

test("openFile increments gotoTarget tick with line and clears stale gotoTarget without line", async () => {
  await state().openFile("main.tex", 12, 3);
  const first = state().gotoTarget;
  assert.equal(first?.line, 12);
  assert.equal(first?.col, 3);
  await state().openFile("main.tex", 12, 3);
  assert.ok((state().gotoTarget?.tick ?? 0) > (first?.tick ?? 0));
  await state().openFile("other.tex");
  assert.equal(state().gotoTarget, null);
});

test("insertSnippet preserves braces, backslashes, dollar signs, and snippet-like text from selection", async () => {
  const { EditorState } = await load("@codemirror/state");
  const { insertSnippet } = await load("/src/editor/commands.ts");
  for (const sample of ["\\frac{1}{2} + $x$", "\\{x\\}", "${foo}", "#{1:bar}"]) {
    let st = EditorState.create({ doc: sample, selection: { anchor: 0, head: sample.length } });
    const fakeView = {
      get state() { return st; },
      dispatch(tr) { st = st.update(tr).state; },
      focus() {},
    };
    insertSnippet(fakeView, "\\textbf{${SELECTION}}");
    assert.equal(st.doc.toString(), `\\textbf{${sample}}`);
  }
});

test("useUpdates preserves available UI on silent re-check, recovers on install failure, and distinguishes real errors from cancel", async () => {
  const { useUpdates } = await load("/src/updates.ts");
  mockWindows("main");
  const avail = { version: "9.9.9", date: "2026-01-01T00:00:00Z", notes: "new", downloaded: false };
  let downloadErr = null;
  mockIPC((cmd) => {
    if (cmd === "update_info") return { currentVersion: "0.1.9", installKind: "nsis", canInstall: true, releasesPage: "https://example.com" };
    if (cmd === "update_check") return avail;
    if (cmd === "update_download") {
      if (downloadErr) throw Error(downloadErr);
      return undefined;
    }
    if (cmd === "update_install") return undefined;
    if (cmd === "write_text") throw Error("disk full");
    if (cmd === "read_text") return "hello";
    if (cmd === "cancel_compile") return false;
  }, { shouldMockEvents: true });

  useUpdates.setState({ phase: "available", update: avail, error: null, progress: null, info: null });
  // Silent check while already showing an available update keeps phase !== "checking".
  await useUpdates.getState().check(true);
  assert.equal(useUpdates.getState().phase, "available");

  // Network error containing "cancelled" must NOT be swallowed as user cancel.
  downloadErr = "TLS handshake cancelled by peer";
  await useUpdates.getState().download();
  assert.equal(useUpdates.getState().phase, "available");
  assert.match(useUpdates.getState().error ?? "", /TLS handshake cancelled/);

  // Exact sentinel "Download cancelled." cleanly clears error and returns to "available".
  downloadErr = "Download cancelled.";
  useUpdates.setState({ phase: "available", update: avail, error: null });
  await useUpdates.getState().download();
  assert.equal(useUpdates.getState().phase, "available");
  assert.equal(useUpdates.getState().error, null);

  // Failed saveAll() inside install() recovers back to "ready" instead of wedging in "installing".
  (await documents.loadDoc("A", "main.tex")).text = "modified";
  useUpdates.setState({ phase: "ready", update: { ...avail, downloaded: true }, error: null });
  await useUpdates.getState().install();
  assert.equal(useUpdates.getState().phase, "ready");
  assert.match(useUpdates.getState().error ?? "", /could not be saved|disk full/);
});

test("live collaboration activity reads as sentences, including unknown actions", async () => {
  const { activityText, activitySentence } = await load("/src/collab.ts");
  const e = (action, extra = {}) => ({ actor: "a", seq: 1, ts: 0, until: 0, name: "Ann", action, path: null, subject: "b", subjectName: "Bob", detail: null, ...extra });
  assert.equal(activitySentence(e("edited", { path: "main.tex" })), "Ann edited main.tex");
  assert.equal(activityText(e("admitted", { detail: "viewer" })), "admitted Bob as read-only member");
  assert.equal(activityText(e("role", { detail: "coHost" })), "changed Bob to co-host");
  assert.equal(activityText(e("role", { detail: "viewer" })), "changed Bob to read-only");
  assert.equal(activityText(e("cohost-perms", { detail: "invite,remove" })), "changed Bob's co-host permissions (invite, remove)");
  assert.equal(activityText(e("cohost-perms", { detail: "none" })), "changed Bob's co-host permissions (none)");
  assert.equal(activityText(e("viewer-perms", { detail: "activity" })), "changed what read-only members see (activity record)");
  assert.equal(activityText(e("mode", { detail: "hostOnly" })), "switched sync mode to through the host only");
  assert.equal(activityText(e("removed", { subjectName: null, subject: "0123456789abcdef" })), "removed 01234567");
  assert.match(activityText(e("deleted-offline", { path: "fig.png" })), /^deleted fig\.png for everyone/);
  assert.equal(activityText(e("future-thing", { path: "x.tex" })), "future-thing x.tex");
});

test("live collaboration: read-only members push no edits, activity merges by actor and seq, presence shows files", async () => {
  // A fresh module instance so the collaboration listeners register against this test's mocked event bus.
  const freshServer = await createServer({
    configFile: false,
    server: { middlewareMode: true, hmr: false, watch: null, ws: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const collab = await freshServer.ssrLoadModule("/src/collab.ts");
    const Y = await import("yjs");
    const { Awareness, encodeAwarenessUpdate } = await import("y-protocols/awareness");
    const b64 = (u) => Buffer.from(u).toString("base64");
    const shared = new Y.Doc();
    shared.getMap("files").set("main.tex", new Y.Text("hello"));
    const perms = { invite: false, remove: false, roles: false };
    const status = (myRole) => ({
      root: "A", shareId: "s", projectName: "A", myName: "Vic", myId: "vic-id", myRole, myPerms: perms, hostId: "h", hostName: "Hana",
      mode: "mesh", relay: "public", link: { state: "online" }, peersOnline: 1, members: null, viewerPerms: { activity: true, members: false },
      canSeeActivity: true, pendingDeletions: [], keyExchange: "X25519MLKEM768", keyEpoch: 1, rosterVersion: 1,
    });
    const entry = (actor, seq, ts, path) => ({ actor, seq, ts, until: ts, name: actor, action: "edited", path, subject: null, subjectName: null, detail: null });
    let role = "viewer";
    const pushes = [];
    const presence = [];
    mockIPC((cmd, args) => {
      if (cmd === "collab_resume" || cmd === "collab_status") return status(role);
      if (cmd === "collab_state") return b64(Y.encodeStateAsUpdate(shared));
      if (cmd === "collab_activity") return [entry("h", 1, 10, "a.tex")];
      if (cmd === "collab_push") return void pushes.push(args.update);
      if (cmd === "collab_awareness") return void presence.push(args.update);
    }, { shouldMockEvents: true });
    const readOnly = [];
    assert.equal(await collab.attachCollab("A", { filesWritten() {}, remoteEdit() {}, readOnlyChanged: (r) => readOnly.push(r) }), true);
    assert.equal(collab.collabReadOnly(), true);
    collab.collabText("A", "main.tex").insert(0, "x");
    await new Promise((r) => setTimeout(r, 0));
    assert.deepEqual(pushes, []);
    assert.ok(presence.length > 0, "own presence is announced");

    await emit("collab-activity", { root: "A", entries: [entry("h", 1, 12, "b.tex"), entry("e", 1, 11, "c.tex")] });
    const activity = collab.useCollab.getState().activity;
    assert.deepEqual(activity.map((x) => `${x.actor}:${x.seq}:${x.path}`), ["e:1:c.tex", "h:1:b.tex"]);

    // A collaborator's cursor/presence arrives through Rust.
    const other = new Awareness(new Y.Doc());
    other.setLocalState({ user: { id: "hana-id", name: "Hana", color: "#000" }, file: "intro.tex" });
    const sent = presence.length;
    await emit("collab-awareness", { root: "A", update: b64(encodeAwarenessUpdate(other, [other.clientID])) });
    other.destroy();
    assert.deepEqual(collab.useCollab.getState().peers.map((p) => [p.id, p.file]), [["hana-id", "intro.tex"]]);
    assert.equal(presence.length, sent, "remote presence is never sent back");

    role = "editor";
    await emit("collab-changed", { root: "A" });
    await new Promise((r) => setTimeout(r, 0));
    assert.deepEqual(readOnly, [false]);
    collab.collabText("A", "main.tex").insert(0, "y");
    await new Promise((r) => setTimeout(r, 0));
    assert.equal(pushes.length, 1);

    collab.detachCollab();
    assert.equal(presence.length, sent + 1, "leaving removes our cursor for collaborators");
    assert.equal(collab.useCollab.getState().status, null);
  } finally {
    await freshServer.close();
  }
});

test("reconfigureAll syncs keymapC and phrasesC per EditorState across tabs", async () => {
  const { EditorState } = await load("@codemirror/state");
  const { keymapC, phrasesC, editorPhrases, isVimEnabled, reconfigureAll } = await load("/src/editor/setup.ts");
  const { defaultSettings } = await load("/src/settings.ts");
  const { setLocale } = await load("/src/i18n/index.ts");
  const makeTab = (doc) => EditorState.create({ doc, extensions: [keymapC.of([]), phrasesC.of(editorPhrases())] });
  const tabA = makeTab("A");
  const tabB = makeTab("B");
  let curState = tabA;
  const dispatched = [];
  const fakeView = {
    get state() { return curState; },
    dispatch(tr) {
      dispatched.push(tr.effects ?? []);
      // Apply phrasesC and keymapC state transitions using an opaque marker for keymapC so Node SSR avoids CJS vim dual-instance.
      const effects = (tr.effects ?? []).map((e) =>
        e.value && e.value.compartment === keymapC
          ? keymapC.reconfigure(Array.isArray(e.value.extension) && e.value.extension.length === 0 ? [] : [EditorState.tabSize.of(2)])
          : e,
      );
      curState = curState.update({ effects }).state;
    },
  };
  const vimSettings = { ...defaultSettings, editor: { ...defaultSettings.editor, keymap: "vim" } };
  reconfigureAll(fakeView, vimSettings, true);
  assert.equal(isVimEnabled(curState), true);
  // Switching to Tab B (created in default mode) must still reconfigure keymapC to Vim AND update phrasesC.
  await setLocale("de");
  curState = tabB;
  assert.equal(isVimEnabled(curState), false);
  reconfigureAll(fakeView, vimSettings, true);
  assert.equal(isVimEnabled(curState), true);
  assert.equal(curState.phrase("Find"), "Suchen");
  // Switching back to default mode removes Vim.
  reconfigureAll(fakeView, defaultSettings, true);
  assert.equal(isVimEnabled(curState), false);
  await setLocale("en");
});

test("a shared file deleted while VellTeX was closed opens no package dialog; none replaces an open dialog", async () => {
  const collab = await load("/src/collab.ts");
  assert.equal(collab.heldFile("./chapters\\Intro.tex", ["chapters/intro.tex"]), "chapters/intro.tex");
  assert.equal(collab.heldFile("cafe\u0301.tex", ["caf\u00e9.tex"]), "caf\u00e9.tex");
  assert.equal(collab.heldFile("figures/plot", ["figures/plot.png"]), "figures/plot.png");
  assert.equal(collab.heldFile("tikz-cd.sty", ["chapters/intro.tex"]), null);
  const failed = (missingFile) => ({
    status: "failure", pdf: null, synctex: null, durationMs: 1, passes: [], errors: 1, warnings: 0, typesetting: 0,
    entries: [{ level: "error", message: `File \`${missingFile}' not found.`, content: "", file: "main.tex", line: 3, source: "latex", package: null, missingFile, hint: null }],
    rawLog: "", bibLog: null, buildDir: "", outputFiles: [], preambleCache: "off", engine: "pdflatex", mainFile: file, texCwd: "", consoleTail: "", pageCountHint: null,
  });
  let result;
  mockIPC((cmd) => {
    if (cmd === "read_text") return "x";
    if (cmd === "compile") return result;
  });
  collab.useCollab.setState({ status: { pendingDeletions: ["chapters/intro.tex"] } });
  try {
    result = failed("chapters/intro.tex");
    await state().runCompile();
    assert.equal(state().dialog, null, "the file awaits a decision: restore it or delete it for everyone");
    result = failed("tikz-cd.sty");
    useStore.setState({ dialog: { kind: "collabDeletions" } });
    await state().runCompile();
    assert.deepEqual(state().dialog, { kind: "collabDeletions" });
    useStore.setState({ dialog: null });
    await state().runCompile();
    assert.deepEqual(state().dialog, { kind: "missingPackage", file: "tikz-cd.sty" });
  } finally {
    collab.useCollab.setState({ status: null });
  }
});

test("flushAll terminates cleanly when a background shared tab is edited via Y.Text", async () => {
  const collab = await load("/src/collab.ts");
  const docsMod = await load("/src/docs.ts");
  const Y = await import("yjs");
  const proj = "/tmp/collab-bg";
  const doc = new Y.Doc();
  doc.getMap("files").set("notes.tex", new Y.Text("initial"));
  const stateB64 = Buffer.from(Y.encodeStateAsUpdate(doc)).toString("base64");
  const status = {
    root: proj, shareId: "s", projectName: "p", myName: "Host", myId: "h", myRole: "host",
    myPerms: { invite: true, remove: true, roles: true }, hostId: "h", hostName: "Host",
    mode: "mesh", relay: "off", link: { state: "online" }, peersOnline: 0, members: [],
    viewerPerms: { activity: true, members: true }, canSeeActivity: true, pendingDeletions: [],
    keyExchange: "X25519MLKEM768", keyEpoch: 1, rosterVersion: 1, port: null,
  };
  mockIPC((cmd) => {
    if (cmd.startsWith("plugin:event|")) return 0;
    if (cmd === "collab_resume") return status;
    if (cmd === "collab_state") return stateB64;
    if (cmd === "collab_activity") return [];
    if (cmd === "collab_push" || cmd === "collab_awareness") return undefined;
    if (cmd === "read_text") return "initial";
    throw Error(`unexpected ${cmd}`);
  });
  await collab.attachCollab(proj, { filesWritten() {}, remoteEdit() {}, readOnlyChanged() {}, wiped() {}, notShared() {} });
  try {
    const d = await docsMod.loadDoc(proj, "notes.tex");
    const { EditorState } = await load("@codemirror/state");
    d.state = EditorState.create({ doc: "initial" });
    assert.equal(docsMod.currentText("notes.tex"), "initial");
    const yt = collab.collabText(proj, "notes.tex");
    d.collabBound = yt;
    // Simulate notes.tex as a background tab while main.tex is active, then edit notes.tex via editShared.
    docsMod.setActiveDocFile("main.tex");
    collab.editShared(proj, "notes.tex", [{ from: 0, to: 7, insert: "updated remotely" }]);
    assert.equal(docsMod.currentText("notes.tex"), "updated remotely");
    await docsMod.flushAll(proj);
    assert.equal(docsMod.isDirty("notes.tex"), false);
    useStore.setState({ project: { ...project, path: proj } });
    const { handlers } = await load("/agent/webview/handlers.ts");
    const read = await handlers.read_file({ file: "notes.tex" });
    assert.equal(read._text, "updated remotely");
    assert.equal(d.state.doc.toString(), "initial");
  } finally {
    docsMod.closeAllDocs();
    docsMod.setActiveDocFile(null);
    collab.detachCollab();
  }
});
