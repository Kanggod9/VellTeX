import assert from "node:assert/strict";
import { after, afterEach, beforeEach, test } from "node:test";
import { readFileSync } from "node:fs";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { createServer } from "vite";

const server = await createServer({
  configFile: false,
  server: { middlewareMode: true, hmr: false, watch: null, ws: false },
  optimizeDeps: { noDiscovery: true, include: [] },
});
after(() => server.close());

globalThis.window = Object.assign(new EventTarget(), {
  crypto: globalThis.crypto,
  clearTimeout,
  setTimeout: (...args) => setTimeout(...args).unref(),
});
globalThis.document = { title: "", documentElement: { style: {} } };

const load = (path) => server.ssrLoadModule(path);
const documents = await load("/src/docs.ts");
const { useStore } = await load("/src/store.ts");
const { validate } = await load("/agent/webview/bridge.ts");
const { handlers } = await load("/agent/webview/handlers.ts");
const catalog = JSON.parse(readFileSync(new URL("../agent/protocol/tools.json", import.meta.url), "utf8"));
const toolsByName = new Map(catalog.tools.map((t) => [t.name, t]));

const initial = useStore.getInitialState();
const baseProject = {
  path: "C:\\Projects\\Paper",
  meta: {
    name: "Paper",
    mainFile: "sections/main.tex",
    engine: "pdflatex",
    bibTool: "auto",
    shellEscape: false,
    spellLanguage: "en-US",
    dictionary: [],
  },
  tree: {
    name: "Paper",
    path: "",
    isDir: true,
    size: 0,
    children: [
      {
        name: "sections",
        path: "sections",
        isDir: true,
        size: 0,
        children: [
          { name: "main.tex", path: "sections/main.tex", isDir: false, size: 120 },
          { name: "intro.tex", path: "sections/intro.tex", isDir: false, size: 80 },
        ],
      },
      { name: "refs.bib", path: "refs.bib", isDir: false, size: 100 },
      { name: "fig.webp", path: "fig.webp", isDir: false, size: 2048 },
    ],
  },
};

beforeEach(() => {
  useStore.setState(
    {
      ...initial,
      project: structuredClone(baseProject),
      view: "editor",
      openFiles: ["sections/main.tex", "sections/intro.tex"],
      activeFile: "sections/main.tex",
    },
    true,
  );
});

afterEach(() => {
  for (const f of documents.docs.keys()) documents.closeDoc(f);
  clearMocks();
});

test("tools.json and webview handlers have exact 1-to-1 parity", () => {
  const schemaNames = [...toolsByName.keys()].sort();
  const handlerNames = Object.keys(handlers).sort();
  assert.deepEqual(handlerNames, schemaNames);
});

test("bridge validate checks nested objects, bounds, minItems, and array item types", () => {
  const pageImg = toolsByName.get("pdf_page_image");
  assert.doesNotThrow(() => validate(pageImg, { page: 1, width: 600, region: { x: 0, y: 0, w: 100, h: 100 } }));
  assert.throws(() => validate(pageImg, { page: 0 }), />= 1/);
  assert.throws(() => validate(pageImg, { page: 1, width: 100 }), />= 200/);
  assert.throws(() => validate(pageImg, { page: 1, width: 5000 }), /<= 2400/);
  assert.throws(() => validate(pageImg, { page: 1, region: { x: 0, y: 0, w: 100 } }), /region\.h/);
  assert.throws(() => validate(pageImg, { page: 1, region: { x: 0, y: 0, w: 100, h: 50, extra: 1 } }), /unknown argument "region\.extra"/);

  const editFile = toolsByName.get("edit_file");
  assert.throws(() => validate(editFile, { file: "a.tex", edits: [] }), /at least 1/);
  assert.throws(
    () => validate(editFile, { file: "a.tex", edits: [{ oldText: "a", newText: "b", replaceAll: "false" }] }),
    /edits\[0\]\.replaceAll/,
  );
});

