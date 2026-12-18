import { useEffect, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { GitBranch, GitCommit, ArrowDown, ArrowUp, RefreshCw, UploadCloud as Github, Cloud, AlertTriangle, Check } from "lucide-react";
import { useStore } from "../store";
import { api, errMsg, type Commit, type GitStatus } from "../api";
import { docs, reloadDocFromDisk } from "../docs";
import { OS } from "../platform";
import { currentLocale, t, tn, tx } from "../i18n";

export default function GitPanel() {
  const { project, toast, setDialog, refreshTree, cloud, env } = useStore();
  const [st, setSt] = useState<GitStatus | null>(null);
  const [log, setLog] = useState<Commit[]>([]);
  const [msg, setMsg] = useState("");
  const [busy, setBusy] = useState<string | null>(null);

  const reload = async () => {
    if (!project) return;
    try {
      const s = await api.gitStatus(project.path);
      setSt(s);
      if (s.isRepo) setLog(await api.gitLog(project.path).catch(() => []));
    } catch (e) { toast(errMsg(e), "error"); }
  };
  useEffect(() => { reload(); }, [project?.path]);

  const act = async (action: string, arg?: string, ok?: string) => {
    if (!project) return;
    setBusy(action);
    try {
      await useStore.getState().saveAll();
      const out = await api.gitAction(project.path, action, arg);
      if (action === "commit") setMsg("");
      if (ok) toast(ok, "success");
      else if (out.trim()) toast(out.trim().split("\n").slice(-2).join(" "), "info");
      await reload();
      if (action === "pull" || action.startsWith("resolve")) {
        await refreshTree();
        // Reload open docs explicitly: `saveAll()` just ran within the watcher's 1500ms suppression window.
        let reloaded = false;
        for (const f of [...docs.keys()]) {
          try {
            if (await reloadDocFromDisk(project.path, f)) reloaded = true;
          } catch {
            // File may have been deleted by pull.
          }
        }
        if (reloaded) {
          useStore.getState().markDirty();
          useStore.getState().scheduleAutoCompile();
        }
      }
    } catch (e) {
      toast(errMsg(e), "error");
      await reload();
    } finally { setBusy(null); }
  };

  if (!project) return null;
  return (
    <>
      <div className="panel-head">
        <h3>{t("Collaborate")}</h3>
        <button className="btn ghost icon small" title={t("Refresh")} onClick={reload}><RefreshCw size={14} /></button>
      </div>
      <div className="panel-body" style={{ padding: 10 }}>
        <div className="col" style={{ gap: 6, marginBottom: 14 }}>
          <div className="row"><Cloud size={15} /><b>{t("Cloud folder")}</b></div>
          {cloud?.provider ? (
            <div className="small">{tx("This project is in your {provider} folder, so it syncs automatically. Collaborators who share the folder see your changes; files changed by sync reload automatically.", { provider: <b>{cloud.provider}</b> })}</div>
          ) : (
            <div className="small muted">{t("Not in a synced folder.")} {env?.cloud.length ? t("Detected: {list}. Use Share → Cloud to move or copy it there.", { list: [...new Set(env.cloud.map((c) => c.provider))].join(", ") }) : t("Install OneDrive, Google Drive or Dropbox to sync through the cloud.")}</div>
          )}
          {cloud?.otherEditor && <div className="small" style={{ color: "var(--warn)" }}><AlertTriangle size={12} /> {t("Also open by {who}. Avoid editing the same file at the same time.", { who: t("{user} on {host}", cloud.otherEditor) })}</div>}
          {cloud?.conflicts.length ? <div className="small" style={{ color: "var(--danger)" }}><AlertTriangle size={12} /> {t("Sync conflict copies: {list}", { list: cloud.conflicts.join(", ") })}</div> : null}
        </div>
        <div className="row" style={{ marginBottom: 6 }}><GitBranch size={15} /><b>Git</b></div>
        {!st ? <span className="spinner" /> : !st.gitAvailable ? (
          <div className="small muted">{t("Git is not installed.")} {OS === "macos" ? tx("Run {cmd} in Terminal (or {brew}), or see {link}.", { cmd: <code>xcode-select --install</code>, brew: <code>brew install git</code>, link: <a href="#" onClick={() => openUrl("https://git-scm.com/download/mac")}>git-scm.com</a> }) : OS === "linux" ? tx("Install it with your package manager, e.g. {cmd} ({more}).", { cmd: <code>sudo apt install git</code>, more: <a href="#" onClick={() => openUrl("https://git-scm.com/download/linux")}>{t("more")}</a> }) : <><a href="#" onClick={() => openUrl("https://git-scm.com/download/win")}>{t("Download Git for Windows")}</a>.</>}</div>
        ) : !st.isRepo ? (
          <div className="col">
            <div className="small muted">{t("Track versions and collaborate through GitHub, GitLab or Overleaf's Git integration.")}</div>
            <button className="btn primary" disabled={!!busy} onClick={() => act("init", undefined, t("Git repository created."))}>{t("Initialise Git repository")}</button>
          </div>
        ) : (
          <div className="col">
            <div className="row small">
              <span className="chip"><GitBranch size={11} /> {st.branch || "main"}</span>
              {st.upstream ? <span className="faint">↔ {st.upstream}</span> : <span className="faint">{t("no upstream")}</span>}
              {st.ahead > 0 && <span className="chip">↑{st.ahead}</span>}
              {st.behind > 0 && <span className="chip">↓{st.behind}</span>}
            </div>
            {(!st.userName || !st.userEmail) && (
              <button className="btn small" onClick={() => setDialog({ kind: "prompt", title: t("Git identity"), label: t("Name|email used for commits (e.g. Jane Doe|jane@uni.edu)"), value: `${st.userName}|${st.userEmail}`, onOk: (v) => act("set-identity", v, t("Identity saved for this repository.")) })}>{t("Set commit name & email")}</button>
            )}
            <div className="small muted">{tn("{n} changed file", "{n} changed files", st.files.length)}</div>
            <div style={{ maxHeight: 160, overflow: "auto" }}>
              {st.files.map((f) => (
                <div key={f.path} className="row small" style={{ padding: "2px 0" }}>
                  <span className="mono" style={{ width: 22, color: f.conflicted ? "var(--danger)" : "var(--warn)" }}>{f.status.trim() || "M"}</span>
                  <span className="grow" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", cursor: "pointer" }} onClick={() => useStore.getState().openFile(f.path)}>{f.path}</span>
                  {f.conflicted && (
                    <>
                      <button className="btn small" title={t("Keep my version")} onClick={() => act("resolve-ours", f.path)}>{t("Mine")}</button>
                      <button className="btn small" title={t("Take their version")} onClick={() => act("resolve-theirs", f.path)}>{t("Theirs")}</button>
                      <button className="btn small" title={t("I fixed the conflict markers by hand")} onClick={() => act("mark-resolved", f.path)}><Check size={12} /></button>
                    </>
                  )}
                </div>
              ))}
            </div>
            <textarea className="input" rows={2} placeholder={t("Commit message (what changed?)")} value={msg} onChange={(e) => setMsg(e.target.value)} />
            <div className="row">
              <button className="btn primary small grow" disabled={!!busy || st.files.length === 0} onClick={() => act("commit", msg, t("Committed."))}>{busy === "commit" ? <span className="spinner" /> : <GitCommit size={14} />} {t("Commit all")}</button>
            </div>
            <div className="row">
              <button className="btn small grow" disabled={!!busy || !st.remotes.length} onClick={() => act("pull")}>{busy === "pull" ? <span className="spinner" /> : <ArrowDown size={14} />} {t("Pull")}</button>
              <button className="btn small grow" disabled={!!busy || !st.remotes.length} onClick={() => act("push", undefined, t("Pushed."))}>{busy === "push" ? <span className="spinner" /> : <ArrowUp size={14} />} {t("Push")}</button>
            </div>
            {!st.remotes.length ? (
              <div className="col" style={{ marginTop: 6 }}>
                <div className="small muted">{t("No remote yet.")}</div>
                <button className="btn small" onClick={() => setDialog({ kind: "prompt", title: t("Add remote"), label: t("Remote URL (GitHub/GitLab/Overleaf git URL)"), value: "", onOk: (u) => act("set-remote", u.trim(), t("Remote added.")) })}>{t("Add remote URL…")}</button>
                {st.ghAvailable && <button className="btn small" onClick={() => setDialog({ kind: "prompt", title: t("Publish to GitHub (private)"), label: t("Repository name"), value: project.meta.name.replace(/\s+/g, "-"), onOk: (n) => act("publish-github", `${n}|private`, t("Published to GitHub.")) })}><Github size={14} /> {t("Publish to GitHub")}</button>}
              </div>
            ) : (
              <div className="small faint" style={{ wordBreak: "break-all" }}>{st.remotes.map((r) => `${r[0]}: ${r[1]}`).join("\n")}</div>
            )}
            {log.length > 0 && (
              <>
                <div className="row" style={{ marginTop: 10 }}><b className="small">{t("Recent commits")}</b></div>
                {log.slice(0, 30).map((c) => (
                  <div key={c.hash} className="small" style={{ padding: "4px 0", borderBottom: "1px solid var(--border)" }}>
                    <div>{c.subject}</div>
                    <div className="faint">{c.hash} · {c.author} · {new Date(c.date).toLocaleString(currentLocale())}</div>
                  </div>
                ))}
              </>
            )}
          </div>
        )}
      </div>
    </>
  );
}
