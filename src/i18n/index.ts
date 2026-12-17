// Interface translations.
//
// The English text is the key: t("Show project folder") returns the current language's text, or the
// English when a catalog has no entry. Catalogs are src/i18n/locales/<code>.json; `npm run lint` checks
// that every text used here is in every catalog with the same {placeholders}.
//
//   t("Saved {n} files.", { n })                 text with placeholders
//   tn("{n} file", "{n} files", n)               plural forms (catalog key "{n} file|{n} files")
//   tx("Run {cmd} in Terminal.", { cmd: <code>x</code> })   text around React elements
//   tk("Label")                                  marks a text defined in one place and translated with t() where shown
import { createElement, Fragment, useSyncExternalStore, type ReactNode } from "react";

export const LANGUAGES = [
  { code: "en", name: "English" },
  { code: "zh-CN", name: "简体中文" },
  { code: "ja", name: "日本語" },
  { code: "ko", name: "한국어" },
  { code: "fr", name: "Français" },
  { code: "de", name: "Deutsch" },
  { code: "es", name: "Español" },
  { code: "pt", name: "Português" },
  { code: "ru", name: "Русский" },
  { code: "it", name: "Italiano" },
  { code: "cs", name: "Čeština" },
  { code: "sv", name: "Svenska" },
  { code: "tr", name: "Türkçe" },
  { code: "nb", name: "Norsk" },
  { code: "da", name: "Dansk" },
  { code: "nl", name: "Nederlands" },
  { code: "pl", name: "Polski" },
  { code: "fi", name: "Suomi" },
] as const;

export type Locale = (typeof LANGUAGES)[number]["code"];
type PluralEntry = Partial<Record<Intl.LDMLPluralRule, string>>;
export type Catalog = Record<string, string | PluralEntry>;

const loaders = import.meta.glob<Catalog>("./locales/*.json", { import: "default" });

let locale: Locale = "en";
let catalog: Catalog = {};
let plurals = new Intl.PluralRules("en");
let version = 0;
let loadSeq = 0;
const listeners = new Set<() => void>();

export const currentLocale = () => locale;

/** The language to show for the `language` setting ("system" follows the system's preferred languages). */
export function resolveLocale(
  setting: string | undefined,
  preferred: readonly string[] = globalThis.navigator?.languages?.length
    ? globalThis.navigator.languages
    : globalThis.navigator?.language
      ? [globalThis.navigator.language]
      : [],
): Locale {
  if (setting && setting !== "system") {
    const hit = LANGUAGES.find((l) => l.code === setting);
    if (hit) return hit.code;
  }
  for (const tag of preferred) {
    const lower = tag.toLowerCase();
    if (lower.startsWith("zh")) return "zh-CN";
    const base = lower.split("-")[0];
    if (base === "no" || base === "nb" || base === "nn") return "nb";
    const hit = LANGUAGES.find((l) => l.code.toLowerCase() === base);
    if (hit) return hit.code;
  }
  return "en";
}

/** Switches the interface language; components using `useLocale()` re-render. */
export async function setLocale(next: Locale): Promise<void> {
  const seq = ++loadSeq;
  const load = loaders[`./locales/${next}.json`];
  const data = next === "en" || !load ? {} : await load();
  if (seq !== loadSeq) return;
  catalog = data;
  locale = next;
  plurals = new Intl.PluralRules(next);
  if (globalThis.document) document.documentElement.lang = next;
  version++;
  for (const fn of listeners) fn();
}

/** Re-renders the calling component when the language changes; returns the current language. */
export function useLocale(): Locale {
  useSyncExternalStore(
    (fn) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    () => version,
  );
  return locale;
}

function fill(text: string, vars?: Record<string, string | number>): string {
  if (!vars) return text;
  return text.replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? String(vars[k]) : m));
}

/** The current language's text for `key` (English), with `{name}` placeholders filled from `vars`. */
export function t(key: string, vars?: Record<string, string | number>): string {
  const e = catalog[key];
  return fill(typeof e === "string" && e ? e : key, vars);
}

/** Plural text: `one` and `other` are the English forms; `{n}` is replaced by `n`. */
export function tn(one: string, other: string, n: number, vars?: Record<string, string | number>): string {
  const e = catalog[`${one}|${other}`];
  let text: string;
  // Russian and Polish entries give one/few/many only: "other" (fractions) falls back to "many".
  if (e && typeof e === "object") text = e[plurals.select(n)] ?? e.other ?? e.many ?? other;
  else if (typeof e === "string" && e) text = e;
  else text = new Intl.PluralRules("en").select(n) === "one" ? one : other;
  return fill(text, { n, ...vars });
}

/** Text around React elements: each `{name}` is replaced by `vars[name]`. */
export function tx(key: string, vars: Record<string, ReactNode>): ReactNode {
  const e = catalog[key];
  const text = typeof e === "string" && e ? e : key;
  const parts: ReactNode[] = [];
  let last = 0;
  for (const m of text.matchAll(/\{(\w+)\}/g)) {
    parts.push(text.slice(last, m.index));
    parts.push(m[1] in vars ? vars[m[1]] : m[0]);
    last = m.index! + m[0].length;
  }
  parts.push(text.slice(last));
  return createElement(Fragment, null, ...parts);
}

/** Marks an English text for translation where it is defined; show it with t(). */
export const tk = <S extends string>(s: S): S => s;
