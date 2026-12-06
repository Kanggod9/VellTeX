// Settings schema + defaults. Persisted by the backend in %APPDATA%\VellTeX\settings.json.

export interface Settings {
  theme: "dark" | "light" | "system";
  projectsRoot: string;
  recentProjects?: string[];
  editor: {
    fontSize: number;
    fontFamily: string;
    lineHeight: number;
    keymap: "default" | "vim";
    wrap: boolean;
    autoCloseBrackets: boolean;
    autocomplete: boolean;
    lineNumbers: boolean;
    mathPreview: "cursor" | "hover" | "off";
    indentUnit: number;
    highlightActiveLine: boolean;
    autoSaveMs: number;
    visual: boolean;
  };
  compile: {
    autoCompile: boolean;
    autoDelayMs: number;
    haltOnError: boolean;
    fastPreamble: boolean;
    maxPasses: number;
    timeoutSecs: number;
    draftAuto: boolean;
    syncAfterCompile: boolean;
  };
  lint: {
    spelling: boolean;
    grammar: boolean;
    structure: boolean;
    dialect: string;
    disabledRules: string[];
    userWords: string[];
  };
  pdf: { darkMode: boolean; zoom: string; highlightMs: number };
  ai: { enabled: boolean; provider: string; model: string; baseUrl: string; effort: string };
  layout: { sidebarWidth: number; editorRatio: number; mode: "split" | "editor" | "pdf"; outlineHeight: number };
  tex: { binDir: string };
  docx: { converter: "auto" | "pandoc" | "builtin"; pandocPath: string };
  /** `texliveDir` / `pandocDir`: install folders chosen in the setup dialog ("" = the default). */
  setup: { prompted: boolean; texliveDir: string; pandocDir: string };
  /** Local control API for AI agents (agent/README.md). */
  agent: { enabled: boolean };
  /** In-app updates (src/updates.ts): look for a new release at start-up and once a day. */
  updates: { autoCheck: boolean };
}

export const defaultSettings: Settings = {
  theme: "dark",
  projectsRoot: "",
  recentProjects: [],
  editor: {
    fontSize: 14,
    fontFamily: "'Cascadia Code', 'JetBrains Mono', 'SF Mono', Menlo, Consolas, 'DejaVu Sans Mono', 'Courier New', monospace",
    lineHeight: 1.55,
    keymap: "default",
    wrap: true,
    autoCloseBrackets: true,
    autocomplete: true,
    lineNumbers: true,
    mathPreview: "cursor",
    indentUnit: 2,
    highlightActiveLine: true,
    autoSaveMs: 600,
    visual: false,
  },
  compile: {
    autoCompile: true,
    autoDelayMs: 900,
    haltOnError: false,
    fastPreamble: true,
    maxPasses: 5,
    timeoutSecs: 300,
    draftAuto: false,
    syncAfterCompile: false,
  },
  lint: {
    spelling: true,
    grammar: true,
    structure: true,
    dialect: "en",
    disabledRules: [],
    userWords: [],
  },
  pdf: { darkMode: false, zoom: "page-width", highlightMs: 1600 },
  ai: { enabled: true, provider: "anthropic", model: "claude-opus-5-5", baseUrl: "", effort: "medium" },
  layout: { sidebarWidth: 260, editorRatio: 0.5, mode: "split", outlineHeight: 0.4 },
  tex: { binDir: "" },
  docx: { converter: "auto", pandocPath: "" },
  setup: { prompted: false, texliveDir: "", pandocDir: "" },
  agent: { enabled: true },
  updates: { autoCheck: true },
};

/** Spell-check languages: `en` accepts US and UK spellings alike. */
export const SPELL_DIALECTS: [string, string][] = [
  ["en", "English (US + UK spellings)"],
  ["en-US", "English (US)"],
  ["en-GB", "English (UK)"],
  ["en-CA", "English (Canada)"],
  ["en-AU", "English (Australia)"],
];

export const dialectLabel = (d: string) => SPELL_DIALECTS.find(([k]) => k === d)?.[1] ?? d;

/** The language a project is checked in: its own choice, else the app setting. */
export function effectiveDialect(meta: { spellLanguage?: string; spellLanguageChosen?: boolean } | null | undefined, appDialect: string): string {
  return meta?.spellLanguageChosen && meta.spellLanguage ? meta.spellLanguage : appDialect || "en";
}

/** Deep-merge stored settings over defaults (arrays replaced). */
export function withDefaults(stored: any): Settings {
  const merge = (d: any, s: any): any => {
    if (s === undefined || s === null) return d;
    if (Array.isArray(d)) return Array.isArray(s) ? s.filter(v => typeof v === "string") : d;
    if (typeof d !== typeof s || Array.isArray(s)) return d;
    if (typeof d !== "object" || d === null) return s;
    const out: any = { ...d };
    for (const k of Object.keys(d)) out[k] = merge(d[k], s[k]);
    return out;
  };
  return merge(defaultSettings, stored ?? {});
}
