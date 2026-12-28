// Inspect the disposable tree left by collab::tests::load_many_files_and_members.
// Check the intended edits as well as equality between peers after the restart.
// node bench/verify-shares.mjs TEMP/vt-collab-e2e-PID/load [TEXT FIGURES]
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, lstatSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import { basename, dirname, join } from "node:path";

const [folder, texts = "600", figures = "60"] = process.argv.slice(2);
const n = Number(texts), count = Number(figures);
assert(Number.isSafeInteger(n) && n >= 50 && Number.isSafeInteger(count) && count >= 15);
const root = realpathSync(folder);
assert(basename(root) === "load" && /^vt-collab-e2e-\d+$/.test(basename(dirname(root))));
const peer = name => join(root, name, "Thesis");
const writers = ["Ann", "Editor0", "Editor1", "Editor2", "Editor3"];
const digest = bytes => createHash("sha256").update(bytes).digest("hex");
const pad = (value, width) => String(value).padStart(width, "0");

// Match the Rust fixture's wrapping 32-bit arithmetic, independent of the files on disk.
function blob(seed, size) {
  const bytes = Buffer.alloc(size);
  let x = (Math.imul(seed, 2654435761) + 1) | 0;
  for (let i = 0; i < size; i++) {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    bytes[i] = x;
  }
  return digest(bytes);
}

function inventory(dir) {
  const files = new Map();
  function visit(path, prefix) {
    assert(lstatSync(path).isDirectory());
    for (const entry of readdirSync(path, { withFileTypes: true })) {
      const name = prefix + entry.name;
      if (name === ".velltex" || name === "main.aux") continue;
      const child = join(path, entry.name);
      if (entry.isDirectory()) visit(child, name + "/");
      else {
        assert(entry.isFile());
        files.set(name, digest(readFileSync(child)));
      }
    }
  }
  assert(lstatSync(dirname(dir)).isDirectory());
  visit(dir, "");
  return files;
}

const host = inventory(peer("host"));
assert.equal(readFileSync(join(peer("host"), "main.aux"), "utf8"), "build file, not shared");
const main = readFileSync(join(peer("host"), "main.tex"), "utf8");
const initial = "\\documentclass{article}\n\\begin{document}\nHello.\n\\end{document}\n";
assert(main.startsWith(initial) && main.endsWith("\n"));
// The merge can interleave whole lines from different authors.
const typed = main.slice(initial.length, -1).split("\n");
assert.equal(typed.length, 150);
const expected = new Map([["main.tex", digest(main)], ["notes.tex", digest("After the restart.\n")]]);
for (const [w, name] of writers.entries()) {
  const lines = typed.filter(l => l.startsWith("% " + name + " "));
  assert.deepEqual(lines, Array.from({ length: 30 }, (_, i) => "% " + name + " typed line " + i));
  for (let j = 0; j < 5; j++) expected.set("new/" + name + "-" + j + ".tex", digest("New file " + j + " by " + name + ".\n"));
  expected.set("fig/" + name + "-new.png", blob(5000 + w, 1024 * 1024));
}
for (let i = 0; i < n; i++) {
  let contents = "";
  for (let j = 0; j < 60; j++) contents += "Section " + i + ", line " + j + ": the quick brown fox jumps over the lazy dog.\n";
  if (i < 50) contents += "Added by " + writers[Math.floor(i / 10)] + " in an external editor.\n";
  const path = "chapters/ch" + pad(Math.floor(i / 40), 2) + "/sec" + pad(i, 3) + ".tex";
  expected.set(path, digest(contents));
}
// Each of the five writers removes three distinct figures.
for (let i = 15; i < count; i++) expected.set("fig/plot" + pad(i, 2) + ".png", blob(i, 200 * 1024));
for (let i = 0; i < 4; i++) expected.set("fig/scan" + i + ".pdf", blob(1000 + i, 8 * 1024 * 1024));
expected.set("data/raw.bin", blob(7, 40 * 1024 * 1024));

function delta(want, got) {
  return {
    missing: [...want.keys()].filter(k => !got.has(k)).sort(),
    changed: [...want.keys()].filter(k => got.has(k) && want.get(k) !== got.get(k)).sort(),
    extra: [...got.keys()].filter(k => !want.has(k)).sort(),
  };
}
const mismatch = delta(expected, host);
const differingPeers = {};
for (let i = 0; i < 6; i++) {
  const id = "m" + i;
  const diff = delta(host, inventory(peer(id)));
  assert(!existsSync(join(peer(id), "main.aux")), "Unshared build file copied to " + id);
  if (Object.values(diff).some(list => list.length)) differingPeers[id] = diff;
}
console.log(JSON.stringify({
  expectedFiles: expected.size, hostFiles: host.size, participants: 7, typedLines: typed.length,
  hostDigest: digest(JSON.stringify([...host].sort())), mismatch, differingPeers,
}));
assert.deepEqual(differingPeers, {}, "Peers differ after restart");
assert.deepEqual(mismatch, { missing: [], changed: [], extra: [] }, "Final files differ from scripted changes");
