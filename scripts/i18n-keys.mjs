// The interface texts used with src/i18n (t, tn, tx, tk) and the checks on the translation catalogs.
// Used by scripts/lint-strict.mjs; `node scripts/i18n-keys.mjs` prints the texts missing from each catalog
// (`--json <code>` prints them as a JSON object to fill in).
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const SOURCE_DIRS = ["src", "agent/webview"];
export const LOCALES_DIR = "src/i18n/locales";

const STR = String.raw`"((?:[^"\\\n]|\\.)*)"`;
const SINGLE = new RegExp(String.raw`(?<![\w.$])(t|tx|tk)\(\s*${STR}`, "g");
const PLURAL = new RegExp(String.raw`(?<![\w.$])tn\(\s*${STR}\s*,\s*${STR}`, "g");

function sources() {
  const out = [];
  const visit = (dir) => {
    for (const entry of readdirSync(dir)) {
      const full = join(dir, entry);
      if (statSync(full).isDirectory()) visit(full);
      else if (/\.(ts|tsx)$/.test(entry) && !/\.d\.ts$/.test(entry)) out.push(full);
    }
  };
  for (const d of SOURCE_DIRS) visit(join(root, d));
  return out.sort();
}

/** Every text used in the sources: key → { plural, files }. Plural keys are "one|other". */
export function collectKeys() {
  const keys = new Map();
  const add = (key, plural, file) => {
    const k = keys.get(key) ?? { plural, files: new Set() };
    k.files.add(relative(root, file).replace(/\\/g, "/"));
    keys.set(key, k);
  };
  for (const file of sources()) {
    if (file.replace(/\\/g, "/").endsWith("src/i18n/index.ts")) continue;
    const src = readFileSync(file, "utf8");
    for (const m of src.matchAll(SINGLE)) add(JSON.parse(`"${m[2]}"`), false, file);
    for (const m of src.matchAll(PLURAL)) add(`${JSON.parse(`"${m[1]}"`)}|${JSON.parse(`"${m[2]}"`)}`, true, file);
  }
  return keys;
}

export function catalogs() {
  const dir = join(root, LOCALES_DIR);
  return readdirSync(dir)
    .filter((f) => f.endsWith(".json"))
    .sort()
    .map((f) => ({ code: f.replace(/\.json$/, ""), file: `${LOCALES_DIR}/${f}`, data: JSON.parse(readFileSync(join(dir, f), "utf8")) }));
}

const placeholders = (s) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort().join(",");

// The plural categories each language uses for whole numbers (Intl.PluralRules), which a plural entry must give.
export function pluralCategories(code) {
  const pr = new Intl.PluralRules(code);
  const seen = new Set();
  for (let n = 0; n <= 200; n++) seen.add(pr.select(n));
  return [...seen].sort();
}

/** Problems with the catalogs: missing or stale texts, placeholders that differ from the English, bad plural entries. */
export function checkCatalogs(keys = collectKeys(), list = catalogs()) {
  const problems = [];
  for (const { code, file, data } of list) {
    const cats = pluralCategories(code);
    for (const [key, info] of keys) {
      const e = data[key];
      if (e === undefined || e === "") {
        problems.push(`${file}: missing ${JSON.stringify(key)}`);
        continue;
      }
      if (info.plural) {
        const [one, other] = key.split("|");
        if (typeof e !== "object" || e === null) {
          problems.push(`${file}: ${JSON.stringify(key)} must be an object of plural forms (${cats.join(", ")})`);
          continue;
        }
        for (const c of cats) {
          if (typeof e[c] !== "string" || !e[c]) problems.push(`${file}: ${JSON.stringify(key)} lacks the "${c}" form`);
        }
        for (const [c, v] of Object.entries(e)) {
          if (!cats.includes(c)) problems.push(`${file}: ${JSON.stringify(key)} has a "${c}" form, which ${code} does not use`);
          else if (typeof v === "string") {
            // Every form may drop {n} (e.g. "one file"), but must not invent placeholders the English lacks
            // and must keep every non-{n} placeholder that the English uses.
            const onePh = placeholders(one).split(",").filter(Boolean);
            const otherPh = placeholders(other).split(",").filter(Boolean);
            const allowed = new Set([...onePh, ...otherPh, "n"]);
            const required = new Set([...onePh, ...otherPh].filter((p) => p !== "n"));
            const got = new Set(placeholders(v).split(",").filter(Boolean));
            for (const p of got) {
              if (!allowed.has(p)) problems.push(`${file}: ${JSON.stringify(key)} "${c}" uses {${p}}, which the English does not have`);
            }
            for (const p of required) {
              if (!got.has(p)) problems.push(`${file}: ${JSON.stringify(key)} "${c}" is missing {${p}}`);
            }
            if (c !== "one" && otherPh.includes("n") && !got.has("n")) {
              problems.push(`${file}: ${JSON.stringify(key)} "${c}" is missing {n}`);
            }
          }
        }
      } else if (typeof e !== "string") {
        problems.push(`${file}: ${JSON.stringify(key)} must be a string`);
      } else if (placeholders(e) !== placeholders(key)) {
        problems.push(`${file}: ${JSON.stringify(key)} has placeholders {${placeholders(e)}}, the English has {${placeholders(key)}}`);
      }
    }
    for (const key of Object.keys(data)) {
      if (!keys.has(key)) problems.push(`${file}: stale text ${JSON.stringify(key)} (no longer used)`);
    }
  }
  return problems;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const keys = collectKeys();
  const json = process.argv.indexOf("--json");
  if (json > 0) {
    const code = process.argv[json + 1];
    const have = catalogs().find((c) => c.code === code)?.data ?? {};
    const out = {};
    for (const [k, info] of keys) if (have[k] === undefined) out[k] = info.plural ? Object.fromEntries(pluralCategories(code).map((c) => [c, ""])) : "";
    console.log(JSON.stringify(out, null, 2));
  } else if (process.argv.includes("--list")) {
    for (const [k, info] of keys) console.log(`${[...info.files].join(",")}\t${k}`);
  } else {
    console.log(`${keys.size} texts`);
    for (const p of checkCatalogs(keys)) console.log(p);
  }
}
