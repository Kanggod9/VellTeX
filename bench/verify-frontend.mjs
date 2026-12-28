// Run through frontend.mjs --verify, using the same real modules and Vite mocks
// as the timing harness. The expected digests come from the unchanged 6b7e883.
// A failure prints the operation so a discrepancy can be isolated and reviewed.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { foldService } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { mockIPC } from "@tauri-apps/api/mocks";

const expected = {
  dirty: "fbe6dabd6257c3be81713be883f14e5ddf6578953ee177a3af2600b286cb5b8f",
  source: "ef61768a0056896fdf4d65b5dff690ba08b740338716c26562232becebcfdee4",
  includes: "49f36de005da18517478773ed39f1d51f5f4b1b152a97e94026a9b565e9095c7",
  modified: "725344c0f4d53beb9b4dffde9d3fd7f780f5a1ccabe1deb2d81e56572b4cd2d4",
  read: "7281d0bfc3be0c011eba23f57f18e847b3fb9b93cabf28a812f94abf4a3da151",
  diag: "2f4acf22ba4309d74c0f65dae708e200b22ceb79a279c4c3ca5eaf75ee0f2aca",
  fold: "172e63f1d4a6f32bff0d60a339983926bd2c3941626302bf205f7ba60ef19475",
  index: "fc3b6f5689fd40b45cb5034a700031949d30c8565524a018725181a2de6e857e",
  idx2: "fc3b6f5689fd40b45cb5034a700031949d30c8565524a018725181a2de6e857e",
  bib: "38c4f1fc1eeb0e0388625fd06d444b177648edce965481c2f400c336a9b928d7",
  plain: "8e2c9c2f9d621489f6c0d7473f8ea00a6cad938bc77b6a4f58a9d2f2cc1b4f25",
  edit: "4b9d19f614ba7d934453df9e8b8cf45fc9a0db93007ab5af906bc7e64bd4f1bd",
  saved: "98c7b880dd02bdea74301d11d7da69dd33eb62771c911fa20c83a8579b7a6de9",
  ambiguous: "e76b76758b494bcc9b67fd855c5cb25001d4ce02d56ae937351860dd3a5b3e38",
  write: "c86ef249744291282aa73bf9499d4c2df21905bff9e84183cb927e3c013f73d3",
  saved2: "e3ea867103bce3e9897dd1f3089c7cae5cf3e013bfdaf990b105988bc9e1d334",
};

const hash = value => createHash("sha256").update(JSON.stringify(value)).digest("hex");
const tokens = [
  "", " ", "\t", "x", "%", "\\%", "%comm", "\uFEFF", "\\\\%", "\\section{A}", "\\section*{C}",
  "\\chapter{D}", "\\section[]{Z}", "\\begin{aligned}", "\\end{aligned}", "\\end{document}",
  "\\include{b}", "\\include{a}", "\\include {あ}", "\\include  {a}", "\\include{", "\\label{x}",
  "\\newcommand{\\q}[1]{#1}", "\\def\\a#1{{#1}}", "Σ", "二", "号", "🦉", "ü", "a\u0301",
  "\\textit{X}", "\\'e", "\\ae{}", "\\verb|foo|", "$x^2$", "\\[", "\\]", "{", "}", "'", "~",
  "\\", "--", "%", "x\rY", "\n", "\r\n", "\n\n",
];

