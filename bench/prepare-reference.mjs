// Create a disposable source tree for the reference side of docs/PERFORMANCE.md.
// Only tests, examples and standalone drivers are added. No Git worktree is created.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { constants, copyFileSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const root = join(import.meta.dirname, "..");
const revision = "6b7e8833c1d44fcbcf68173a803f94a3bb6f6860";
const archive = execFileSync("git", ["--no-optional-locks", "archive", "--format=tar", revision], {
  cwd: root, maxBuffer: 128 * 1024 * 1024, windowsHide: true,
});
const out = mkdtempSync(join(tmpdir(), "vt-reference-"));
execFileSync("tar", ["-xf", "-"], { cwd: out, input: archive, windowsHide: true });
for (const path of [
  "bench/frontend.mjs", "bench/verify-frontend.mjs",
  "src-tauri/examples/profile.rs", "src-tauri/crates/texlog/examples/sync_profile.rs",
]) {
  const dest = join(out, path);
  mkdirSync(dirname(dest), { recursive: true });
  copyFileSync(join(root, path), dest, constants.COPYFILE_EXCL);
}

const source = (dir, path) => readFileSync(join(dir, path), "utf8").replaceAll("\r\n", "\n");
function section(text, start, stop) {
  const a = text.indexOf(start);
  const b = text.indexOf(stop, a + start.length);
  assert(a >= 0 && b > a && a === text.lastIndexOf(start), "Expected one section starting with " + start);
  return text.slice(a, b);
}

const ai = "src-tauri/src/ai.rs";
const tex = "src-tauri/src/tex/build.rs";
const lint = "src-tauri/crates/lint/src/tests.rs";
for (const path of [ai, tex]) {
  const original = source(out, path);
  const measured = source(root, path);
  const marker = "mod tests {\n    use super::*;";
  assert(original.includes("#[cfg(test)]\n" + marker));
  const fixture = name => section(measured, "    fn " + name + "(", "\n    }\n") + "\n    }\n";
  const ignored = "    #[test]\n    #[ignore]\n";
  let extra;
  if (path === ai) {
    // Exercise the original inline event loop with the same chunks and callback.
    const loop = section(original, "                buf.extend_from_slice(&chunk);",
      "            }\n            changed = cancel.changed()")
      .replace("(&buf)", "(buf)").replace("(&chunk)", "(chunk)").replace("&mut on_event", "on_event");
    assert(loop.includes("buf.drain(..pos + sep_len);"));
    extra = "    fn push_sse_chunk<F>(buf: &mut Vec<u8>, chunk: &[u8], on_event: &mut F) -> anyhow::Result<()>\n" +
      "    where F: FnMut(&str) -> anyhow::Result<()> {\n" + loop + "        Ok(())\n    }\n\n" +
      ignored + fixture("profile_sse_chunks");
  } else {
    extra = fixture("test_distro") + "\n" + ignored + fixture("profile_preamble_signature");
  }
  writeFileSync(join(out, path), original.replace(marker, () => marker + "\n\n" + extra));
}
const bib = section(source(root, lint), "fn perf_bibliography(", "\n}\n");
writeFileSync(join(out, lint), source(out, lint) + "\n#[test]\n#[ignore]\n" + bib + "\n}\n");
console.log(out);