test("agent file tools block .git, .velltex, and parent traversal paths", async () => {
  mockIPC(() => {
    throw Error("should not reach IPC");
  });
  for (const bad of [".git/config", ".git", ".velltex/project.json", "sub/.git/HEAD", "../outside.tex"]) {
    await assert.rejects(() => handlers.read_file({ file: bad }), /outside|internal|project-relative|not allowed/);
    await assert.rejects(() => handlers.write_file({ file: bad, content: "x" }), /outside|internal|project-relative|not allowed/);
    await assert.rejects(() => handlers.delete_file({ file: bad }), /outside|internal|project-relative|not allowed/);
  }
});

test("agent update_settings blocks executable paths and sensitive keys while allowing safe patches", async () => {
  const calls = [];
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === "patch_settings") return { ...useStore.getState().settings, theme: "light" };
    throw Error(`unexpected ${cmd}`);
  });
  for (const patch of [
    { agent: { enabled: false } },
    { tex: { binDir: "C:\\evil" } },
    { docx: { pandocPath: "C:\\evil\\pandoc.exe" } },
    { setup: { done: false } },
    { projectsRoot: "C:\\Windows" },
    { ai: { apiKey: "secret" } },
  ]) {
    await assert.rejects(() => handlers.update_settings({ patch }), /can only be changed|cannot be set/);
  }
  assert.equal(calls.length, 0);
  const res = await handlers.update_settings({ patch: { theme: "light" } });
  assert.equal(res.theme, "light");
  assert.equal(calls.length, 1);
});

test("agent project_settings blocks enabling shellEscape", async () => {
  mockIPC((cmd, args) => {
    if (cmd === "update_project_meta") return { ...useStore.getState().project, meta: args.meta };
    throw Error(`unexpected ${cmd}`);
  });
  await assert.rejects(() => handlers.project_settings({ shellEscape: true }), /shellEscape/);
  const ok = await handlers.project_settings({ engine: "xelatex", shellEscape: false });
  assert.equal(ok.engine, "xelatex");
  assert.equal(ok.shellEscape, false);
});

test("agent export refuses mismatched output file extensions", async () => {
  mockIPC(() => {
    throw Error("should not reach IPC");
  });
  await assert.rejects(() => handlers.export({ format: "pdf", dest: "/tmp/out.tex" }), /\.pdf/);
  await assert.rejects(() => handlers.export({ format: "docx", dest: "/tmp/out.pdf" }), /\.docx/);
  await assert.rejects(() => handlers.export({ format: "zip", dest: "/tmp/out.tar" }), /\.zip/);
});

test("agent open_project normalizes Windows and POSIX separators when checking active project", async () => {
  mockIPC(() => {
    throw Error("should not re-open already open project");
  });
  const res = await handlers.open_project({ path: "C:/Projects/Paper/" });
  assert.equal(res.opened, "Paper");
  assert.equal(res.path, "C:\\Projects\\Paper");
});

test("agent rename_file rolls back closed tabs on failure and updates folder mainFile on success", async () => {
  let failRename = true;
  let tree = structuredClone(baseProject.tree);
  mockIPC((cmd, args) => {
    if (cmd === "read_text") return "content";
    if (cmd === "rename_path") {
      if (failRename) throw Error("target exists");
      tree = {
        ...tree,
        children: [
          {
            name: "chapters",
            path: "chapters",
            isDir: true,
            size: 0,
            children: [
              { name: "main.tex", path: "chapters/main.tex", isDir: false, size: 120 },
              { name: "intro.tex", path: "chapters/intro.tex", isDir: false, size: 80 },
            ],
          },
        ],
      };
      return undefined;
    }
    if (cmd === "file_tree") return tree;
    if (cmd === "update_project_meta") return { ...useStore.getState().project, meta: args.meta };
  });

  await assert.rejects(() => handlers.rename_file({ from: "sections", to: "chapters" }), /target exists/);
  assert.deepEqual(useStore.getState().openFiles, ["sections/main.tex", "sections/intro.tex"]);
  assert.equal(useStore.getState().activeFile, "sections/main.tex");

  failRename = false;
  const res = await handlers.rename_file({ from: "sections", to: "chapters" });
  assert.equal(res.mainFileUpdated, true);
  assert.equal(useStore.getState().project.meta.mainFile, "chapters/main.tex");
  assert.deepEqual(useStore.getState().openFiles, ["chapters/main.tex", "chapters/intro.tex"]);
});

