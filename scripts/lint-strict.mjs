// Strict static linter & cross-layer contract checker for VellTeX.
// Runs alongside `tsc --noEmit` via `npm run lint` and in CI.
// Checks:
//  1. Valid JSON across config, protocol, examples, and templates.
//  2. Version parity across package.json, tauri.conf.json, and all workspace Cargo.toml files,
//     and a sound updater configuration (release public key, https endpoint, signed versions).
//  3. Strict validation of agent/protocol/tools.json (names, groups, plain JSON Schema, annotations)
//     and 1-to-1 parity with agent/webview/handlers.ts.
//  4. Every invoke("...") call in src/ and agent/webview/ matches a registered Tauri command in main.rs,
//     and every Tauri plugin function used in src/ is granted by src-tauri/capabilities.
//  5. Static security & cross-platform anti-pattern rules across TS/TSX and Rust sources.
//  6. Interface translations: every text used with t/tn/tx/tk is in every catalog under src/i18n/locales,
//     with the same {placeholders} and the plural forms each language needs, no stale texts, and the
//     catalogs match the LANGUAGES list in src/i18n/index.ts.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { catalogs, checkCatalogs, collectKeys } from "./i18n-keys.mjs";
import { parsePublicKey } from "./updater-manifest.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const errors = [];

function fail(category, message) {
  errors.push(`[${category}] ${message}`);
}

function readUtf8(relPath) {
  return readFileSync(join(root, relPath), "utf8");
}

function walkFiles(relDir, exts) {
  const out = [];
  const start = join(root, relDir);
  function visit(dir) {
    for (const entry of readdirSync(dir)) {
      if (entry === "node_modules" || entry === "target" || entry === "dist" || entry === ".git") continue;
      const full = join(dir, entry);
      const st = statSync(full);
      if (st.isDirectory()) visit(full);
      else if (exts.some((ext) => entry.endsWith(ext))) out.push(relative(root, full).replace(/\\/g, "/"));
    }
  }
  visit(start);
  return out.sort();
}

// 1. Valid JSON across project metadata, protocol, examples, and templates.
const jsonFiles = [
  "package.json",
  "tsconfig.json",
  "src-tauri/tauri.conf.json",
  "agent/protocol/tools.json",
  ...walkFiles("agent/examples", [".json"]),
  ...walkFiles("templates", [".json"]),
];
const parsedJson = new Map();
for (const file of jsonFiles) {
  try {
    parsedJson.set(file, JSON.parse(readUtf8(file)));
  } catch (err) {
    fail("json", `${file}: invalid JSON (${err.message})`);
  }
}

// 2. Version parity across JS, Tauri, and every Rust workspace crate.
const pkgVersion = parsedJson.get("package.json")?.version;
const tauriVersion = parsedJson.get("src-tauri/tauri.conf.json")?.version;
if (!pkgVersion) fail("version", "package.json is missing version");
if (tauriVersion !== pkgVersion) {
  fail("version", `src-tauri/tauri.conf.json version (${tauriVersion}) != package.json (${pkgVersion})`);
}
const cargoTomls = [
  "src-tauri/Cargo.toml",
  "src-tauri/crates/texlog/Cargo.toml",
  "src-tauri/crates/lint/Cargo.toml",
  "src-tauri/crates/docx/Cargo.toml",
  "agent/bridge/Cargo.toml",
];
for (const toml of cargoTomls) {
  const text = readUtf8(toml);
  const pkgSection = text.split(/^\[package\]/m)[1]?.split(/^\[/m)[0] ?? "";
  const match = /^\s*version\s*=\s*"([^"]+)"/m.exec(pkgSection);
  if (!match) fail("version", `${toml}: missing [package] version`);
  else if (match[1] !== pkgVersion) fail("version", `${toml} version (${match[1]}) != package.json (${pkgVersion})`);
}

// 2b. In-app updates: a real release public key, an https endpoint, signed artifacts and signed versions.
const tauriConf = parsedJson.get("src-tauri/tauri.conf.json");
const updaterConf = tauriConf?.plugins?.updater;
if (!updaterConf) fail("updater", "src-tauri/tauri.conf.json: plugins.updater is missing");
else {
  try {
    parsePublicKey(updaterConf.pubkey ?? "");
  } catch (err) {
    fail("updater", `plugins.updater.pubkey: ${err.message}`);
  }
  if (!Array.isArray(updaterConf.endpoints) || !updaterConf.endpoints.length || !updaterConf.endpoints.every((u) => typeof u === "string" && u.startsWith("https://"))) {
    fail("updater", "plugins.updater.endpoints must be https URLs");
  }
  if (updaterConf.requireSignedVersion !== true) fail("updater", "plugins.updater.requireSignedVersion must be true");
  if (updaterConf.dangerousInsecureTransportProtocol || updaterConf.dangerousAcceptInvalidCerts || updaterConf.dangerousAcceptInvalidHostnames) {
    fail("updater", "plugins.updater must not turn on dangerous* options");
  }
  if (tauriConf?.bundle?.createUpdaterArtifacts !== true) fail("updater", "bundle.createUpdaterArtifacts must be true");
}

