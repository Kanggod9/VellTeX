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