export async function verify(load) {
  const docs = await load("/src/docs.ts");
  const { useStore } = await load("/src/store.ts");
  const { handlers } = await load("/agent/webview/handlers.ts");
  const { latexToPlain } = await load("/src/pdf/sourceWord.ts");
  const { index, parseBib, updateFileInIndex, clearIndex } = await load("/src/editor/projectIndex.ts");
  const { latex, extractIncludes } = await load("/src/editor/latex.ts");
  let includes = extractIncludes;
  if (!includes) {
    const original = await load("/src/components/PdfPane.tsx?bench-includes");
    includes = doc => original.extractIncludes(doc.toString());
  }
  const fold = EditorState.create({ extensions: latex(false) }).facet(foldService)[0];
  let seed = 2718218;
  const random = n => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return Math.floor(n * seed / 4294967296);
  };
  const draw = v => v[random(v.length)];
  const part = () => Array.from({ length: random(9) }, () => draw(tokens)).join("");
  const file = "sources/doc.tex", path = "test-project";
  let disk, diags;
  useStore.setState({
    project: { path, meta: { name: "test", mainFile: file, dictionary: [] } },
    view: "editor", activeFile: file, openFiles: [file], scheduleAutoCompile() {},
  });
  mockIPC((cmd, args) => {
    if (cmd === "lint") return diags;
    if (cmd === "read_text") return disk;
    if (cmd === "write_text") { disk = args.content; return; }
    throw Error("unexpected command " + cmd);
  });

  let folds = 0;
  const output = [];
  for (let i = 0; i < 2500; i++) {
    const rows = Array.from({ length: 3 + random(51) }, part);
    const src = rows.join(draw(["\n", "\r\n", "\r"]));
    disk = src;
    const open = await docs.loadDoc(path, file);
    docs.setActiveDocFile(file);
    const state = EditorState.create({ doc: src });
    open.state = state;
    const doc = state.doc;
    const check = { dirty: docs.isDirty(file), source: docs.currentText(file), includes: includes(doc) };
    const at = random(doc.length + 1), insert = part();
    const edited = state.update({ changes: { from: at, to: Math.min(at + random(10), doc.length), insert } }).state;
    open.state = edited;
    check.modified = [includes(edited.doc), docs.isDirty(file), docs.currentText(file)];
    const current = docs.currentText(file);
    const pos = 1 + random(edited.doc.lines + 3);
    check.read = await handlers.read_file({ file, startLine: pos, endLine: pos + random(9), lineNumbers: i % 2 === 0 });
    diags = Array.from({ length: random(46) }, (_, k) => {
      const from = random(current.length + 1);
      return {
        from, to: Math.min(current.length, from + random(6)), kind: k % 2 ? "spelling" : "other",
        rule: "rule" + k, suggestions: [], severity: "warning", message: "a",
      };
    });
    check.diag = await handlers.check_file({ file, limit: 1 + random(46) });
    check.fold = [];
    for (let j = 1; j <= doc.lines; j++) {
      const { from, to } = doc.line(j);
      check.fold.push(fold(state, from, to));
      folds++;
    }
    updateFileInIndex(file, src);
    check.index = [index.labels, index.macros];
    updateFileInIndex(file, src);
    check.idx2 = [index.labels, index.macros];
    const bib = "@book{abc,title={" + part() + "},author={" + part() + "}, year={2020}}\n@article{x,date={2025}}";
    check.bib = parseBib("refs.bib", bib);
    clearIndex();
    check.plain = latexToPlain(src);
    docs.closeDoc(file);

    // Write through the real agent handlers with the file now closed.
    disk = "🍂!!" + src + "!!" + draw(["\n", "\r\n", "", "\r"]) + "!!";
    const edits = [
      { oldText: "!!", replaceAll: true, newText: part() },
      { oldText: "🍂", newText: part() },
    ];
    if (i % 3 === 0) edits.reverse();
    check.edit = await handlers.edit_file({ file, edits });
    check.saved = disk;
    try {
      check.ambiguous = await handlers.edit_file({ file, edits: [{ oldText: "\\", newText: "?" }] });
    } catch (error) {
      check.ambiguous = String(error);
    }
    check.write = await handlers.write_file({ file, content: part() + disk + part() });
    check.saved2 = disk;
    output.push(Object.fromEntries(Object.entries(check).map(([name, value]) => [name, hash(value)])));
  }
  assert.equal(folds, 98388);
  assert.deepEqual(Object.keys(output[0]), Object.keys(expected));
  for (const [key, digest] of Object.entries(expected)) {
    assert.equal(hash(output.map(test => test[key])), digest, "Result differs from the reference for " + key);
  }
  console.log("Verified", output.length, "generated documents and", folds, "fold requests");
}
