import assert from "node:assert/strict";
import { after, test } from "node:test";
import { createServer } from "vite";
import { catalogs, checkCatalogs, collectKeys, pluralCategories } from "../scripts/i18n-keys.mjs";

// The interface translations (src/i18n/index.ts) and the catalog checks used by the strict lint.
const server = await createServer({
  configFile: false,
  server: { middlewareMode: true, hmr: false, watch: null, ws: false },
  optimizeDeps: { noDiscovery: true, include: [] },
});
after(() => server.close());
const { LANGUAGES, currentLocale, resolveLocale, setLocale, t, tn, tx, tk } = await server.ssrLoadModule("/src/i18n/index.ts");

test("resolveLocale: explicit setting, then the system's preferred languages, then English", () => {
  assert.equal(resolveLocale("de", ["fr-FR"]), "de");
  assert.equal(resolveLocale("system", ["fr-CA", "de"]), "fr");
  assert.equal(resolveLocale(undefined, ["pt-BR"]), "pt");
  assert.equal(resolveLocale("system", ["zh-TW"]), "zh-CN");
  assert.equal(resolveLocale("system", ["zh-Hans-CN"]), "zh-CN");
  assert.equal(resolveLocale("system", ["no"]), "nb");
  assert.equal(resolveLocale("system", ["nn-NO"]), "nb");
  assert.equal(resolveLocale("system", ["xx", "sv-SE"]), "sv");
  assert.equal(resolveLocale("system", ["xx"]), "en");
  assert.equal(resolveLocale("klingon", []), "en");
});

test("English: texts pass through, placeholders are filled, plurals follow English rules", async () => {
  await setLocale("en");
  assert.equal(currentLocale(), "en");
  assert.equal(t("Settings"), "Settings");
  assert.equal(t("Save failed: {error}", { error: "disk full" }), "Save failed: disk full");
  assert.equal(t("{a} and {b}", { a: 1 }), "1 and {b}", "an unknown placeholder is left as is");
  assert.equal(tn("{n} file", "{n} files", 1), "1 file");
  assert.equal(tn("{n} file", "{n} files", 0), "0 files");
  assert.equal(tn("{n} file", "{n} files", 3), "3 files");
});

test("a translation replaces the text and keeps its placeholders; unknown texts stay English", async () => {
  await setLocale("de");
  assert.equal(currentLocale(), "de");
  assert.equal(t("Settings"), "Einstellungen");
  assert.equal(t("Save failed: {error}", { error: "x" }), "Speichern fehlgeschlagen: x");
  assert.equal(t("A text nobody translated"), "A text nobody translated");
  assert.equal(tn("{n} file", "{n} files", 1), "1 Datei");
  assert.equal(tn("{n} file", "{n} files", 4), "4 Dateien");
  await setLocale("en");
});

test("plural forms follow the language's rules (Russian one/few/many, Czech one/few/other, Japanese other)", async () => {
  await setLocale("ru");
  assert.deepEqual([1, 2, 5, 11, 21, 22].map((n) => tn("{n} file", "{n} files", n)), ["1 файл", "2 файла", "5 файлов", "11 файлов", "21 файл", "22 файла"]);
  assert.equal(tn("{n} file", "{n} files", 1.5), "1.5 файлов", "a fraction falls back to the last form");
  await setLocale("cs");
  assert.deepEqual([1, 3, 7].map((n) => tn("{n} file", "{n} files", n)), ["1 soubor", "3 soubory", "7 souborů"]);
  await setLocale("ja");
  assert.deepEqual([1, 2].map((n) => tn("{n} file", "{n} files", n)), ["1 個のファイル", "2 個のファイル"]);
  await setLocale("en");
});

test("tx puts elements where the translation's placeholders are, in the translation's word order", async () => {
  const el = { type: "b", props: { children: "main.tex" }, key: null };
  const parts = (node) => node.props.children;
  await setLocale("en");
  assert.deepEqual(parts(tx("Show in {fileManager}", { fileManager: el })), ["Show in ", el, ""]);
  await setLocale("ja");
  assert.deepEqual(parts(tx("Show in {fileManager}", { fileManager: el })), ["", el, "で表示"]);
  await setLocale("en");
});

test("tk marks a text without changing it", () => {
  assert.equal(tk("Greek (lowercase)"), "Greek (lowercase)");
});

test("every language in LANGUAGES has a catalog that covers every text", () => {
  const list = catalogs();
  assert.deepEqual(LANGUAGES.slice(1).map((l) => l.code).sort(), list.map((c) => c.code).sort());
  assert.deepEqual(checkCatalogs(collectKeys(), list), []);
});

test("checkCatalogs catches missing, stale, placeholder and plural problems", () => {
  const keys = new Map([
    ["Saved {file}.", { plural: false, files: new Set(["a.tsx"]) }],
    ["Close", { plural: false, files: new Set(["a.tsx"]) }],
    ["{n} file|{n} files", { plural: true, files: new Set(["a.tsx"]) }],
  ]);
  const data = { "Saved {file}.": "Gespeichert: {datei}.", "{n} file|{n} files": { one: "{n} Datei" }, Gone: "Weg" };
  const problems = checkCatalogs(keys, [{ code: "de", file: "de.json", data }]).join("\n");
  assert.match(problems, /missing.*"Close"/);
  assert.match(problems, /stale.*"Gone"/);
  assert.match(problems, /placeholder/);
  assert.match(problems, /other/);
});

test("pluralCategories lists the forms each language needs for whole numbers", () => {
  assert.deepEqual(pluralCategories("en"), ["one", "other"]);
  assert.deepEqual(pluralCategories("ru"), ["few", "many", "one"]);
  assert.deepEqual(pluralCategories("pl"), ["few", "many", "one"]);
  assert.deepEqual(pluralCategories("cs"), ["few", "one", "other"]);
  assert.deepEqual(pluralCategories("ja"), ["other"]);
});

test("setLocale ignores stale async loads when switched rapidly, and checkCatalogs catches dropped plural placeholders", async () => {
  const pJa = setLocale("ja");
  const pEn = setLocale("en");
  await Promise.all([pJa, pEn]);
  assert.equal(currentLocale(), "en");
  assert.equal(t("Settings"), "Settings");

  const keys = new Map([["{n} file in {dir}|{n} files in {dir}", { plural: true, files: new Set(["a.tsx"]) }]]);
  const bad = checkCatalogs(keys, [{ code: "de", file: "de.json", data: { "{n} file in {dir}|{n} files in {dir}": { one: "1 Datei", other: "Dateien in {dir}" } } }]).join("\n");
  assert.match(bad, /missing \{dir\}/);
  assert.match(bad, /missing \{n\}/);
});
