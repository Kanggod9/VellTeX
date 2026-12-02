// Guided setup: one-click installs of TeX Live and Pandoc, plus manual instructions per OS.
// Install state lives in a module-level store so an install keeps running (and reporting) when the
// dialog is closed and reopened.
import { useEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { CheckCircle2, AlertTriangle, Download, RefreshCw, ExternalLink, Copy, FolderOpen, X as XIcon } from "lucide-react";
import { api, errMsg, setupApi, type SetupKind, type SetupProgress, type SetupStatus } from "../api";
import { useStore } from "../store";
import { withDefaults } from "../settings";
import { pickFolder } from "../fileDialogs";
import { Dialog, fmtBytes } from "./ui";

const fmtSize = (n: number) => (n >= 1024 ** 3 ? `${(n / 1024 ** 3).toFixed(1)} GB` : fmtBytes(n));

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
    if (p.kind !== "tex" && p.kind !== "pandoc") return;
    useSetup.setState((s) => {
      const prev = s[p.kind];
      const finished = p.phase === "done" || p.phase === "error" || p.phase === "cancelled";
      return {
        [p.kind]: {
          ...prev,
          running: finished ? prev.running : true,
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

  refresh: async (redetect = false) => {
    ensureListener();
    set({ loading: true });
    try {
      if (redetect) await syncAppState(true);
      const status = await setupApi.status();
      set((s) => ({
        status,
        // An install may still be running from before the dialog (or the page) was reopened.
        tex: status.running.tex ? { ...s.tex, running: true } : s.tex,
        pandoc: status.running.pandoc ? { ...s.pandoc, running: true } : s.pandoc,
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
        useStore.getState().toast(`${st.name ?? "TeX Live"} is installed and selected.`, "success");
        set((s) => ({ tex: { ...s.tex, running: false, error: null, done: s.tex.done ?? `${st.name ?? "TeX Live"} is installed.` } }));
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
        useStore.getState().toast(`${st.version ?? "Pandoc"} is installed and selected for Word import/export.`, "success");
        set((s) => ({ pandoc: { ...s.pandoc, running: false, error: null, done: s.pandoc.done ?? `${st.version ?? "Pandoc"} is installed.` } }));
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
  if (secs < 60) return "less than a minute left";
  const m = Math.round(secs / 60);
  if (m < 60) return `about ${m} min left`;
  return `about ${Math.floor(m / 60)} h ${m % 60} min left`;
}

const PHASE_LABEL: Record<SetupProgress["phase"], string> = {
  download: "Downloading", extract: "Unpacking", install: "Installing", verify: "Checking",
  done: "Done", error: "Failed", cancelled: "Cancelled",
};

function ProgressBar({ percent }: { percent: number | null }) {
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
      <button className="btn ghost icon small" title="Copy" onClick={() => navigator.clipboard.writeText(text).then(() => toast("Copied.", "success")).catch(() => {})}><Copy size={13} /></button>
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
        <b>{p ? PHASE_LABEL[p.phase] : "Starting"}</b>
        <span className="grow muted" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{p?.message ?? "Starting…"}</span>
        <button className="btn small" onClick={() => cancel(kind)}><XIcon size={13} /> Cancel</button>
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
      <button className="btn ghost small" onClick={onToggle}>{open ? "Hide" : "Show"} installer log</button>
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
      title: kind === "tex" ? "Choose where to install TeX Live" : "Choose where to install Pandoc",
      defaultPath: parentDir(installFolder),
    }).catch((e) => { setError(errMsg(e)); return null; });
    if (folder) await apply(folder);
  };
  return (
    <div className="col" style={{ gap: 4 }}>
      <div className="row small faint" style={{ flexWrap: "wrap", gap: 6 }}>
        <span style={{ minWidth: 0 }}>
          Installs to <span className="mono" style={{ wordBreak: "break-all" }}>{path}</span>{extra}
        </span>
        <button className="btn ghost small" disabled={busy} title={`VellTeX installs into a "${leaf}" folder inside the folder you choose`} onClick={change}>
          <FolderOpen size={13} /> Change…
        </button>
        {custom && <button className="btn ghost small" disabled={busy} onClick={() => apply(null)}>Use default</button>}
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
        <div><b>TeX:</b> the <Link href="https://tug.org/texlive/windows.html">TeX Live installer</Link> (recommended, same as Overleaf) or <Link href="https://miktex.org/download">MiKTeX</Link>.</div>
        <div><b>Pandoc:</b> the installer from <Link href="https://pandoc.org/installing.html">pandoc.org</Link>, or in a terminal:</div>
        <Cmd text="winget install JohnMacFarlane.Pandoc" />
      </div>
    );
  }
  if (os === "macos") {
    return (
      <div className="col small" style={{ gap: 6 }}>
        <div><b>TeX:</b> <Link href="https://tug.org/mactex/">MacTeX</Link> (the full TeX Live for Mac), or with Homebrew:</div>
        <Cmd text="brew install --cask mactex-no-gui" />
        <div><b>Pandoc:</b> the installer from <Link href="https://pandoc.org/installing.html">pandoc.org</Link>, or:</div>
        <Cmd text="brew install pandoc" />
      </div>
    );
  }
  return (
    <div className="col small" style={{ gap: 6 }}>
      <div><b>TeX:</b> from your distribution (Debian/Ubuntu, Fedora):</div>
      <Cmd text="sudo apt install texlive-full" />
      <Cmd text="sudo dnf install texlive-scheme-full" />
      <div>or the newest release with the <Link href="https://tug.org/texlive/quickinstall.html">TeX Live installer</Link>.</div>
      <div><b>Pandoc:</b></div>
      <Cmd text="sudo apt install pandoc" />
      <div>or the newer <code>.deb</code> from <Link href="https://github.com/jgm/pandoc/releases/latest">GitHub</Link>.</div>
    </div>
  );
}

function PerlHelp({ os }: { os: OS }) {
  return (
    <div className="small" style={{ marginTop: 8, padding: "8px 10px", borderRadius: 6, background: "var(--warn-soft)" }}>
      <AlertTriangle size={13} color="var(--warn)" style={{ verticalAlign: "-2px" }} /> The TeX Live installer needs <b>Perl</b>, which was not found.
      {os === "macos" ? (
        <div className="col" style={{ gap: 4, marginTop: 6 }}>macOS normally includes it in /usr/bin/perl. Install Apple's command line tools, then click Detect again:<Cmd text="xcode-select --install" /></div>
      ) : (
        <div className="col" style={{ gap: 4, marginTop: 6 }}>Install it with your package manager, then click Detect again:<Cmd text="sudo apt install perl" /><Cmd text="sudo dnf install perl" /></div>
      )}
    </div>
  );
}

// ------------------------------------------------------------------ dialog

export default function SetupDialog({ focus, onClose }: { focus?: "tex" | "pandoc"; onClose: () => void }) {
  const { status, loading, tex, pandoc, refresh, installTex, installPandoc } = useSetup();
  const setDialog = useStore((s) => s.setDialog);
  const texRef = useRef<HTMLDivElement>(null);
  const pandocRef = useRef<HTMLDivElement>(null);

  useEffect(() => { refresh(); }, [refresh]);
  useEffect(() => {
    const el = focus === "pandoc" ? pandocRef.current : focus === "tex" ? texRef.current : null;
    el?.scrollIntoView({ block: "nearest" });
  }, [focus, status !== null]);

  const os: OS = status?.os ?? guessOs();
  const others = (["windows", "macos", "linux"] as OS[]).filter((o) => o !== os);
  const t = status?.tex;
  const pd = status?.pandoc;
  const perlMissing = !!status && status.perlNeeded && !status.perlFound;
  const texBlocked = !status || perlMissing || status.texliveDirInUse;

  return (
    <Dialog
      title="Set up VellTeX"
      size="medium"
      onClose={onClose}
      footer={<>
        <button className="btn" disabled={loading} onClick={() => refresh(true)}>{loading ? <span className="spinner" /> : <RefreshCw size={14} />} Detect again</button>
        <div style={{ flex: 1 }} />
        <button className="btn" onClick={onClose}>{tex.running || pandoc.running ? "Continue in background" : "Close"}</button>
      </>}
    >
      <style>{`@keyframes vt-setup-indet { from { left: -30%; } to { left: 100%; } } .vt-setup-indet { animation: vt-setup-indet 1.2s ease-in-out infinite; }`}</style>
      <div className="col" style={{ gap: 14 }}>
        <div className="small muted">
          VellTeX compiles your documents with a TeX distribution on this computer. Everything below installs into your user folder unless you choose another folder: no administrator rights, no changes to PATH.
        </div>

        <Card title="TeX Live" badge="Required to compile" highlight={focus === "tex"} cardRef={texRef}>
          {!status ? <span className="spinner" /> : t?.found ? (
            <div className="col" style={{ gap: 2 }}>
              <div className="row small"><CheckCircle2 size={14} color="var(--accent)" /><b>{t.name}</b>{t.managed && <span className="chip">installed by VellTeX</span>}</div>
              <div className="small faint">{t.version}</div>
              <div className="small faint mono" style={{ wordBreak: "break-all" }}>{t.binDir}</div>
            </div>
          ) : (
            <div className="row small"><AlertTriangle size={14} color="var(--warn)" /><b>No TeX distribution found.</b> You need one to compile.</div>
          )}

          {tex.running ? <JobProgress kind="tex" job={tex} /> : status && (
            <div className="col" style={{ gap: 8, marginTop: 10 }}>
              {t?.found && <div className="small muted">You already have a working TeX distribution, so this is optional.</div>}
              <div className="row" style={{ flexWrap: "wrap" }}>
                <button className={`btn ${t?.found ? "" : "primary"}`} disabled={texBlocked} onClick={() => installTex("small")}>
                  <Download size={14} /> Install TeX Live (recommended, about 1 GB, 10–30 min)
                </button>
                <button className="btn" disabled={texBlocked} onClick={() => installTex("full")}>Full TeX Live (about 5 GB, 1–2 h)</button>
              </div>
              <div className="small faint">
                The recommended install has the common packages. Missing packages are installed automatically later: when a document needs one, VellTeX offers to install it (also in the Packages panel). The full install has everything, like Overleaf, and works offline.
              </div>
              <InstallDir
                kind="tex"
                path={status.installDirs.texlive}
                custom={status.installDirs.texliveCustom}
                extra={status.freeSpace != null && <> · {fmtSize(status.freeSpace)} free</>}
              />
              {status.installDirs.texliveWarning && (
                <div className="small" style={{ color: "var(--warn)" }}><AlertTriangle size={13} style={{ verticalAlign: "-2px" }} /> {status.installDirs.texliveWarning}</div>
              )}
              {status.texliveDirInUse && (
                <div className="small" style={{ color: "var(--warn)" }}>
                  That folder already contains files, so VellTeX won't install into it: choose another folder, or delete that one first.
                  {!status.installDirs.texliveCustom && " If it holds a working TeX Live, click Detect again."}
                </div>
              )}
              {perlMissing && <PerlHelp os={os} />}
            </div>
          )}
          <JobResult job={tex} />
        </Card>

        <Card title="Pandoc" badge="Optional · best Word import/export" highlight={focus === "pandoc"} cardRef={pandocRef}>
          {!status ? <span className="spinner" /> : pd?.found ? (
            <div className="col" style={{ gap: 2 }}>
              <div className="row small"><CheckCircle2 size={14} color="var(--accent)" /><b>{pd.version}</b>{pd.managed && <span className="chip">installed by VellTeX</span>}</div>
              <div className="small faint mono" style={{ wordBreak: "break-all" }}>{pd.path}</div>
            </div>
          ) : (
            <div className="small muted"><AlertTriangle size={13} color="var(--warn)" style={{ verticalAlign: "-2px" }} /> Not found. Word (.docx) import and export use the built-in converter; Pandoc gives more faithful equations and citations.</div>
          )}
          {pandoc.running ? <JobProgress kind="pandoc" job={pandoc} /> : status && (
            <div className="col" style={{ gap: 6, marginTop: 10 }}>
              <div className="row">
                <button className={`btn ${pd?.found || !t?.found ? "" : "primary"}`} onClick={installPandoc}><Download size={14} /> {pd?.found ? "Install the latest Pandoc (~40 MB)" : "Install Pandoc (~40 MB)"}</button>
              </div>
              <div className="small faint">From the official GitHub release, checked against its published SHA-256 checksum.</div>
              <InstallDir kind="pandoc" path={status.installDirs.pandoc} custom={status.installDirs.pandocCustom} />
            </div>
          )}
          <JobResult job={pandoc} />
        </Card>

        <details>
          <summary style={{ cursor: "pointer", fontWeight: 600 }}>Install manually instead</summary>
          <div className="col" style={{ gap: 10, marginTop: 10 }}>
            <div className="small muted">{OS_LABEL[os]} (this computer)</div>
            <ManualFor os={os} />
            {others.map((o) => (
              <details key={o}>
                <summary className="small" style={{ cursor: "pointer" }}>{OS_LABEL[o]}</summary>
                <div style={{ marginTop: 6 }}><ManualFor os={o} /></div>
              </details>
            ))}
            <div className="small muted">
              After installing, click <b>Detect again</b>. If VellTeX still does not find TeX, point it at the folder that contains <code>pdflatex</code> in{" "}
              <a style={{ color: "var(--accent)", cursor: "pointer" }} onClick={() => setDialog({ kind: "settings", tab: "tex" })}>Settings → TeX distribution</a>.
            </div>
          </div>
        </details>
      </div>
    </Dialog>
  );
}
