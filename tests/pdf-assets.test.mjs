import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { build, createServer } from "vite";

const maps = dirname(fileURLToPath(import.meta.resolve("pdfjs-dist/cmaps/LICENSE")));

test("the production PDF reader ships the original packed CMaps and their license", async () => {
  // Run the project's production plugin in memory without replacing dist.
  const result = await build({
    logLevel: "silent",
    build: {
      write: false, minify: false,
      rolldownOptions: { input: "src/pdf/document.ts" },
    },
  });
  const all = (Array.isArray(result) ? result : [result]).flatMap(r => r.output);
  const output = all.filter(a => a.type === "asset" && a.fileName.startsWith("pdf-cmaps/"));
  const names = readdirSync(maps).filter(n => n.endsWith(".bcmap") || n === "LICENSE").sort();
  assert(names.includes("LICENSE") && names.includes("Adobe-GB1-UCS2.bcmap"));
  assert.deepEqual(output.map(a => a.fileName.slice("pdf-cmaps/".length)).sort(), names);
  for (const a of output) {
    assert.deepEqual(Buffer.from(a.source), readFileSync(join(maps, a.fileName.slice("pdf-cmaps/".length))));
  }
});

test("the development worker resolves adjacent packed CMaps", async () => {
  const server = await createServer({
    logLevel: "silent",
    server: { middlewareMode: true, hmr: false, watch: null, ws: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    // Vite uses /@fs/ for a hoisted installation. Follow the reader's real
    // import through Vite instead of assuming a particular dependency root.
    const reader = await server.transformRequest("/src/pdf/document.ts");
    const id = reader.code.match(/["']([^"']*pdf\.worker\.min\.mjs[^"']*)["']/)?.[1];
    assert(id, "PDF reader has no worker import");
    const worker = await server.transformRequest(id);
    const src = worker.code.match(/export default\s+["']([^"']+)["']/)?.[1];
    assert(src, "Vite did not expose the development worker");
    const url = new URL("../cmaps/Adobe-GB1-UCS2.bcmap", new URL(src, "http://localhost:1420/"));
    assert.equal(url.origin, "http://localhost:1420");
    const resolved = await server.environments.client.pluginContainer.resolveId(decodeURI(url.pathname));
    assert(resolved, "Could not resolve the adjacent CMap");
    assert.deepEqual(readFileSync(resolved.id), readFileSync(join(maps, "Adobe-GB1-UCS2.bcmap")));
  } finally {
    await server.close();
  }
});