test("agent delete_file refuses deleting a folder containing mainFile", async () => {
  mockIPC(() => {
    throw Error("should not reach IPC");
  });
  await assert.rejects(() => handlers.delete_file({ file: "sections" }), /contains the project's main file/);
});

test("agent edit_file handles CRLF line endings cleanly and rejects binary files including .webp", async () => {
  let saved = "";
  mockIPC((cmd, args) => {
    if (cmd === "read_text") return "line 1\r\nhello world\r\nline 3\r\n";
    if (cmd === "write_text") {
      saved = args.content;
      return undefined;
    }
    if (cmd === "file_tree") return baseProject.tree;
  });
  await assert.rejects(() => handlers.edit_file({ file: "fig.webp", edits: [{ oldText: "a", newText: "b" }] }), /only text files/);
  const res = await handlers.edit_file({
    file: "sections/intro.tex",
    edits: [{ oldText: "hello world\nline 3", newText: "hi world\nline 3" }],
  });
  assert.equal(res.file, "sections/intro.tex");
  assert.equal(saved, "line 1\r\nhi world\r\nline 3\r\n");
});

test("agent read_file and pdf_text reject inverted ranges", async () => {
  mockIPC((cmd) => {
    if (cmd === "read_text") return "a\nb\nc\n";
  });
  await assert.rejects(() => handlers.read_file({ file: "sections/main.tex", startLine: 3, endLine: 1 }), /endLine/);
  await assert.rejects(() => handlers.pdf_text({ fromPage: 5, toPage: 2 }), /toPage/);
});

test("agent ranges use the open editor's line index and preserve read limits, blank lines and EOF", async () => {
  const { EditorState } = await load("@codemirror/state");
  const file = baseProject.meta.mainFile;
  const text = "a\n".repeat(4096) + "x".repeat(20001) + "\n\n🦀\n";
  mockIPC((cmd) => {
    assert.equal(cmd, "read_text");
    return text;
  });
  const doc = await documents.loadDoc(baseProject.path, file);
  const requests = [
    {}, { startLine: 4097, lineNumbers: true }, { startLine: 4098, endLine: 4100 },
    { startLine: 4100, endLine: 4103 }, { startLine: 4101, endLine: 4200 },
  ];
  const read = (args) => handlers.read_file({ file, ...args });
  const expected = await Promise.all(requests.map(read));
  doc.state = EditorState.create({ doc: text });
  assert.equal(documents.isDirty(file), false);
  doc.state.doc.toString = () => assert.fail("a range read must not serialize the snapshot again");
  assert.deepEqual(await Promise.all(requests.map(read)), expected);
  assert.equal(expected[0].nextStartLine, 2001);
  assert.equal(expected[1].shortenedLines, 1);
  assert.equal(expected[2]._text, "\n🦀\n");
  doc.state = doc.state.update({ changes: { from: 0, insert: "draft\n" } }).state;
  assert.equal((await read({ startLine: 1, endLine: 1 })).unsaved, true);
});

test("agent check_file preserves diagnostic order and columns with a single pass over newlines", async () => {
  const text = "part 🧭\r\n".repeat(1200) + "end";
  let scans = 0;
  let lookbacks = 0;
  const counted = new String(text);
  counted.lastIndexOf = (needle, from) => {
    if (needle === "\n") lookbacks++;
    return text.lastIndexOf(needle, from);
  };
  counted.indexOf = (needle, from) => {
    if (needle === "\n") scans++;
    return text.indexOf(needle, from);
  };
  const offsets = [text.length - 3, 0, 5, 7, 8, 9, 9, 17, ...Array.from({ length: 100 }, (_, i) => 10000 - i)];
  mockIPC((cmd) => {
    if (cmd === "read_text") return counted;
    if (cmd === "lint") return offsets.map((from) => ({ from, to: from + 1, kind: "grammar", suggestions: [] }));
    throw Error(cmd);
  });
  const report = await handlers.check_file({ file: baseProject.meta.mainFile });
  assert.deepEqual(report.findings.map((d) => [d.line, d.column]), offsets.map((p) => {
    const lines = text.slice(0, p).split("\n");
    return [lines.length, lines.at(-1).length + 1];
  }));
  assert.ok(scans <= 1201, `scanned ${scans} line breaks for a 1201-line document`);
  assert.equal(lookbacks, new Set(report.findings.map(d => d.line)).size);
});

test("agent edit_file reports final UTF-16 line ranges for unsorted, adjacent and repeated edits", async () => {
  const file = baseProject.meta.mainFile;
  const text = "🧭abc\nabc\nabc\n";
  let saved = "";
  mockIPC((cmd, args) => {
    if (cmd === "read_text") return text;
    if (cmd === "write_text") saved = args.content;
  });
  const edits = [
    { oldText: "bc", newText: "B\nC", replaceAll: true },
    { oldText: "a", newText: "", replaceAll: true },
    { oldText: "🧭", newText: "🌍\n" },
  ];
  const result = await handlers.edit_file({ file, edits });
  assert.equal(saved, "🌍\nB\nC\nB\nC\nB\nC\n");
  assert.equal(result.totalLines, 8);
  assert.deepEqual(result.changedLines, [[1, 2], [2, 2], [2, 3], [4, 4], [4, 5], [6, 6], [6, 7]]);
  await assert.rejects(() => handlers.edit_file({ file, edits: [...edits, { oldText: "🧭ab", newText: "" }] }), /overlap/);
});

test("agent add_citation detects case-insensitive and parenthesis-delimited duplicates", async () => {
  mockIPC((cmd) => {
    if (cmd === "paper_bibtex") return "@article{einstein1905,\n  title = {Relativity}\n}";
    if (cmd === "read_text") return "@article(Einstein1905,\n  title = {Relativity}\n)\n";
    throw Error(`unexpected ${cmd}`);
  });
  const res = await handlers.add_citation({
    doi: "10.1000/relativity",
    bibFile: "refs.bib",
  });
  assert.equal(res.added, false);
  assert.equal(res.key, "einstein1905");
});

test("agent update_settings blocks recentProjects, updates, ai.baseUrl, and null/non-object nested bypasses", async () => {
  mockIPC(() => {
    throw Error("should not reach IPC");
  });
  for (const patch of [
    { recentProjects: ["C:\\evil"] },
    { updates: { checkAutomatically: false } },
    { ai: { baseUrl: "http://evil.local" } },
    { tex: null },
    { docx: null },
    { ai: null },
    { tex: "bad" },
  ]) {
    await assert.rejects(() => handlers.update_settings({ patch }), /can only be changed|cannot be set|must be an object/);
  }
});

test("agent manage_project refuses ambiguous or fuzzy trash and refuses forgetting projects inside projectsRoot", async () => {
  const projectsRoot = "C:\\Users\\demo\\VellTeX Projects";
  const projA = { path: `${projectsRoot}\\Paper`, meta: { name: "Paper" }, exists: true, modified: 1 };
  const projB = { path: "D:\\Archive\\Paper", meta: { name: "Paper" }, exists: true, modified: 2 };
  const projC = { path: "D:\\Work\\MyPaperDraft", meta: { name: "MyPaperDraft" }, exists: true, modified: 3 };
  mockIPC((cmd) => {
    if (cmd === "list_projects") return [projA, projB, projC];
    if (cmd === "env_info") return { projectsRoot };
    throw Error(`unexpected ${cmd}`);
  });
  useStore.setState({ env: { projectsRoot } });
  await assert.rejects(() => handlers.manage_project({ action: "trash", project: "Paper" }), /multiple projects/i);
  await assert.rejects(() => handlers.manage_project({ action: "trash", project: "PaperDraft" }), /no project named/i);
  await assert.rejects(() => handlers.manage_project({ action: "forget", project: projA.path }), /lives inside your Projects folder/);
});

test("agent project_settings and create_project treat null optional args as omitted, and show_folder accepts dot", async () => {
  let openedArgs = null;
  mockIPC((cmd, args) => {
    if (cmd === "update_project_meta") return { ...useStore.getState().project, meta: args.meta };
    if (cmd === "open_folder") {
      openedArgs = args;
      return undefined;
    }
    throw Error(`unexpected ${cmd}`);
  });
  const meta = await handlers.project_settings({ engine: null, bibTool: null, spellLanguage: null });
  assert.equal(meta.engine, "pdflatex");
  const shown = await handlers.show_folder({ folder: "." });
  assert.equal(shown.opened, "C:\\Projects\\Paper");
  assert.deepEqual(openedArgs, { path: "C:\\Projects\\Paper", within: "C:\\Projects\\Paper" });
});

test("agent update_settings validates language codes against system and LANGUAGES", async () => {
  mockIPC((cmd, args) => {
    if (cmd === "patch_settings") return { ...useStore.getState().settings, ...args.patch };
    throw Error(`unexpected ${cmd}`);
  });
  await assert.rejects(() => handlers.update_settings({ patch: { language: "zh" } }), /Invalid language/);
  await assert.rejects(() => handlers.update_settings({ patch: { language: "klingon" } }), /Invalid language/);
  const ok1 = await handlers.update_settings({ patch: { language: "zh-CN" } });
  assert.equal(ok1.language, "zh-CN");
  const ok2 = await handlers.update_settings({ patch: { language: "system" } });
  assert.equal(ok2.language, "system");
});

test("agent collab tools reject viewer git mutations, empty permission patches, and preserve renew+role invite link", async () => {
  const collab = await load("/src/collab.ts");
  const Y = await import("yjs");
  const baseStatus = {
    root: "C:\\Projects\\Paper",
    shareId: "abc",
    projectName: "Paper",
    myName: "Host",
    myId: "id-host",
    myRole: "host",
    myPerms: { invite: true, remove: true, roles: true },
    hostId: "id-host",
    hostName: "Host",
    mode: "mesh",
    relay: "public",
    link: { state: "online" },
    peersOnline: 1,
    members: [
      { id: "id-host", shortId: "id-host", name: "Host", role: "host", perms: { invite: true, remove: true, roles: true }, online: true, added: 0 },
      { id: "id-co", shortId: "id-co", name: "Co", role: "coHost", perms: { invite: true, remove: false, roles: false }, online: true, added: 0 },
    ],
    viewerPerms: { activity: true, members: true },
    canSeeActivity: true,
    pendingDeletions: [],
    keyExchange: "X25519MLKEM768",
    keyEpoch: 1,
    rosterVersion: 2,
    port: null,
  };
  let status = { ...baseStatus };
  const doc = new Y.Doc();
  doc.getMap("files").set("main.tex", new Y.Text("hello"));
  const stateB64 = Buffer.from(Y.encodeStateAsUpdate(doc)).toString("base64");
  mockIPC((cmd, args) => {
    if (cmd.startsWith("plugin:event|")) return 0;
    if (cmd === "collab_resume") return status;
    if (cmd === "collab_state") return stateB64;
    if (cmd === "collab_activity") return [];
    if (cmd === "collab_awareness") return undefined;
    if (cmd === "collab_renew_invites") return status;
    if (cmd === "collab_invite") return `velltex-collab:fresh-${args.role}`;
    if (cmd === "git_action") return "ok";
    throw Error(`unexpected ${cmd}`);
  });
  await collab.attachCollab("C:\\Projects\\Paper", { filesWritten() {}, remoteEdit() {}, readOnlyChanged() {}, wiped() {}, notShared() {} });
  try {
    // collab_invite({ renew: true, role: "editor" }) returns the new invite link (not overwritten by status.link).
    const inv = await handlers.collab_invite({ renew: true, role: "editor" });
    assert.equal(inv.renewed, true);
    assert.equal(inv.link, "velltex-collab:fresh-editor");
    // Empty permission objects must be rejected instead of bumping the roster version.
    await assert.rejects(() => handlers.collab_member({ member: "Co", action: "set_permissions", permissions: {} }), /at least one boolean/);
    await assert.rejects(() => handlers.collab_settings({ readOnlyMembersSee: {} }), /at least one boolean/);
    // Read-only viewer must be refused on mutating git actions.
    status = { ...baseStatus, myRole: "viewer", myPerms: { invite: false, remove: false, roles: false } };
    collab.setStatus(status);
    await assert.rejects(() => handlers.git({ action: "commit", message: "x" }), /read-only/i);
    await assert.rejects(() => handlers.git({ action: "init" }), /read-only/i);
  } finally {
    collab.detachCollab();
  }
});
