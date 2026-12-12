// In-app updates: state shared by Settings → Updates, the "update available" notice and the
// automatic checks. The backend (src-tauri/src/updates.rs) finds, downloads, verifies and installs.
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { errMsg, updatesApi, type AvailableUpdate, type UpdateInfo, type UpdateProgress } from "./api";
import { useStore } from "./store";
import { anyDirty } from "./docs";
import { t, tk } from "./i18n";

export type UpdatePhase = "idle" | "checking" | "upToDate" | "available" | "downloading" | "ready" | "installing" | "error";

interface UpdatesStore {
  info: UpdateInfo | null;
  phase: UpdatePhase;
  update: AvailableUpdate | null;
  progress: UpdateProgress | null;
  /** The last failure, shown under the status until the next action. */
  error: string | null;
  checkedAt: number | null;
  /** Version whose notice was closed with "Later". */
  dismissed: string | null;
  loadInfo: () => Promise<void>;
  /** `quiet`: an automatic check, which never shows errors. */
  check: (quiet?: boolean) => Promise<void>;
  download: () => Promise<void>;
  cancel: () => Promise<void>;
  install: () => Promise<void>;
  dismiss: () => void;
}

let listenerPromise: Promise<void> | null = null;
let checkInFlight: Promise<void> | null = null;
function ensureListener(): Promise<void> {
  if (listenerPromise) return listenerPromise;
  listenerPromise = listen<UpdateProgress>("update-progress", (e) => {
    if (useUpdates.getState().phase === "downloading") useUpdates.setState({ progress: e.payload });
  })
    .then(() => {})
    .catch(() => {
      listenerPromise = null;
    });
  return listenerPromise;
}

export const useUpdates = create<UpdatesStore>((set, get) => ({
  info: null,
  phase: "idle",
  update: null,
  progress: null,
  error: null,
  checkedAt: null,
  dismissed: null,

  loadInfo: async () => {
    if (get().info) return;
    try {
      set({ info: await updatesApi.info() });
    } catch (e) {
      console.error("update info", e);
    }
  },

  check: async (quiet = false) => {
    if (checkInFlight) return checkInFlight;
    const before = get().phase;
    if (before === "checking" || before === "downloading" || before === "installing") return;
    if (quiet && before === "ready") return;
    void get().loadInfo();
    // Keep existing available update UI visible during quiet background checks.
    if (!(quiet && before === "available")) {
      set({ phase: "checking", error: quiet ? get().error : null });
    }
    const run = (async () => {
      try {
        const u = await updatesApi.check();
        const now = get().phase;
        if (now === "downloading" || now === "installing") return;
        set({ update: u, phase: !u ? "upToDate" : u.downloaded ? "ready" : "available", checkedAt: Date.now(), error: null });
      } catch (e) {
        const now = get().phase;
        if (now === "downloading" || now === "installing") return;
        if (quiet) set({ phase: before });
        else set({ phase: "error", error: errMsg(e), checkedAt: Date.now() });
      } finally {
        checkInFlight = null;
      }
    })();
    checkInFlight = run;
    return run;
  },

  download: async () => {
    if (checkInFlight) await checkInFlight;
    if (get().phase !== "available") return;
    await ensureListener();
    set({ phase: "downloading", progress: { downloaded: 0, total: null }, error: null });
    try {
      await updatesApi.download();
      set({ phase: "ready", progress: null, update: { ...get().update!, downloaded: true } });
    } catch (e) {
      const msg = errMsg(e);
      set({ phase: "available", progress: null, error: msg === "Download cancelled." ? null : msg });
    }
  },

  cancel: async () => {
    await updatesApi.cancel().catch(() => false);
  },

  install: async () => {
    if (get().phase !== "ready") return;
    set({ phase: "installing", error: null });
    try {
      // Every open file is saved and any running compile is stopped before VellTeX quits.
      await useStore.getState().saveAll();
      if (anyDirty()) {
        set({ phase: "ready", error: t("Some open files could not be saved, so the update was not installed. Save them (or close them), then try again.") });
        return;
      }
      await useStore.getState().stopCompile();
      await updatesApi.install();
      // VellTeX quits or restarts here; nothing after this normally runs.
    } catch (e) {
      set({ phase: "ready", error: errMsg(e) });
    }
  },

  dismiss: () => set({ dismissed: get().update?.version ?? null }),
}));

const DAY_MS = 24 * 3600 * 1000;
let started = false;

/** Automatic checks: shortly after start-up, then once a day, while Settings allow it. */
export function startUpdateChecks() {
  if (started) return;
  started = true;
  ensureListener();
  const run = () => {
    if (useStore.getState().settings.updates.autoCheck) void useUpdates.getState().check(true);
  };
  window.setTimeout(run, 8000);
  window.setInterval(run, DAY_MS);
}

export const INSTALL_KIND_LABEL: Record<UpdateInfo["installKind"], string> = {
  nsis: tk("Windows installer"),
  msi: tk("Windows installer (.msi)"),
  portable: tk("Windows portable"),
  app: tk("macOS app"),
  appimage: tk("Linux AppImage"),
  deb: tk("Linux .deb package"),
  rpm: tk("Linux .rpm package"),
  unbundled: tk("development build"),
};

/** What happens when the update is installed, per kind of install. */
export const INSTALL_NOTE: Record<UpdateInfo["installKind"], string> = {
  nsis: tk("VellTeX saves your files and closes; the installer updates it (a small progress window appears) and reopens VellTeX."),
  msi: tk("VellTeX saves your files and closes; the installer updates it and reopens VellTeX. Windows may ask for administrator permission."),
  portable: tk("VellTeX saves your files, replaces its own files in this folder and restarts."),
  app: tk("VellTeX saves your files, replaces the app and restarts. macOS may ask for your password if the app is in a folder you can't write to."),
  appimage: tk("VellTeX saves your files, replaces the AppImage and restarts."),
  deb: tk("VellTeX saves your files, installs the new package (you'll be asked for your password) and restarts."),
  rpm: tk("VellTeX saves your files, installs the new package (you'll be asked for your password) and restarts."),
  unbundled: tk("This copy was not installed from a release (for example a development build), so it can't update itself. Download the new version instead."),
};
