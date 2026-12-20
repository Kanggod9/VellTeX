// Operating-system specific wording and conventions for the UI (Windows, macOS, Linux).
import { t } from "./i18n";

export type OS = "windows" | "macos" | "linux";

function detect(): OS {
  const ua = typeof navigator === "undefined" ? "" : navigator.userAgent;
  if (/Windows/i.test(ua)) return "windows";
  if (/Mac OS X|Macintosh/i.test(ua)) return "macos";
  return "linux";
}

export const OS: OS = detect();
export const IS_MAC = OS === "macos";

/** Path separator for paths shown to the user and built in the UI. */
export const SEP = OS === "windows" ? "\\" : "/";
export const joinPath = (...parts: string[]) => {
  const joined = parts.filter(Boolean).join(SEP);
  if (OS === "windows" && /^\\\\/.test(joined)) {
    return "\\\\" + joined.slice(2).replace(/[\\/]+/g, SEP);
  }
  return joined.replace(/[\\/]+/g, SEP);
};

/**
 * Names for detected cloud folders, in the same order. A provider with one folder is just its name
 * ("OneDrive"). When a provider has several (a personal and a work OneDrive, two Google accounts),
 * each name also says which one: the account part of the folder name ("OneDrive - Contoso" →
 * "OneDrive – Contoso", "GoogleDrive-ann@example.com/My Drive" → "Google Drive – ann@example.com",
 * "Dropbox (Contoso)" → "Dropbox – Contoso"), or the folder itself when its name tells it apart from
 * no other ("OneDrive (C:\Users\ann\OneDrive)").
 */
export function cloudFolderLabels(folders: readonly { provider: string; path: string }[]): string[] {
  const account = ({ provider, path }: { provider: string; path: string }) => {
    const parts = path.split(/[\\/]+/).filter(Boolean);
    let name = parts[parts.length - 1] ?? "";
    const parent = parts[parts.length - 2];
    if (/^my drive$/i.test(name) && parent && !/^[a-z]:$/i.test(parent)) name = parent;
    const words = provider.trim().split(/\s+/).map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
    return name
      .replace(new RegExp(`^${words.join("\\s*")}`, "i"), "")
      .replace(/^[\s\-–—_]+/, "")
      .replace(/^\((.*)\)$/, "$1")
      .trim();
  };
  return folders.map((f) => {
    const same = folders.filter((o) => o.provider === f.provider);
    if (same.length < 2) return f.provider;
    const a = account(f);
    const distinct = a !== "" && same.every((o) => o === f || account(o).toLowerCase() !== a.toLowerCase());
    return distinct ? `${f.provider} – ${a}` : `${f.provider} (${f.path})`;
  });
}

/** Where deleted files go, in the interface language. */
export const trash = () => (OS === "windows" ? t("Recycle Bin") : t("Trash"));
/** The system file manager, in the interface language. */
export const fileManager = () => (OS === "windows" ? t("File Explorer") : OS === "macos" ? t("Finder") : t("the file manager"));
/** Where API keys are stored (the `keyring` backend used on each OS), in the interface language. */
export const keychain = () => (OS === "windows" ? t("Windows Credential Manager") : OS === "macos" ? t("macOS Keychain") : t("the system keyring (Secret Service)"));
/** Extension of executables. */
export const EXE = OS === "windows" ? ".exe" : "";

const MAC_MODS: Record<string, string> = { Ctrl: "⌘", Cmd: "⌘", Alt: "⌥", Shift: "⇧" };
const MAC_ORDER = ["⌃", "⌥", "⇧", "⌘"];

/**
 * Show keyboard shortcuts the way the OS does: "Ctrl+Shift+F" stays as is on Windows/Linux and becomes
 * "⇧⌘F" on macOS (CodeMirror's Mod and the app's handlers accept ⌘ there). Works on whole sentences,
 * e.g. "Undo (Ctrl+Z)" or "Ctrl+B / Ctrl+I".
 */
export function kbd(text: string): string {
  if (!IS_MAC) return text;
  // The key name stops at CJK punctuation too: translations write "（Ctrl+Z）".
  return text.replace(/\b((?:Ctrl|Cmd|Alt|Shift)\+)+([^\s/,)）、。：]+|[,./])/g, (combo) => {
    const parts = combo.split("+");
    const key = parts.pop() ?? "";
    const mods = parts.map((m) => MAC_MODS[m] ?? m).sort((a, b) => MAC_ORDER.indexOf(a) - MAC_ORDER.indexOf(b));
    const k = key === "Enter" ? "↩" : key.length === 1 ? key.toUpperCase() : key;
    return mods.join("") + k;
  });
}
