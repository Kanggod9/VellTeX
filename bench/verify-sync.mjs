// Isolate the SyncTeX readers from the path encoding chosen by an installed TeX engine.
// node bench/verify-sync.mjs REFERENCE_SYNC_PROFILE CANDIDATE_SYNC_PROFILE
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative } from "node:path";
import { gzipSync } from "node:zlib";

const probes = process.argv.slice(2).map(file => realpathSync(file));
assert.equal(probes.length, 2, "Supply two sync_profile executables");
assert.notEqual(probes[0], probes[1], "Supply the reference and the candidate separately");

const cases = [
  ["article", "main", "part"],
  ["Folder with spaces", "main file", "part one"],
  ["Café", "main", "part"],
  ["论文", "main", "part"],
  ["latin-main", "résumé", "part"],
  ["han-main", "初稿", "part"],
  ["chapter-name", "main", "章节"],
  ["项目目录/test", "main", "part"],
];

function makeMap(inputs) {
  const records = [
    "SyncTeX Version:1", "Input:1:" + inputs[0], "Input:2:" + inputs[1],
    "Output:pdf", "Magnification:1000", "Unit:1", "X Offset:0", "Y Offset:0", "Content:",
  ];
  for (const page of [1, 2]) {
    records.push("{" + page, "[" + page + ",1:4736286,6578176:30000000,40000000,0",
      "(" + page + ",1:4736286,6578176:20000000,655360,0", "g" + page + ",1:5000000,6578176",
      "k" + page + ",1:9000000,6578176:10000", ")", "]", "}" + page);
  }
  return Buffer.from([...records, "Postamble:", "Count:8", "Post scriptum:", ""].join("\n"), "utf8");
}

function check(root, files, map) {
  const [before, after] = probes.map(probe => execFileSync(probe, [map, root], {
    cwd: root, windowsHide: true, timeout: 30000, stdio: ["ignore", "pipe", "pipe"],
  }));
  assert(before.equals(after), "Coordinates or inverse locations changed in " + map);
  const [boxes, locations] = JSON.parse(after);
  // sync_profile sorts the inputs and queries line 1, then the line after EOF.
  const order = [...files].sort().flatMap(name => [name, name]);
  assert.equal(boxes.length, order.length);
  assert.equal(locations.length, order.length);
  for (const [i, file] of order.entries()) {
    assert.equal(boxes[i][0].page, files.indexOf(file) + 1);
    assert.equal(locations[i].line, 1);
    assert.equal(relative(root, locations[i].file).replaceAll("\\", "/"), file);
  }
  return after;
}

const parent = realpathSync(tmpdir());
const folder = mkdtempSync(join(parent, "vt-sync-"));
let checked = 0;
try {
  for (const [project, main, part] of cases) {
    const root = join(folder, project);
    mkdirSync(join(root, "parts"), { recursive: true });
    const files = [main + ".tex", "parts/" + part + ".tex"];
    for (const file of files) writeFileSync(join(root, file), "Hello.\n", { flag: "wx" });
    let expected;
    for (const absolute of [false, true]) {
      const data = makeMap(files.map(file => absolute ? join(root, file).replaceAll("\\", "/") : "./" + file));
      for (const packed of [false, true]) {
        const map = join(root, (absolute ? "abs" : "rel") + (packed ? ".synctex.gz" : ".synctex"));
        writeFileSync(map, packed ? gzipSync(data) : data, { flag: "wx" });
        const output = check(root, files, map);
        expected ??= output;
        assert(expected.equals(output), "Compression or absolute paths changed the result in " + map);
        checked++;
      }
    }
  }
  assert.equal(checked, 32);
  console.log("Matched 32 UTF-8 maps, 128 forward and 128 inverse lookups.");
} finally {
  const owned = realpathSync(folder);
  assert(owned === folder && dirname(owned) === parent && /^vt-sync-[a-z0-9]{6}$/i.test(basename(owned)));
  rmSync(owned, { recursive: true, maxRetries: 3 });
}
