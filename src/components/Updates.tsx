// Settings → Updates, and the small "update available" notice shown after an automatic check.
import { useEffect, type ReactNode } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { AlertTriangle, CheckCircle2, Download, ExternalLink, RefreshCw, RotateCcw, X as XIcon } from "lucide-react";
import { errMsg } from "../api";
import { useStore } from "../store";
import { INSTALL_KIND_LABEL, INSTALL_NOTE, useUpdates } from "../updates";
import { ProgressBar } from "./SetupDialog";
import { fmtBytes } from "./ui";
import { currentLocale, t, tx } from "../i18n";

const fmtDate = (iso: string | null) => {
  if (!iso) return "";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString(currentLocale(), { year: "numeric", month: "short", day: "numeric" });
};

const releasePage = (version: string) => `https://github.com/Kanggod9/VellTeX/releases/tag/v${encodeURIComponent(version)}`;

/** `**bold**` and `code` inside a release-notes line. */
function inline(text: string): ReactNode[] {
  return text.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).filter(Boolean).map((part, i) => {
    if (part.startsWith("**") && part.endsWith("**")) return <b key={i}>{part.slice(2, -2)}</b>;
    if (part.startsWith("`") && part.endsWith("`")) return <code key={i}>{part.slice(1, -1)}</code>;
    return part;
  });
}

/** The release notes: headings, bullet points and paragraphs of plain Markdown. */
export function ReleaseNotes({ markdown }: { markdown: string }) {
  const lines = markdown.split(/\r?\n/).map((l) => l.trimEnd()).filter((l) => l.trim());
  if (!lines.length) return null;
  return (
    <div className="small" style={{ maxHeight: 220, overflow: "auto", overflowWrap: "anywhere", background: "var(--panel-2)", border: "1px solid var(--border)", borderRadius: 6, padding: "8px 12px", userSelect: "text" }}>
      {lines.map((l, i) => {
        const h = /^#{1,6}\s+(.*)$/.exec(l);
        if (h) return <div key={i} style={{ fontWeight: 600, margin: i ? "8px 0 4px" : "0 0 4px" }}>{inline(h[1])}</div>;
        const b = /^\s*[*-]\s+(.*)$/.exec(l);
        if (b) return <div key={i} style={{ display: "flex", gap: 6, margin: "3px 0" }}><span className="faint">•</span><span>{inline(b[1])}</span></div>;
        return <div key={i} style={{ margin: "3px 0" }}>{inline(l)}</div>;
      })}
    </div>
  );
}

