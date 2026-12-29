// Accessories: one-click installs of TeX Live and Pandoc, the Docker sandbox, and manual instructions per OS.
// Install state lives in a module-level store so an install keeps running (and reporting) when the
// dialog is closed and reopened.
import { useEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { CheckCircle2, AlertTriangle, Download, RefreshCw, ExternalLink, Copy, FolderOpen, X as XIcon } from "lucide-react";
import { api, errMsg, setupApi, type DockerStatus, type SetupKind, type SetupProgress, type SetupStatus } from "../api";
import { useStore } from "../store";
import { withDefaults } from "../settings";
import { pickFolder } from "../fileDialogs";
import { Dialog, fmtBytes } from "./ui";
import { t, tk, tx } from "../i18n";

const fmtSize = fmtBytes;

type OS = SetupStatus["os"];

interface JobState {
  running: boolean;
  progress: SetupProgress | null;
  error: string | null;
  log: string[];
  done: string | null;
}

interface SetupStore {
  status: SetupStatus | null;
  loading: boolean;
  tex: JobState;
  pandoc: JobState;
  docker: JobState;
  /** null until Docker has answered. */
  dockerStatus: DockerStatus | null;
  refreshDocker: () => Promise<void>;
  pullImage: (image: string) => void;
  refresh: (redetect?: boolean) => Promise<void>;
  installTex: (scheme: "small" | "full") => void;
  installPandoc: () => void;
  cancel: (kind: SetupKind) => void;
  /** Install future `kind` installs inside `folder` (null: the default folder). Throws if the folder can't be used. */
  chooseDir: (kind: SetupKind, folder: string | null) => Promise<void>;
}

const idle: JobState = { running: false, progress: null, error: null, log: [], done: null };

let listening = false;
function ensureListener() {
  if (listening) return;
  listening = true;
  listen<SetupProgress>("setup-progress", (e) => {
    const p = e.payload;
    if (p.kind !== "tex" && p.kind !== "pandoc" && p.kind !== "docker") return;
    useSetup.setState((s) => {
      const prev = s[p.kind];
      const finished = p.phase === "done" || p.phase === "error" || p.phase === "cancelled";
      return {
        [p.kind]: {
          ...prev,
          running: !finished,
          progress: p,
          log: p.logTail.length ? p.logTail : prev.log,
          error: p.phase === "error" ? p.message : finished ? null : prev.error,
          done: p.phase === "done" ? p.message : null,
        },
      } as Partial<SetupStore>;
    });
  }).catch(() => { listening = false; });
}

/** Reload settings and the TeX environment after the backend changed them. */
async function syncAppState(redetect: boolean) {
  try {
    const stored = await api.getSettings();
    useStore.setState({ settings: withDefaults(stored) });
  } catch { /* keep the old settings */ }
  try {
    const env = await api.envInfo(redetect);
    useStore.setState({ env });
  } catch { /* the banner stays until the next detection */ }
}

const isCancel = (msg: string) => /^cancelled$/i.test(msg.trim());

export const useSetup = create<SetupStore>((set, get) => ({
  status: null,
  loading: false,
  tex: idle,
  pandoc: idle,
  docker: idle,
  dockerStatus: null,

  refreshDocker: async () => {
    try {
      set({ dockerStatus: await setupApi.dockerStatus() });
    } catch (e) {
      useStore.getState().toast(errMsg(e), "error");
    }
  },

  pullImage: (image) => {
    ensureListener();
    if (get().docker.running) return;
    set({ docker: { ...idle, running: true } });
    setupApi.pullImage(image)
      .then(async (dockerStatus) => {
        await syncAppState(false);
        useStore.getState().toast(t("The sandbox is ready."), "success");
        set((s) => ({ dockerStatus, docker: { ...s.docker, running: false, error: null, done: t("The sandbox is ready.") } }));
      })
      .catch((e) => {
        const msg = errMsg(e);
        set((s) => ({ docker: { ...s.docker, running: false, error: isCancel(msg) ? null : msg } }));
        get().refreshDocker();
      });
  },

  refresh: async (redetect = false) => {
    ensureListener();
    set({ loading: true });
    try {
      if (redetect) await syncAppState(true);
      const status = await setupApi.status();
      set((s) => ({
        status,
        // Sync running state with backend so a reload mid-install can both attach and clear on completion.
        tex: { ...s.tex, running: status.running.tex },
        pandoc: { ...s.pandoc, running: status.running.pandoc },
        docker: { ...s.docker, running: status.running.docker },
      }));
    } catch (e) {
      useStore.getState().toast(errMsg(e), "error");
    } finally {
      set({ loading: false });
    }
  },

  installTex: (scheme) => {
    ensureListener();
    if (get().tex.running) return;
    set({ tex: { ...idle, running: true } });
    setupApi.installTexlive(scheme)
      .then(async (st) => {
        await syncAppState(true);
        useStore.getState().toast(t("{name} is installed and selected.", { name: st.name ?? "TeX Live" }), "success");
        set((s) => ({ tex: { ...s.tex, running: false, error: null, done: s.tex.done ?? t("{name} is installed.", { name: st.name ?? "TeX Live" }) } }));
      })
      .catch((e) => {
        const msg = errMsg(e);
        set((s) => ({ tex: { ...s.tex, running: false, error: isCancel(msg) ? null : msg } }));
      })
      .finally(() => get().refresh());
  },

  installPandoc: () => {
    ensureListener();
    if (get().pandoc.running) return;
    set({ pandoc: { ...idle, running: true } });
    setupApi.installPandoc()
      .then(async (st) => {
        await syncAppState(false);
        useStore.getState().toast(t("{name} is installed and selected for Word import/export.", { name: st.version ?? "Pandoc" }), "success");
        set((s) => ({ pandoc: { ...s.pandoc, running: false, error: null, done: s.pandoc.done ?? t("{name} is installed.", { name: st.version ?? "Pandoc" }) } }));
      })
      .catch((e) => {
        const msg = errMsg(e);
        set((s) => ({ pandoc: { ...s.pandoc, running: false, error: isCancel(msg) ? null : msg } }));
      })
      .finally(() => get().refresh());
  },

  cancel: (kind) => {
    setupApi.cancel(kind).catch((e) => useStore.getState().toast(errMsg(e), "error"));
  },

  chooseDir: async (kind, folder) => {
    const status = await setupApi.chooseDir(kind, folder);
    set({ status });
    await syncAppState(false); // the backend stored the folder in the settings
  },
}));

let autoPrompted = false;
/** Opens the setup dialog once on startup when no TeX distribution is found (remembered in settings). */
export function useSetupAutoPrompt() {
  const loaded = useStore((s) => s.settingsLoaded);
  const env = useStore((s) => s.env);
  const prompted = useStore((s) => Boolean((s.settings as any).setup?.prompted));
  const dialog = useStore((s) => s.dialog);
  useEffect(() => {
    if (autoPrompted || !loaded || !env || env.tex || prompted || dialog) return;
    autoPrompted = true;
    const s = useStore.getState();
    s.setDialog({ kind: "setup" });
    s.setSettings({ setup: { prompted: true } }).catch(() => {});
  }, [loaded, env, prompted, dialog]);
}

// ------------------------------------------------------------------ helpers

function guessOs(): OS {
  const ua = navigator.userAgent.toLowerCase();
  if (ua.includes("windows")) return "windows";
  if (ua.includes("mac")) return "macos";
  return "linux";
}

const OS_LABEL: Record<OS, string> = { windows: "Windows", macos: "macOS", linux: "Linux" };

function fmtEta(secs: number | null): string {
  if (secs == null) return "";
  if (secs < 60) return t("less than a minute left");
  const m = Math.round(secs / 60);
  if (m < 60) return t("about {m} min left", { m });
  return t("about {h} h {m} min left", { h: Math.floor(m / 60), m: m % 60 });
}

// Translated where shown.
const PHASE_LABEL: Record<SetupProgress["phase"], string> = {
  download: tk("Downloading"), extract: tk("Unpacking"), install: tk("Installing"), verify: tk("Checking"),
  done: tk("Done"), error: tk("Failed"), cancelled: tk("Cancelled"),
};

export function ProgressBar({ percent }: { percent: number | null }) {
  return (
    <div style={{ height: 6, borderRadius: 3, background: "var(--panel-3)", overflow: "hidden", position: "relative" }}>
      {percent == null
        ? <div className="vt-setup-indet" style={{ position: "absolute", top: 0, bottom: 0, width: "30%", background: "var(--accent)", borderRadius: 3 }} />
        : <div style={{ height: "100%", width: `${Math.max(0, Math.min(100, percent))}%`, background: "var(--accent)", transition: "width 0.3s" }} />}
    </div>
  );
}

function Cmd({ text }: { text: string }) {
  const toast = useStore((s) => s.toast);
  return (
    <div className="row" style={{ gap: 6 }}>
      <code className="mono" style={{ background: "var(--panel-2)", border: "1px solid var(--border)", borderRadius: 4, padding: "2px 6px", fontSize: 12, userSelect: "text" }}>{text}</code>
      <button className="btn ghost icon small" title={t("Copy")} onClick={() => navigator.clipboard.writeText(text).then(() => toast(t("Copied."), "success")).catch(() => {})}><Copy size={13} /></button>
    </div>
  );
}

function Link({ href, children }: { href: string; children: ReactNode }) {
  return (
    <a href={href} onClick={(e) => { e.preventDefault(); openUrl(href).catch(() => {}); }} style={{ color: "var(--accent)", cursor: "pointer" }}>
      {children} <ExternalLink size={11} style={{ verticalAlign: "-1px" }} />
    </a>
  );
}

function JobProgress({ kind, job }: { kind: SetupKind; job: JobState }) {
  const cancel = useSetup((s) => s.cancel);
  const p = job.progress;
  const [showLog, setShowLog] = useState(false);
  return (
    <div className="col" style={{ gap: 6, marginTop: 8 }}>
      <div className="row small">
        <span className="spinner" />
        <b>{p ? t(PHASE_LABEL[p.phase]) : t("Starting")}</b>
        <span className="grow muted" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{p?.message ?? t("Starting…")}</span>
        <button className="btn small" onClick={() => cancel(kind)}><XIcon size={13} /> {t("Cancel")}</button>
      </div>
      <ProgressBar percent={p?.percent ?? null} />
      {kind === "tex" && p && (p.package || p.etaSecs != null) && (
        <div className="row small faint">
          {p.package && <span className="grow mono" style={{ overflow: "hidden", textOverflow: "ellipsis" }}>{p.step ? `${p.step} · ` : ""}{p.package}</span>}
          {p.etaSecs != null && <span>{fmtEta(p.etaSecs)}</span>}
        </div>
      )}
      {kind === "tex" && <LogBox lines={job.log} open={showLog} onToggle={() => setShowLog(!showLog)} />}
    </div>
  );
}

function LogBox({ lines, open, onToggle }: { lines: string[]; open: boolean; onToggle: () => void }) {
  const ref = useRef<HTMLPreElement>(null);
  useEffect(() => { if (open && ref.current) ref.current.scrollTop = ref.current.scrollHeight; }, [lines, open]);
  if (!lines.length) return null;
  return (
    <div>
      <button className="btn ghost small" onClick={onToggle}>{open ? t("Hide installer log") : t("Show installer log")}</button>
      {open && (
        <pre ref={ref} className="mono" style={{ margin: "4px 0 0", maxHeight: 180, overflow: "auto", fontSize: 11.5, background: "var(--panel-2)", border: "1px solid var(--border)", borderRadius: 6, padding: 8, whiteSpace: "pre-wrap", wordBreak: "break-word", userSelect: "text" }}>
          {lines.join("\n")}
        </pre>
      )}
    </div>
  );
}

function JobResult({ job }: { job: JobState }) {
  const [showLog, setShowLog] = useState(false);
  if (job.running) return null;
  if (job.error) {
    return (
      <div className="col" style={{ gap: 4, marginTop: 8 }}>
        <div className="small" style={{ color: "var(--danger)", whiteSpace: "pre-wrap", wordBreak: "break-word" }}><AlertTriangle size={13} style={{ verticalAlign: "-2px" }} /> {job.error}</div>
        <LogBox lines={job.log} open={showLog} onToggle={() => setShowLog(!showLog)} />
      </div>
    );
  }
  if (job.progress?.phase === "cancelled") return <div className="small muted" style={{ marginTop: 8 }}>{job.progress.message}</div>;
  if (job.done) return <div className="small" style={{ marginTop: 8, color: "var(--accent)" }}><CheckCircle2 size={13} style={{ verticalAlign: "-2px" }} /> {job.done}</div>;
  return null;
}

/** The parent folder of a path ("D:\a\b" → "D:\a", "D:\a" → "D:\", "/a" → "/"). */
function parentDir(p: string): string {
  const trimmed = p.replace(/[\\/]+$/, "");
  const parent = trimmed.replace(/[\\/][^\\/]*$/, "");
  if (/^[A-Za-z]:$/.test(parent)) return `${parent}\\`;
  return parent || (p.startsWith("/") ? "/" : p);
}

/** "Installs to <folder>", with Change… and (for a chosen folder) Use default. */
function InstallDir({ kind, path, custom, extra }: { kind: SetupKind; path: string; custom: boolean; extra?: ReactNode }) {
  const chooseDir = useSetup((s) => s.chooseDir);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const leaf = kind === "tex" ? "texlive" : "pandoc";
  // `path` is the TeX Live folder itself, or the pandoc executable inside its folder.
  const installFolder = kind === "tex" ? path : parentDir(path);
  const apply = async (folder: string | null) => {
    setBusy(true);
    setError(null);
    try { await chooseDir(kind, folder); } catch (e) { setError(errMsg(e)); } finally { setBusy(false); }
  };
  const change = async () => {
    const folder = await pickFolder({
      title: kind === "tex" ? t("Choose where to install TeX Live") : t("Choose where to install Pandoc"),
      defaultPath: parentDir(installFolder),
    }).catch((e) => { setError(errMsg(e)); return null; });
    if (folder) await apply(folder);
  };
  return (
    <div className="col" style={{ gap: 4 }}>
      <div className="row small faint" style={{ flexWrap: "wrap", gap: 6 }}>
        <span style={{ minWidth: 0 }}>
          {tx("Installs to {path}", { path: <span className="mono" style={{ wordBreak: "break-all" }}>{path}</span> })}{extra}
        </span>
        <button className="btn ghost small" disabled={busy} title={t("VellTeX installs into a “{folder}” folder inside the folder you choose", { folder: leaf })} onClick={change}>
          <FolderOpen size={13} /> {t("Change…")}
        </button>
        {custom && <button className="btn ghost small" disabled={busy} onClick={() => apply(null)}>{t("Use default")}</button>}
      </div>
      {error && (
        <div className="small" style={{ color: "var(--danger)", whiteSpace: "pre-wrap", wordBreak: "break-word" }}>
          <AlertTriangle size={13} style={{ verticalAlign: "-2px" }} /> {error}
        </div>
      )}
    </div>
  );
}

function Card({ title, badge, highlight, children, cardRef }: { title: string; badge: string; highlight: boolean; children: ReactNode; cardRef?: Ref<HTMLDivElement> }) {
  return (
    <div ref={cardRef} className="env-card" style={{ marginTop: 0, borderColor: highlight ? "var(--accent)" : undefined }}>
      <div className="row" style={{ marginBottom: 6 }}>
        <b style={{ fontSize: 14 }}>{title}</b>
        <span className="chip">{badge}</span>
      </div>
      {children}
    </div>
  );
}

// ------------------------------------------------------------------ manual instructions

function ManualFor({ os }: { os: OS }) {
  if (os === "windows") {
    return (
      <div className="col small" style={{ gap: 6 }}>
        <div><b>{t("TeX:")}</b> {tx("the {installer} (recommended, same as Overleaf) or {miktex}.", { installer: <Link href="https://tug.org/texlive/windows.html">{t("TeX Live installer")}</Link>, miktex: <Link href="https://miktex.org/download">MiKTeX</Link> })}</div>
        <div><b>{t("Pandoc:")}</b> {tx("the installer from {site}, or in a terminal:", { site: <Link href="https://pandoc.org/installing.html">pandoc.org</Link> })}</div>
        <Cmd text="winget install JohnMacFarlane.Pandoc" />
        <DockerManual os={os} />
      </div>
    );
  }
  if (os === "macos") {
    return (
      <div className="col small" style={{ gap: 6 }}>
        <div><b>{t("TeX:")}</b> {tx("{mactex} (the full TeX Live for Mac), or with Homebrew:", { mactex: <Link href="https://tug.org/mactex/">MacTeX</Link> })}</div>
        <Cmd text="brew install --cask mactex-no-gui" />
        <div><b>{t("Pandoc:")}</b> {tx("the installer from {site}, or:", { site: <Link href="https://pandoc.org/installing.html">pandoc.org</Link> })}</div>
        <Cmd text="brew install pandoc" />
        <DockerManual os={os} />
      </div>
    );
  }
  return (
    <div className="col small" style={{ gap: 6 }}>
      <div><b>{t("TeX:")}</b> {t("from your distribution (Debian/Ubuntu, Fedora):")}</div>
      <Cmd text="sudo apt install texlive-full" />
      <Cmd text="sudo dnf install texlive-scheme-full" />
      <div>{tx("or the newest release with the {installer}.", { installer: <Link href="https://tug.org/texlive/quickinstall.html">{t("TeX Live installer")}</Link> })}</div>
      <div><b>{t("Pandoc:")}</b></div>
      <Cmd text="sudo apt install pandoc" />
      <div>{tx("or the newer {file} from {site}.", { file: <code>.deb</code>, site: <Link href="https://github.com/jgm/pandoc/releases/latest">GitHub</Link> })}</div>
      <DockerManual os={os} />
    </div>
  );
}

function DockerManual({ os }: { os: OS }) {
  if (os === "linux") {
    return <div><b>{t("Docker:")}</b> {tx("install Docker Engine as described on {site}, then set up its {rootless}, which needs no administrator rights to compile.", { site: <Link href="https://docs.docker.com/engine/install/">docs.docker.com</Link>, rootless: <Link href="https://docs.docker.com/engine/security/rootless/">rootless mode</Link> })}</div>;
  }
  const site = <Link href={`https://docs.docker.com/desktop/setup/install/${os === "windows" ? "windows" : "mac"}-install/`}>docker.com</Link>;
  return (
    <>
      <div><b>{t("Docker:")}</b> {os === "windows" ? tx("the installer from {site}, or in a terminal:", { site }) : tx("the installer from {site}, or:", { site })}</div>
      <Cmd text={os === "windows" ? "winget install Docker.DockerDesktop" : "brew install --cask docker-desktop"} />
      <div className="faint">{t("Docker Desktop is free for personal use, education and small companies. Check its license for other uses.")}</div>
    </>
  );
}

function PerlHelp({ os }: { os: OS }) {
  return (
    <div className="small" style={{ marginTop: 8, padding: "8px 10px", borderRadius: 6, background: "var(--warn-soft)" }}>
      <AlertTriangle size={13} color="var(--warn)" style={{ verticalAlign: "-2px" }} /> {tx("The TeX Live installer needs {perl}, which was not found.", { perl: <b>Perl</b> })}
      {os === "macos" ? (
        <div className="col" style={{ gap: 4, marginTop: 6 }}>{t("macOS normally includes it in /usr/bin/perl. Install Apple's command line tools, then click Detect again:")}<Cmd text="xcode-select --install" /></div>
      ) : (
        <div className="col" style={{ gap: 4, marginTop: 6 }}>{t("Install it with your package manager, then click Detect again:")}<Cmd text="sudo apt install perl" /><Cmd text="sudo dnf install perl" /></div>
      )}
    </div>
  );
}

// ------------------------------------------------------------------ sandbox

/** Which projects compile in the sandbox (also in Settings → TeX distribution). */
export function SandboxMode() {
  const mode = useStore((s) => s.settings.sandbox.mode);
  const setSettings = useStore((s) => s.setSettings);
  const toast = useStore((s) => s.toast);
  return (
    <select className="select" value={mode} onChange={(e) => setSettings({ sandbox: { mode: e.target.value } }).catch((err) => toast(errMsg(err), "error"))}>
      <option value="off">{t("Never")}</option>
      <option value="untrusted">{t("Projects not created in VellTeX")}</option>
      <option value="always">{t("All projects")}</option>
    </select>
  );
}

export function SandboxModeHint() {
  const mode = useStore((s) => s.settings.sandbox.mode);
  if (mode === "off") return null;
  return <div className="small faint">{mode === "always" ? t("If the sandbox is not available, nothing is compiled.") : t("If the sandbox is not available, these projects are not compiled. You can decide for each project in Settings → This project.")}</div>;
}

const FULL_IMAGE = "texlive/texlive:latest";
const SMALL_IMAGE = "texlive/texlive:latest-small";

function dockerProblem(st: DockerStatus): string {
  switch (st.state) {
    case "notInstalled": return t("Docker is not installed. Everything compiles directly on this computer.");
    case "notRunning": return t("Docker is installed but not running. Start it, then click Detect again.");
    case "noPermission": return t("Your user account may not use Docker. Set up Docker's rootless mode, or ask the administrator of this computer.");
    case "windowsContainers": return t("Docker is set to Windows containers. Switch it to Linux containers from its icon in the taskbar.");
    case "remote": return t("Docker is connected to another computer, which cannot see your files. Switch to the local Docker context.");
    default: return t("Docker is ready, but its TeX Live has not been downloaded yet.");
  }
}

function DockerCard({ os, highlight, cardRef }: { os: OS; highlight: boolean; cardRef: Ref<HTMLDivElement> }) {
  const { docker, dockerStatus: st, pullImage } = useSetup();
  const mode = useStore((s) => s.settings.sandbox.mode);
  const ready = st?.state === "ready";
  const usable = ready || st?.state === "noImage";
  return (
    <Card title="Docker" badge={t("Optional · compiles in a sandbox")} highlight={highlight} cardRef={cardRef}>
      <div className="col" style={{ gap: 8 }}>
        <div className="small muted">{t("For documents you did not write yourself: TeX runs in a Docker container that has no network access, can only read the project, and can only write to its build folder.")}</div>
        {os === "macos" && <div className="small"><AlertTriangle size={13} color="var(--warn)" style={{ verticalAlign: "-2px" }} /> {t("The sandbox has not been tested on macOS yet.")}</div>}
        {!st ? <span className="spinner" /> : ready ? (
          <div className="col" style={{ gap: 2 }}>
            <div className="row small"><CheckCircle2 size={14} color="var(--accent)" /><b>{st.version}</b></div>
            <div className="small faint">{st.tex} · <span className="mono">{st.image}</span>{st.imageBytes != null && <> · {fmtSize(st.imageBytes)}</>}</div>
          </div>
        ) : (
          <div className="small"><AlertTriangle size={13} color="var(--warn)" style={{ verticalAlign: "-2px" }} /> {dockerProblem(st)}</div>
        )}
        {st?.detail && !ready && <div className="small faint" style={{ wordBreak: "break-word" }}>{st.detail}</div>}
        {st && (st.state === "notInstalled" || st.state === "noPermission") && <div className="col small" style={{ gap: 6 }}><DockerManual os={os} /></div>}
        {docker.running ? <JobProgress kind="docker" job={docker} /> : usable && (
          <>
            {!(ready && st.image === FULL_IMAGE) && (
              <div className="row" style={{ flexWrap: "wrap" }}>
                <button className={`btn ${ready ? "" : "primary"}`} onClick={() => pullImage(FULL_IMAGE)}><Download size={14} /> {t("Download TeX Live for Docker (recommended, about 3 GB, 10 GB on disk)")}</button>
                {!ready && <button className="btn" onClick={() => pullImage(SMALL_IMAGE)}>{t("Small version (about 0.7 GB, 2.5 GB on disk)")}</button>}
              </div>
            )}
            <div className="small faint">{t("The sandbox has its own TeX Live. Packages cannot be added to it later, so the small version only suits simple documents.")}</div>
          </>
        )}
        <JobResult job={docker} />
        {(usable || mode !== "off") && (
          <div className="col" style={{ gap: 4 }}>
            <label className="row small">{t("Compile in the sandbox")} <SandboxMode /></label>
            <SandboxModeHint />
          </div>
        )}
      </div>
    </Card>
  );
}

// ------------------------------------------------------------------ dialog

export default function SetupDialog({ focus, onClose }: { focus?: SetupKind; onClose: () => void }) {
  const { status, loading, tex, pandoc, docker, refresh, refreshDocker, installTex, installPandoc } = useSetup();
  const setDialog = useStore((s) => s.setDialog);
  const texRef = useRef<HTMLDivElement>(null);
  const pandocRef = useRef<HTMLDivElement>(null);
  const dockerRef = useRef<HTMLDivElement>(null);
  const dockerKnown = useSetup((s) => s.dockerStatus !== null);

  useEffect(() => { refresh(); refreshDocker(); }, [refresh, refreshDocker]);
  useEffect(() => {
    const el = focus === "pandoc" ? pandocRef.current : focus === "docker" ? dockerRef.current : focus === "tex" ? texRef.current : null;
    el?.scrollIntoView({ block: "nearest" });
  }, [focus, status !== null, dockerKnown]);

  const os: OS = status?.os ?? guessOs();
  const others = (["windows", "macos", "linux"] as OS[]).filter((o) => o !== os);
  const texSt = status?.tex;
  const pd = status?.pandoc;
  const perlMissing = !!status && status.perlNeeded && !status.perlFound;
  const texBlocked = !status || perlMissing || status.texliveDirInUse;

  return (
    <Dialog
      title={t("Accessories")}
      size="medium"
      onClose={onClose}
      footer={<>
        <button className="btn" disabled={loading} onClick={() => { refresh(true); refreshDocker(); }}>{loading ? <span className="spinner" /> : <RefreshCw size={14} />} {t("Detect again")}</button>
        <div style={{ flex: 1 }} />
        <button className="btn" onClick={onClose}>{tex.running || pandoc.running || docker.running ? t("Continue in background") : t("Close")}</button>
      </>}
    >
      <div className="col" style={{ gap: 14 }}>
        <div className="small muted">
          {t("Programs VellTeX works with. It installs TeX Live and Pandoc into your user folder unless you choose another folder: no administrator rights, no changes to PATH.")}
        </div>

        <Card title="TeX Live" badge={t("Required to compile")} highlight={focus === "tex"} cardRef={texRef}>
          {!status ? <span className="spinner" /> : texSt?.found ? (
            <div className="col" style={{ gap: 2 }}>
              <div className="row small"><CheckCircle2 size={14} color="var(--accent)" /><b>{texSt.name}</b>{texSt.managed && <span className="chip">{t("installed by VellTeX")}</span>}</div>
              <div className="small faint">{texSt.version}</div>
              <div className="small faint mono" style={{ wordBreak: "break-all" }}>{texSt.binDir}</div>
            </div>
          ) : (
            <div className="row small"><AlertTriangle size={14} color="var(--warn)" /><b>{t("No TeX distribution found.")}</b> {t("You need one to compile.")}</div>
          )}

          {tex.running ? <JobProgress kind="tex" job={tex} /> : status && (
            <div className="col" style={{ gap: 8, marginTop: 10 }}>
              {texSt?.found && <div className="small muted">{t("You already have a working TeX distribution, so this is optional.")}</div>}
              <div className="row" style={{ flexWrap: "wrap" }}>
                <button className={`btn ${texSt?.found ? "" : "primary"}`} disabled={texBlocked} onClick={() => installTex("small")}>
                  <Download size={14} /> {t("Install TeX Live (recommended, about 1 GB, 10–30 min)")}
                </button>
                <button className="btn" disabled={texBlocked} onClick={() => installTex("full")}>{t("Full TeX Live (about 5 GB, 1–2 h)")}</button>
              </div>
              <div className="small faint">
                {t("The recommended install has the common packages. Missing packages are installed automatically later: when a document needs one, VellTeX offers to install it (also in the Packages panel). The full install has everything, like Overleaf, and works offline.")}
              </div>
              <InstallDir
                kind="tex"
                path={status.installDirs.texlive}
                custom={status.installDirs.texliveCustom}
                extra={status.freeSpace != null && <> · {t("{size} free", { size: fmtSize(status.freeSpace) })}</>}
              />
              {status.installDirs.texliveWarning && (
                <div className="small" style={{ color: "var(--warn)" }}><AlertTriangle size={13} style={{ verticalAlign: "-2px" }} /> {status.installDirs.texliveWarning}</div>
              )}
              {status.texliveDirInUse && (
                <div className="small" style={{ color: "var(--warn)" }}>
                  {t("That folder already contains files, so VellTeX won't install into it: choose another folder, or delete that one first.")}
                  {!status.installDirs.texliveCustom && <>{" "}{t("If it holds a working TeX Live, click Detect again.")}</>}
                </div>
              )}
              {perlMissing && <PerlHelp os={os} />}
            </div>
          )}
          <JobResult job={tex} />
        </Card>

        <Card title="Pandoc" badge={t("Optional · best Word import/export")} highlight={focus === "pandoc"} cardRef={pandocRef}>
          {!status ? <span className="spinner" /> : pd?.found ? (
            <div className="col" style={{ gap: 2 }}>
              <div className="row small"><CheckCircle2 size={14} color="var(--accent)" /><b>{pd.version}</b>{pd.managed && <span className="chip">{t("installed by VellTeX")}</span>}</div>
              <div className="small faint mono" style={{ wordBreak: "break-all" }}>{pd.path}</div>
            </div>
          ) : (
            <div className="small muted"><AlertTriangle size={13} color="var(--warn)" style={{ verticalAlign: "-2px" }} /> {t("Not found. Word (.docx) import and export use the built-in converter; Pandoc gives more faithful equations and citations.")}</div>
          )}
          {pandoc.running ? <JobProgress kind="pandoc" job={pandoc} /> : status && (
            <div className="col" style={{ gap: 6, marginTop: 10 }}>
              <div className="row">
                <button className={`btn ${pd?.found || !texSt?.found ? "" : "primary"}`} onClick={installPandoc}><Download size={14} /> {pd?.found ? t("Install the latest Pandoc (~40 MB)") : t("Install Pandoc (~40 MB)")}</button>
              </div>
              <div className="small faint">{t("From the official GitHub release, checked against its published SHA-256 checksum.")}</div>
              <InstallDir kind="pandoc" path={status.installDirs.pandoc} custom={status.installDirs.pandocCustom} />
            </div>
          )}
          <JobResult job={pandoc} />
        </Card>

        <DockerCard os={os} highlight={focus === "docker"} cardRef={dockerRef} />

        <details>
          <summary style={{ cursor: "pointer", fontWeight: 600 }}>{t("Install manually instead")}</summary>
          <div className="col" style={{ gap: 10, marginTop: 10 }}>
            <div className="small muted">{t("{os} (this computer)", { os: OS_LABEL[os] })}</div>
            <ManualFor os={os} />
            {others.map((o) => (
              <details key={o}>
                <summary className="small" style={{ cursor: "pointer" }}>{OS_LABEL[o]}</summary>
                <div style={{ marginTop: 6 }}><ManualFor os={o} /></div>
              </details>
            ))}
            <div className="small muted">
              {tx("After installing, click {detect}. If VellTeX still does not find TeX, point it at the folder that contains {cmd} in {settings}.", {
                detect: <b>{t("Detect again")}</b>,
                cmd: <code>pdflatex</code>,
                settings: <a style={{ color: "var(--accent)", cursor: "pointer" }} onClick={() => setDialog({ kind: "settings", tab: "tex" })}>{t("Settings → TeX distribution")}</a>,
              })}
            </div>
          </div>
        </details>
      </div>
    </Dialog>
  );
}
