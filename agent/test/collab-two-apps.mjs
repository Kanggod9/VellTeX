// Live collaboration between two VellTeX windows, driven through the agent CLI: the Rust test
// `collab::tests::two_apps_setup` sets up a host and a member (each in its own test profile), then
// each window opens its copy of the project and types through its editor; the other window's folder
// must get it. CI runs it on Linux (under Xvfb) and macOS.
//
//   node agent/test/collab-two-apps.mjs <velltex executable> <velltex_core lib test binary> [--keep]
//
// The test binary is what `cargo test --lib --no-run` builds (its path is in the JSON output of
// `cargo test --lib --no-run --message-format=json`). Exits 1 if any check fails.
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, existsSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const [exe, testBin] = process.argv.slice(2);
const keep = process.argv.includes("--keep");
if (!exe || !testBin) {
  console.error("usage: node agent/test/collab-two-apps.mjs <velltex executable> <velltex_core lib test binary> [--keep]");
  process.exit(2);
}
const dir = mkdtempSync(join(tmpdir(), "vt-collab-two-"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
function check(name, ok, detail = "") {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail ? ` (${detail})` : ""}`);
  if (!ok) failed++;
}

/** A test profile of its own for each window (settings, data, agent connection). */
function profile(name) {
  const p = join(dir, name);
  mkdirSync(join(p, "config"), { recursive: true });
  writeFileSync(join(p, "config", "settings.json"), JSON.stringify({ projectsRoot: join(dir, `${name}-projects`), language: "en" }));
  return {
    VELLTEX_TEST_PROFILE: p,
    VELLTEX_AGENT_DIR: join(p, "agent"),
    ...(process.platform === "win32" ? { WEBVIEW2_USER_DATA_FOLDER: join(p, "webview2") } : {}),
  };
}
const A = profile("A");
const B = profile("B");

function setup(role, env) {
  return new Promise((resolve, reject) => {
    const c = spawn(testBin, ["collab::tests::two_apps_setup", "--ignored", "--exact", "--nocapture"], {
      env: { ...process.env, ...env, VT_CI_ROLE: role, VT_CI_DIR: dir },
      stdio: "inherit",
    });
    c.on("error", reject);
    c.on("exit", (code) => (code === 0 ? resolve() : reject(new Error(`${role} setup exited with ${code}`))));
  });
}

const apps = [];
function launch(env) {
  const c = spawn(exe, [], { env: { ...process.env, ...env }, stdio: "ignore" });
  apps.push(c);
}
// --no-launch: a call made before a window is ready must not start a second VellTeX on its profile.
function agent(env, tool, args = {}) {
  return execFileSync(exe, ["agent", "call", tool, JSON.stringify(args), "--no-launch"], { env: { ...process.env, ...env }, encoding: "utf8", timeout: 120_000 });
}
async function until(what, fn, ms = 90_000) {
  const t0 = Date.now();
  for (;;) {
    const dead = apps.find((c) => c.exitCode !== null || c.signalCode !== null);
    if (dead) throw new Error(`app exited early (${dead.exitCode ?? dead.signalCode}) while waiting for: ${what}`);
    try {
      if (fn()) return ((Date.now() - t0) / 1000).toFixed(2);
    } catch {
      // not yet
    }
    if (Date.now() - t0 > ms) throw new Error(`timed out: ${what}`);
    await sleep(250);
  }
}
const read = (p) => (existsSync(p) ? readFileSync(p, "utf8") : "");

try {
  await Promise.all([setup("host", A), setup("member", B)]);
  const hostRoot = read(join(dir, "host-root.txt"));
  const memberRoot = read(join(dir, "member-root.txt"));
  check("a host and a member are set up", !!hostRoot && !!memberRoot);

  launch(A);
  launch(B);
  for (const env of [A, B]) await until("the window is ready", () => (agent(env, "get_state"), true), 180_000);
  agent(A, "open_project", { path: hostRoot });
  agent(B, "open_project", { path: memberRoot });
  // Wait until both windows have resumed live collaboration and connected to each other.
  await until("both windows are online in collab_status", () => {
    const a = JSON.parse(agent(A, "collab_status", {}));
    const b = JSON.parse(agent(B, "collab_status", {}));
    return a.shared === true && b.shared === true && a.membersOnline >= 1 && b.membersOnline >= 1;
  }, 60_000);

  agent(A, "open_file", { file: "main.tex", line: 1, column: 1 });
  agent(A, "insert_text", { text: "% Typed in window A.\n" });
  let s = await until("B's folder gets A's line", () => read(join(memberRoot, "main.tex")).includes("% Typed in window A."));
  check("a line typed in window A reaches B's folder", true, `${s} s`);

  agent(B, "open_file", { file: "main.tex", line: 1, column: 1 });
  agent(B, "insert_text", { text: "% Typed in window B.\n" });
  s = await until("A's folder gets B's line", () => read(join(hostRoot, "main.tex")).includes("% Typed in window B."));
  check("a line typed in window B reaches A's folder", true, `${s} s`);
  s = await until("window A's editor shows B's line", () => agent(A, "read_file", { file: "main.tex" }).includes("% Typed in window B."));
  check("window A's editor shows B's line", true, `${s} s`);

  writeFileSync(join(hostRoot, "added.tex"), "Saved by another program.\n");
  s = await until("B gets the new file", () => read(join(memberRoot, "added.tex")) === "Saved by another program.\n");
  check("a file saved by another program in A's folder reaches B", true, `${s} s`);

  await until("both folders agree", () => read(join(hostRoot, "main.tex")) === read(join(memberRoot, "main.tex")), 30_000)
    .then(() => check("both folders hold the same main.tex", true), () => check("both folders hold the same main.tex", false));

  // The agent tools of live collaboration.
  const json = (text) => JSON.parse(text);
  const stA = json(agent(A, "collab_status", {}));
  const stB = json(agent(B, "collab_status", {}));
  check("collab_status: A is the host, B a member", stA.shared === true && stA.me?.role === "host" && stB.me?.role === "editor", `${stA.me?.role} / ${stB.me?.role}`);
  const memberB = Array.isArray(stA.members) ? stA.members.find((m) => !m.me) : null;
  check("collab_status lists the other member", !!memberB, JSON.stringify(stA.members));

  // An agent edit to a shared file in a background tab goes into the shared document.
  agent(A, "open_file", { file: "added.tex" });
  agent(A, "edit_file", { file: "main.tex", edits: [{ oldText: "% Typed in window A.", newText: "% Typed in window A, then edited by an agent." }] });
  s = await until("B gets A's agent edit", () => read(join(memberRoot, "main.tex")).includes("then edited by an agent"));
  check("an agent edit to a background tab in A reaches B's folder", true, `${s} s`);
  const un = json(agent(A, "undo", { file: "main.tex" }));
  s = await until("B sees the undo", () => !read(join(memberRoot, "main.tex")).includes("then edited by an agent"));
  check("undo of that edit reaches B too", un.undone === 1 && un.shared === true, `${s} s`);

  s = await until("B's get_state shows A in added.tex", () => json(agent(B, "get_state")).collab?.others?.some((o) => o.openFile === "added.tex"));
  check("get_state shows which file the collaborator has open", true, `${s} s`);
  agent(B, "open_file", { file: "added.tex" });
  s = await until("A's collab_status shows B in added.tex", () => json(agent(A, "collab_status", {})).members?.some((m) => !m.me && m.openFile === "added.tex"), 30_000);
  check("collab_status shows which file each member has open", true, `${s} s`);

  // Read-only members are refused clearly, and can edit again when made editors.
  if (memberB) {
    agent(A, "collab_member", { member: memberB.id, action: "set_role", role: "viewer" });
    await until("B becomes read-only", () => json(agent(B, "collab_status", {})).readOnly === true);
    let refused = "";
    try {
      agent(B, "write_file", { file: "viewer.tex", content: "x\n" });
    } catch (e) {
      refused = String(e.stderr ?? e.message);
    }
    check("a read-only member's write_file is refused", /read-only/.test(refused), refused.trim().slice(0, 120));
    agent(A, "collab_member", { member: memberB.id, action: "set_role", role: "editor" });
    await until("B can edit again", () => json(agent(B, "collab_status", {})).readOnly === false);
    check("the member is an editor again", true);
  }
  const inv = json(agent(A, "collab_invite", { role: "viewer" }));
  check("collab_invite makes an invite link", typeof inv.link === "string" && inv.link.startsWith("velltex-collab:"));
} catch (e) {
  check("run", false, e.message);
} finally {
  // Close both windows (and make sure they are gone before the folder is deleted).
  await Promise.all(apps.map((c) => new Promise((resolve) => {
    if (c.exitCode !== null || c.signalCode !== null) return resolve();
    if (process.platform === "win32" && c.pid) {
      try { execFileSync("taskkill", ["/T", "/F", "/PID", String(c.pid)], { stdio: "ignore" }); } catch {}
    }
    const force = setTimeout(() => { try { c.kill("SIGKILL"); } catch {} resolve(); }, 10_000);
    c.on("exit", () => { clearTimeout(force); resolve(); });
    try { c.kill(); } catch { clearTimeout(force); resolve(); }
  })));
  if (keep) console.log(`kept ${dir}`);
  else {
    try {
      rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 250 });
    } catch (e) {
      console.warn(`cleanup warning: ${e.message}`);
    }
  }
}
process.exit(failed ? 1 : 0);