export function UpdateSettings() {
  const u = useUpdates();
  const s = useStore();
  useEffect(() => { void u.loadInfo(); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  const info = u.info;
  const busy = u.phase === "checking" || u.phase === "downloading" || u.phase === "installing";
  const pct = u.progress?.total ? (100 * u.progress.downloaded) / u.progress.total : null;
  return (
    <div className="form-grid">
      <label>{t("Installed version")}</label>
      <div className="col" style={{ gap: 6 }}>
        <div className="row">
          <b>VellTeX {info?.currentVersion ?? s.env?.appVersion ?? ""}</b>
          {info && <span className="faint small">{t(INSTALL_KIND_LABEL[info.installKind])}</span>}
          <span className="grow" />
          <button className="btn" disabled={busy} onClick={() => void u.check()}>
            {u.phase === "checking" ? <span className="spinner" /> : <RefreshCw size={14} />} {t("Check for updates")}
          </button>
        </div>
        {u.checkedAt && <div className="faint small">{t("Last checked {time}", { time: new Date(u.checkedAt).toLocaleTimeString(currentLocale(), { hour: "2-digit", minute: "2-digit" }) })}</div>}
      </div>

      {u.phase !== "idle" && u.phase !== "checking" && (
        <>
          <label>{t("Status")}</label>
          <div className="col" style={{ gap: 8 }}>
            {u.phase === "upToDate" && <div className="small" style={{ color: "var(--accent)" }}><CheckCircle2 size={13} style={{ verticalAlign: "-2px" }} /> {t("VellTeX is up to date.")}</div>}
            {u.update && (u.phase === "available" || u.phase === "downloading" || u.phase === "ready" || u.phase === "installing") && (() => {
              const released = fmtDate(u.update.date);
              return (
              <>
                <div className="row small">
                  <Download size={14} />
                  <span className="grow">{released
                    ? tx("{version} is available (released {date}).", { version: <b>VellTeX {u.update.version}</b>, date: released })
                    : tx("{version} is available.", { version: <b>VellTeX {u.update.version}</b> })}</span>
                  <a href="#" onClick={(e) => { e.preventDefault(); openUrl(releasePage(u.update!.version)).catch((err) => s.toast(errMsg(err), "error")); }}>{t("Release page")} <ExternalLink size={11} style={{ verticalAlign: "-1px" }} /></a>
                </div>
                <ReleaseNotes markdown={u.update.notes} />
                {!info ? (
                  <div className="row small muted"><span className="spinner" /> {t("Checking install type…")}</div>
                ) : !info.canInstall ? (
                  <div className="col" style={{ gap: 6 }}>
                    <div className="small muted">{t(INSTALL_NOTE.unbundled)}</div>
                    <div><button className="btn primary" onClick={() => openUrl(releasePage(u.update!.version)).catch((err) => s.toast(errMsg(err), "error"))}><ExternalLink size={14} /> {t("Open the download page")}</button></div>
                  </div>
                ) : (
                  <>
                    {u.phase === "available" && <div><button className="btn primary" onClick={() => void u.download()}><Download size={14} /> {t("Download update")}</button></div>}
                    {u.phase === "downloading" && (
                      <div className="col" style={{ gap: 6 }}>
                        <div className="row small">
                          <span className="spinner" />
                          <span className="grow">{t("Downloading…")} {u.progress ? (u.progress.total ? t("{done} of {total}", { done: fmtBytes(u.progress.downloaded), total: fmtBytes(u.progress.total) }) : fmtBytes(u.progress.downloaded)) : ""}</span>
                          <button className="btn small" onClick={() => void u.cancel()}><XIcon size={13} /> {t("Cancel")}</button>
                        </div>
                        <ProgressBar percent={pct} />
                      </div>
                    )}
                    {(u.phase === "ready" || u.phase === "installing") && (
                      <div className="col" style={{ gap: 6 }}>
                        <div className="small" style={{ color: "var(--accent)" }}><CheckCircle2 size={13} style={{ verticalAlign: "-2px" }} /> {t("Downloaded, and its signature checks out.")}</div>
                        <div className="small muted">{info ? t(INSTALL_NOTE[info.installKind]) : ""}</div>
                        <div>
                          <button className="btn primary" disabled={u.phase === "installing"} onClick={() => void u.install()}>
                            {u.phase === "installing" ? <span className="spinner" /> : <RotateCcw size={14} />} {t("Restart and update")}
                          </button>
                        </div>
                      </div>
                    )}
                  </>
                )}
              </>
              );
            })()}
            {u.error && (
              <div className="small" style={{ color: "var(--danger)", whiteSpace: "pre-wrap", wordBreak: "break-word", userSelect: "text" }}>
                <AlertTriangle size={13} style={{ verticalAlign: "-2px" }} /> {u.error}
              </div>
            )}
          </div>
        </>
      )}

      <label>{t("Automatic checks")}</label>
      <label className="check">
        <input type="checkbox" checked={s.settings.updates.autoCheck} onChange={(e) => { s.setSettings({ updates: { autoCheck: e.target.checked } }).catch((err) => s.toast(errMsg(err), "error")); }} /> {t("Check for updates when VellTeX starts, and once a day")}
      </label>
      <div />
      <div className="hint-text">
        {t("VellTeX asks github.com/Kanggod9/VellTeX for the newest release; nothing about you or your projects is sent. Updates only download when you click Download, and every download must carry VellTeX's release signature, or it is discarded before anything is installed.")}
      </div>
    </div>
  );
}

/** Bottom-corner card after an automatic check found a new version. */
export function UpdateNotice() {
  const u = useUpdates();
  const dialog = useStore((s) => s.dialog);
  const setDialog = useStore((s) => s.setDialog);
  const show = u.update && (u.phase === "available" || u.phase === "downloading" || u.phase === "ready") && u.dismissed !== u.update.version && !dialog;
  if (!show || !u.update) return null;
  return (
    <div className="update-notice" role="status">
      <div className="row">
        <Download size={15} style={{ color: "var(--accent)" }} />
        <b className="grow">{t("VellTeX {version} is available", { version: u.update.version })}</b>
        <button className="btn ghost small" title={t("Later")} onClick={u.dismiss}><XIcon size={13} /></button>
      </div>
      <div className="small muted">
        {u.phase === "ready" ? t("Downloaded and ready to install.") : u.phase === "downloading" ? t("Downloading…") : u.info?.currentVersion ? t("You have {version}.", { version: u.info.currentVersion }) : t("You have an older version.")}
      </div>
      <div className="row" style={{ justifyContent: "flex-end" }}>
        <button className="btn small" onClick={u.dismiss}>{t("Later")}</button>
        <button className="btn primary small" onClick={() => setDialog({ kind: "settings", tab: "updates" })}>{u.phase === "ready" ? t("Install…") : t("See what's new")}</button>
      </div>
    </div>
  );
}
