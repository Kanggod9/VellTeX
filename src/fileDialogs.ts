// Native file dialogs, with a hook for automated UI tests in development builds only:
// a test may set `window.__vtDialogStub = (kind, options) => "C:/path/file.docx"` to answer them.
// Release builds always show the real system dialogs.
import { open, save, type OpenDialogOptions, type SaveDialogOptions } from "@tauri-apps/plugin-dialog";

type Stub = (kind: "open" | "save" | "folder", options: unknown) => string | null;

function stub(): Stub | undefined {
  return import.meta.env.DEV ? (window as unknown as { __vtDialogStub?: Stub }).__vtDialogStub : undefined;
}

/** Ask for one existing file; returns its path or null. */
export async function pickFile(options: Omit<OpenDialogOptions, "multiple" | "directory">): Promise<string | null> {
  const s = stub();
  if (s) return s("open", options);
  const r = await open({ ...options, multiple: false, directory: false });
  return typeof r === "string" ? r : null;
}

/** Ask for one folder; returns its path or null. */
export async function pickFolder(options: Omit<OpenDialogOptions, "multiple" | "directory">): Promise<string | null> {
  const s = stub();
  if (s) return s("folder", options);
  const r = await open({ ...options, multiple: false, directory: true });
  return typeof r === "string" ? r : null;
}

/** Ask where to save; returns the chosen path or null. */
export async function pickSavePath(options: SaveDialogOptions): Promise<string | null> {
  const s = stub();
  if (s) return s("save", options);
  return save(options);
}
