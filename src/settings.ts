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
  setup: { prompted: boolean };
}

export const defaultSettings: Settings = {
  theme: "dark",
  projectsRoot: "",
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
    dialect: "en-US",
    disabledRules: [],
    userWords: [],
  },
  pdf: { darkMode: false, zoom: "page-width", highlightMs: 1600 },
  ai: { enabled: true, provider: "anthropic", model: "claude-opus-5-5", baseUrl: "", effort: "medium" },
  layout: { sidebarWidth: 260, editorRatio: 0.5, mode: "split", outlineHeight: 0.4 },
  tex: { binDir: "" },
  docx: { converter: "auto", pandocPath: "" },
  setup: { prompted: false },
};

/** Deep-merge stored settings over defaults (arrays replaced). */
export function withDefaults(stored: any): Settings {
  const merge = (d: any, s: any): any => {
    if (s === undefined || s === null) return d;
    if (Array.isArray(d) || typeof d !== "object" || d === null) return s;
    const out: any = { ...d };
    for (const k of Object.keys(s)) out[k] = k in d ? merge(d[k], s[k]) : s[k];
    return out;
  };
  return merge(defaultSettings, stored ?? {});
}
