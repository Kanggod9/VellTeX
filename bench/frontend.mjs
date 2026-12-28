// Run from the checkout being measured. No real project or desktop session is opened.
// This exercises CodeMirror and the real TS modules, with only the native IPC boundary mocked.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { performance } from "node:perf_hooks";
import { foldService } from "@codemirror/language";
import { EditorState, Text } from "@codemirror/state";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { createServer } from "vite";

globalThis.window = Object.assign(new EventTarget(), {
  crypto: globalThis.crypto, clearTimeout, setTimeout: (...args) => setTimeout(...args).unref(),
});
globalThis.document = { title: "", documentElement: { style: {} } };
const server = await createServer({
  configFile: false,
  // In 6b7e883 this function is private to the PDF component. Expose only
  // the original parser for this benchmark, without modifying the checkout.
  plugins: [{
    name: "reference-includes",
    enforce: "pre",
    load(id) {
      if (!id.endsWith("/src/components/PdfPane.tsx?bench-includes")) return;
      const source = readFileSync("src/components/PdfPane.tsx", "utf8");
      const match = source.match(/function extractIncludes\(.*?\n\}/s);
      assert(match, "Missing reference parser");
      return "export " + match[0];
    },
  }],
  server: { middlewareMode: true, hmr: false, watch: null, ws: false },
  optimizeDeps: { noDiscovery: true, include: [] },
});

async function measure(name, count, task) {
  await task(0);
  const samplesMs = [];
  let result;
  for (let i = 1; i <= count; i++) {
    const t = performance.now();
    result = await task(i);
    samplesMs.push(performance.now() - t);
  }
  samplesMs.sort((a, b) => a - b);
  console.log(JSON.stringify({ name, medianMs: samplesMs[count >> 1], samplesMs }));
  return result;
}

async function run() {
  const load = (path) => server.ssrLoadModule(path);
  if (process.argv[2] === "--verify") {
    const { verify } = await import("./verify-frontend.mjs");
    return verify(load);
  }
  const docs = await load("/src/docs.ts");
  const { useStore } = await load("/src/store.ts");
  const { handlers } = await load("/agent/webview/handlers.ts");
  const { findWordInSource, latexToPlain } = await load("/src/pdf/sourceWord.ts");
  const { parseOutline, extractIncludes, latex } = await load("/src/editor/latex.ts");
  const { index, parseBib, updateFileInIndex } = await load("/src/editor/projectIndex.ts");

  const file = "main.tex";
  const path = "example";
  const text = Array.from({ length: 10000 }, (_, i) =>
    `\\section{Title ${i}}\\label{lab:${i}}\nThe measured frequency of the signal is $x^2 + y^2$.\n% comments\n\n`
  ).join("");
  const diags = Array.from({ length: 500 }, (_, i) => ({
    from: text.length - 20000 + i * 37, to: text.length - 19997 + i * 37,
    kind: "spelling", rule: "spell", severity: "warning", message: "typo", suggestions: [],
  }));
  useStore.setState({
    project: { path, meta: { name: "Example", mainFile: file, dictionary: [] } },
    view: "editor", openFiles: [file], activeFile: file,
  });
  mockIPC((cmd) => {
    if (cmd === "lint") return diags;
    if (cmd === "read_text") return text;
    if (cmd === "write_text") return;
    throw Error(cmd);
  });
  const doc = await docs.loadDoc(path, file);
  docs.setActiveDocFile(file);
  const original = EditorState.create({ doc: text });
  doc.state = original;
  assert.equal(await measure("clean-check", 31, () => docs.isDirty(file)), false);
  doc.state = original.update({ changes: { from: 0, insert: "% " } }).state;
  assert.equal(await measure("dirty-check", 31, () => docs.isDirty(file)), true);

  const range = await measure("read-last-five", 21, () =>
    handlers.read_file({ file, startLine: 39995, endLine: 39999 }));
  assert.equal(range.totalLines, 40001);
  assert.equal(range._text, text.split("\n").slice(39994, 39999).join("\n"));
  const report = await measure("map-500-findings", 5, () => handlers.check_file({ file, limit: 500 }));
  assert.equal(report.findings.length, 500);
  assert.equal(report.findings[499].line, ("% " + text).slice(0, diags[499].from).split("\n").length);
  doc.state = EditorState.create({ doc: "x".repeat(text.length) });
  const flat = await measure("map-500-single-line", 5, () => handlers.check_file({ file, limit: 500 }));
  assert.equal(flat.findings[499].line, 1);
  assert.equal(flat.findings[499].column, diags[499].from + 1);
  doc.state = original;

  const items = await measure("outline-10k", 9, () => parseOutline(text));
  assert.equal(items.length, 10000);
  await measure("index-edit-10k", 11, (i) => updateFileInIndex(file, text + "% " + i));
  assert.equal(index.labels.length, 10000);
  await measure("index-repeat-10k", 11, () => updateFileInIndex(file, text));
  assert.equal(index.labels.at(-1).label, "lab:9999");
  const bib = Array.from({ length: 5000 }, (_, i) =>
    `@article{ref${i},author={Ng, David and Doe, Jane}, title={Title with {DNA} here},year={2020}}\n`
  ).join("");
  const parsed = await measure("bib-5k", 9, () => parseBib("refs.bib", bib));
  assert.equal(parsed.at(-1).key, "ref4999");

  let includes = extractIncludes;
  if (!includes) {
    const reference = await load("/src/components/PdfPane.tsx?bench-includes");
    includes = doc => reference.extractIncludes(doc.toString());
  }
  const body = "The measured frequency is high. % Comment about the signal.\n".repeat(10000);
  let main = Text.of(("% title\n\\begin{document}\n\\include{first}\n" + body +
    "\\include{second}\n" + body + "\\include{first}\n\\end{document}\n").split("\n"));
  assert.deepEqual(includes(main), ["first", "second"]);
  const chapters = await measure("include-edit-20k", 51, () => {
    main = main.replace(2, 2, Text.of(["x"]));
    return includes(main);
  });
  assert.deepEqual(chapters, ["first", "second"]);
  const fold = EditorState.create({ extensions: latex(false) }).facet(foldService)[0];
  const env = main.line(2);
  const rangeAtLimit = await measure("fold-limit-20k", 51, () => fold({ doc: main }, env.from, env.to));
  assert.equal(rangeAtLimit, null);

  const clicked = { text: "frequency", fragment: "frequency", before: ["measured", "the"], after: ["of", "the", "signal"] };
  const spot = await measure("pdf-locate", 15, () => findWordInSource(text, 35002, clicked));
  assert.deepEqual(spot, { line: 35002, col: 13, len: 9 });
  const paragraph = "The measured frequency of the signal is high. ".repeat(2500);
  const plain = await measure("pdf-long-paragraph", 5, () => latexToPlain(paragraph));
  assert.equal(plain.text, paragraph);
  assert.equal(plain.to.at(-1), paragraph.length);

  const chapter = ("Ordinary text is followed by the same token.\n".repeat(9) + "Replace this target here.\n").repeat(1000);
  const edit = await measure("edit-1000", 5, () => {
    doc.state = null;
    doc.text = doc.savedText = chapter;
    return handlers.edit_file({ file, edits: [{ oldText: "target", newText: "new\ntarget", replaceAll: true }] });
  });
  assert.equal(edit.replacements, 1000);
  assert.deepEqual(edit.changedLines.at(-1), [10999, 11000]);
  assert.equal(doc.savedText, chapter.replaceAll("target", "new\ntarget"));
}

try {
  await run();
} finally {
  clearMocks();
  await server.close();
}