// 3. Agent protocol schema validation and 1-to-1 parity with webview handlers.
const protocol = parsedJson.get("agent/protocol/tools.json");
if (protocol) {
  const groups = new Set(Object.keys(protocol.groups ?? {}));
  const seenTools = new Set();
  const forbiddenSchemaKeys = new Set(["$ref", "oneOf", "anyOf", "allOf"]);

  function checkSchema(toolName, node, path) {
    if (!node || typeof node !== "object") return;
    for (const key of Object.keys(node)) {
      if (forbiddenSchemaKeys.has(key)) {
        fail("schema", `${toolName} (${path}): forbidden JSON Schema keyword "${key}"`);
      }
    }
    if (node.type === "object" && node.properties && typeof node.properties === "object") {
      if (Array.isArray(node.required)) {
        for (const req of node.required) {
          if (!(req in node.properties)) {
            fail("schema", `${toolName} (${path}): required property "${req}" not declared in properties`);
          }
        }
      }
      for (const [prop, sub] of Object.entries(node.properties)) {
        checkSchema(toolName, sub, `${path}.${prop}`);
      }
    }
    if (node.type === "array" && node.items) {
      checkSchema(toolName, node.items, `${path}[]`);
    }
  }

  for (const tool of protocol.tools ?? []) {
    if (!/^[a-z0-9_]{1,64}$/.test(tool.name ?? "")) {
      fail("protocol", `invalid tool name: ${JSON.stringify(tool.name)}`);
    }
    if (seenTools.has(tool.name)) fail("protocol", `duplicate tool name: ${tool.name}`);
    seenTools.add(tool.name);
    if (!groups.has(tool.group)) fail("protocol", `${tool.name}: unknown group "${tool.group}"`);
    if (!tool.title || !tool.description) fail("protocol", `${tool.name}: missing title or description`);
    if (tool.inputSchema?.type !== "object") fail("protocol", `${tool.name}: inputSchema.type must be "object"`);
    checkSchema(tool.name, tool.inputSchema, "inputSchema");
    if (!tool.annotations || typeof tool.annotations !== "object") {
      fail("protocol", `${tool.name}: missing annotations object`);
    }
  }

  // Extract handler keys from `export const handlers: Record<string, Handler> = { ... };`.
  const handlersSrc = readUtf8("agent/webview/handlers.ts");
  const handlersBlock = /export const handlers:\s*Record<string,\s*Handler>\s*=\s*\{([\s\S]*)\n\};\s*$/m.exec(handlersSrc);
  if (!handlersBlock) {
    fail("protocol", "could not locate `export const handlers` block in agent/webview/handlers.ts");
  } else {
    const handlerNames = new Set();
    for (const match of handlersBlock[1].matchAll(/^  (?:async\s+)?([a-z0-9_]+)\s*\(/gm)) {
      handlerNames.add(match[1]);
    }
    for (const name of seenTools) {
      if (!handlerNames.has(name)) fail("protocol", `tool "${name}" in tools.json has no handler in agent/webview/handlers.ts`);
    }
    for (const name of handlerNames) {
      if (!seenTools.has(name)) fail("protocol", `handler "${name}" in agent/webview/handlers.ts is not declared in tools.json`);
    }
  }
}

// 4. Every Tauri invoke("...") call in src/ and agent/webview/ must match generate_handler![] in main.rs.
const mainRs = readUtf8("src-tauri/src/main.rs");
const registryMatch = /generate_handler!\[([\s\S]*?)\]/.exec(mainRs);
if (!registryMatch) {
  fail("ipc", "could not locate tauri::generate_handler![] in src-tauri/src/main.rs");
} else {
  const registered = new Set(
    registryMatch[1]
      .split(",")
      .map((s) => s.trim())
      .filter((s) => s && !s.startsWith("//"))
      .map((s) => s.split("::").at(-1)),
  );
  const tsFiles = [...walkFiles("src", [".ts", ".tsx"]), ...walkFiles("agent/webview", [".ts", ".tsx"])];
  for (const file of tsFiles) {
    const text = readUtf8(file);
    for (const match of text.matchAll(/\binvoke(?:<[^>]*>)?\(\s*"([a-z0-9_]+)"/g)) {
      const cmd = match[1];
      if (!registered.has(cmd)) {
        fail("ipc", `${file}: invoke("${cmd}") is not registered in src-tauri/src/main.rs`);
      }
    }
  }
}

// 4b. Every plugin function the window calls must be granted by src-tauri/capabilities: a missing
// permission only shows up when someone clicks ("Command plugin:opener|open_path not allowed by ACL").
// For each plugin: the permission each function needs and what the plugin's `:default` set grants.
const PLUGIN_PERMISSIONS = {
  "@tauri-apps/plugin-opener": {
    plugin: "opener",
    defaults: ["allow-open-url", "allow-reveal-item-in-dir", "allow-default-urls"],
    needs: { openUrl: "allow-open-url", openPath: "allow-open-path", revealItemInDir: "allow-reveal-item-in-dir" },
  },
  "@tauri-apps/plugin-dialog": {
    plugin: "dialog",
    defaults: ["allow-open", "allow-save", "allow-message", "allow-ask", "allow-confirm"],
    needs: { open: "allow-open", save: "allow-save", message: "allow-message", ask: "allow-ask", confirm: "allow-confirm" },
  },
};
const granted = new Set();
for (const name of readdirSync(join(root, "src-tauri/capabilities")).filter((f) => f.endsWith(".json"))) {
  const cap = JSON.parse(readUtf8(`src-tauri/capabilities/${name}`));
  if (!(cap.windows ?? []).some((w) => w === "main" || w === "*")) continue;
  for (const p of cap.permissions ?? []) granted.add(typeof p === "string" ? p : p.identifier);
}
for (const spec of Object.values(PLUGIN_PERMISSIONS)) {
  if (granted.has(`${spec.plugin}:default`)) for (const d of spec.defaults) granted.add(`${spec.plugin}:${d}`);
}
for (const file of [...walkFiles("src", [".ts", ".tsx"]), ...walkFiles("agent/webview", [".ts", ".tsx"])]) {
  const srcText = readUtf8(file);
  for (const m of srcText.matchAll(/import\s*\{([^}]*)\}\s*from\s*["'](@tauri-apps\/plugin-[a-z-]+)["']/g)) {
    const spec = PLUGIN_PERMISSIONS[m[2]];
    if (!spec) {
      fail("acl", `${file}: add the permissions of ${m[2]} to PLUGIN_PERMISSIONS in scripts/lint-strict.mjs`);
      continue;
    }
    for (const part of m[1].split(",").map((s) => s.trim())) {
      if (!part || part.startsWith("type ")) continue;
      const fn = part.split(/\s+as\s+/)[0];
      const need = spec.needs[fn];
      if (!need) fail("acl", `${file}: add ${fn} from ${m[2]} to PLUGIN_PERMISSIONS in scripts/lint-strict.mjs`);
      else if (!granted.has(`${spec.plugin}:${need}`)) {
        fail("acl", `${file}: ${fn}() needs "${spec.plugin}:${need}", which src-tauri/capabilities does not grant the main window`);
      }
    }
  }
  for (const m of srcText.matchAll(/import\s*\*\s*as\s+\w+\s+from\s*["'](@tauri-apps\/plugin-[a-z-]+)["']|import\(\s*["'](@tauri-apps\/plugin-[a-z-]+)["']\s*\)/g)) {
    const pkg = m[1] || m[2];
    fail("acl", `${file}: use named imports from ${pkg} so scripts/lint-strict.mjs can verify ACL permissions`);
  }
}

// 5. Static security & cross-platform anti-pattern rules.
const tsFiles = [...walkFiles("src", [".ts", ".tsx"]), ...walkFiles("agent/webview", [".ts", ".tsx"])];
const tsRules = [
  { id: "no-dangerous-html", re: /\bdangerouslySetInnerHTML\b/, msg: "avoid dangerouslySetInnerHTML" },
  { id: "no-eval", re: /\b(?:eval|Function)\s*\(/, msg: "avoid eval / new Function" },
  { id: "no-naive-tex-comment-re", re: /\(\^\|\[[^\]]*\\\\[^\]]*\]\)%/, msg: "naive % comment regex mishandles \\\\% (use odd/even backslash scan)" },
  { id: "no-inner-html-assign", re: /\.innerHTML\s*=(?!=)/, msg: "avoid direct .innerHTML assignment (use textContent or DOM APIs)" },
];
for (const file of tsFiles) {
  const lines = readUtf8(file).split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.includes("lint-ignore:")) continue;
    for (const rule of tsRules) {
      if (rule.re.test(line)) {
        // Allow KaTeX's own trusted HTML render in mathPreview.ts / visual.ts only via renderToString (already checked below).
        if (rule.id === "no-inner-html-assign" && (line.includes("katex.renderToString") || line.includes('= ""'))) continue;
        fail(rule.id, `${file}:${i + 1}: ${rule.msg}`);
      }
    }
  }
}

const rustFiles = [...walkFiles("src-tauri/src", [".rs"]), ...walkFiles("src-tauri/crates", [".rs"]), ...walkFiles("agent/bridge/src", [".rs"])];
const rustRules = [
  {
    id: "no-raw-verbatim-strip",
    re: /trim_start_matches\(\s*r#?"\\\\\?\\"#?\s*\)/,
    msg: "use strip_win_verbatim() so \\\\?\\UNC\\server\\share paths are preserved",
  },
  {
    id: "no-hardcoded-resource-path-sep",
    re: /--resource-path=.*join\(\s*";"\s*\)/,
    msg: "use std::env::join_paths() for --resource-path (';' breaks macOS/Linux)",
  },
];
for (const file of rustFiles) {
  const lines = readUtf8(file).split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.trimStart().startsWith("//")) continue;
    for (const rule of rustRules) {
      if (rule.re.test(line)) fail(rule.id, `${file}:${i + 1}: ${rule.msg}`);
    }
  }
}

// 5b. Tauri State<'_, T> parameters in #[tauri::command] must match types managed via .manage(...) in main.rs.
const managedTypes = new Set();
if (/let\s+state\s*=\s*Arc::new\(AppState::new\(\)\)/.test(mainRs) && /\.manage\(state\.clone\(\)\)/.test(mainRs)) {
  managedTypes.add("Arc<AppState>");
}
for (const m of mainRs.matchAll(/\.manage\(\s*(?:[A-Za-z0-9_]+::)*([A-Z][A-Za-z0-9_]*)::default\(\)\s*\)/g)) {
  managedTypes.add(m[1]);
}
for (const file of walkFiles("src-tauri/src", [".rs"])) {
  const srcText = readUtf8(file);
  for (const m of srcText.matchAll(/\bState<\s*'[^,>]+,\s*/g)) {
    let depth = 1;
    let i = m.index + m[0].length;
    const start = i;
    while (i < srcText.length && depth > 0) {
      if (srcText[i] === "<") depth++;
      else if (srcText[i] === ">") depth--;
      i++;
    }
    const raw = srcText.slice(start, i - 1).trim();
    const norm = raw.replace(/\s+/g, "").replace(/(?:[A-Za-z0-9_]+::)+/g, "");
    if (!managedTypes.has(norm)) {
      fail("tauri-state", `${file}: State<'_, ${raw}> does not match any .manage(...) type in src-tauri/src/main.rs (managed: ${[...managedTypes].join(", ")})`);
    }
  }
}

// ---------------------------------------------------------------- 6. translations
const i18nKeys = collectKeys();
const i18nCatalogs = catalogs();
for (const problem of checkCatalogs(i18nKeys, i18nCatalogs)) fail("i18n", problem);
const languageCodes = [...readUtf8("src/i18n/index.ts").matchAll(/\{\s*code:\s*"([\w-]+)",\s*name:/g)].map((m) => m[1]);
if (languageCodes[0] !== "en") fail("i18n", "src/i18n/index.ts: LANGUAGES must start with English (the source language)");
for (const code of languageCodes.slice(1)) {
  if (!i18nCatalogs.some((c) => c.code === code)) fail("i18n", `LANGUAGES lists ${code} but there is no src/i18n/locales/${code}.json`);
}
for (const { code, file } of i18nCatalogs) {
  if (!languageCodes.includes(code)) fail("i18n", `${file} is not in LANGUAGES (src/i18n/index.ts)`);
}

if (errors.length > 0) {
  console.error(`Strict lint failed with ${errors.length} issue(s):\n` + errors.map((e) => `  - ${e}`).join("\n"));
  process.exit(1);
}
console.log(
  `Strict lint passed (${jsonFiles.length} JSON files, ${cargoTomls.length + 2} version manifests, ${protocol?.tools?.length ?? 0} agent tools, ${tsFiles.length} TS/TSX files, ${rustFiles.length} Rust files, ${i18nKeys.size} interface texts in ${i18nCatalogs.length} translations).`,
);
