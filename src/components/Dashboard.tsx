import { useEffect, useMemo, useState } from "react";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  Plus, FolderOpen, FileArchive, GitBranch, Search, Archive, Clock, Layers, Cloud, Settings as Gear, Copy,
  Download, Trash2, Pencil, ArchiveRestore, FolderInput, CheckCircle2, AlertTriangle, LayoutTemplate, FileText,
  Radio,
} from "lucide-react";
import { api, errMsg, type ProjectInfo } from "../api";
import { useStore, ENGINE_LABEL } from "../store";
import { MenuButton, fmtTime } from "./ui";
import { pickFile } from "../fileDialogs";
import { fileManager, trash } from "../platform";
import { t } from "../i18n";

type Filter = "all" | "recent" | "archived" | "cloud" | "git";

export default function Dashboard() {
  const env = useStore((s) => s.env);
  const openProject = useStore((s) => s.openProject);
  const setDialog = useStore((s) => s.setDialog);
  const toast = useStore((s) => s.toast);
  const [projects, setProjects] = useState<ProjectInfo[] | null>(null);
  const [filter, setFilter] = useState<Filter>("all");
  const [q, setQ] = useState("");

  const reload = () => api.listProjects().then(setProjects).catch((e) => toast(errMsg(e), "error"));
  useEffect(() => {
    reload();
    const fn = () => reload();
    window.addEventListener("vt-projects-changed", fn);
    return () => window.removeEventListener("vt-projects-changed", fn);
  }, []);

  const list = useMemo(() => {
    let l = projects ?? [];
    const now = Date.now();
    if (filter === "archived") l = l.filter((p) => p.meta.archived);
    else l = l.filter((p) => !p.meta.archived);
    if (filter === "recent") l = l.filter((p) => now - (p.meta.lastOpened || p.modified) < 14 * 86400_000);
    if (filter === "cloud") l = l.filter((p) => p.cloud);
    if (filter === "git") l = l.filter((p) => p.isGit);
    if (q.trim()) {
      const t = q.toLowerCase();
      l = l.filter((p) => p.meta.name.toLowerCase().includes(t) || p.path.toLowerCase().includes(t) || p.meta.tags.some((x) => x.toLowerCase().includes(t)));
    }
    return l;
  }, [projects, filter, q]);

  const importZip = async () => {
    const f = await openDialog({ title: t("Import an Overleaf / LaTeX project zip"), filters: [{ name: t("Zip archive"), extensions: ["zip"] }] });
    if (!f) return;
    try {
      const p = await api.importZip(f as string);
      toast(t("Imported “{name}” (main file: {main}, {engine}).", { name: p.meta.name, main: p.meta.mainFile, engine: ENGINE_LABEL[p.meta.engine] ?? p.meta.engine }), "success");
      openProject(p.path);
    } catch (e) { toast(errMsg(e), "error"); }
  };
  const importDocx = async () => {
    const f = await pickFile({ title: t("Import a Word document"), filters: [{ name: t("Word document"), extensions: ["docx", "docm"] }] });
    if (!f) return;
    toast(t("Converting the Word document to LaTeX…"));
    try {
      const { project, report } = await api.docxImport(f);
      await openProject(project.path);
      toast(t("Converted “{name}” to LaTeX with {converter}.", { name: project.meta.name, converter: report.converter }), "success");
      if (report.warnings.length) {
        setDialog({ kind: "report", title: t("Word import notes"), intro: t("The document was converted with {converter}. Check these points:", { converter: report.converter }), items: report.warnings });
      }
    } catch (e) { toast(errMsg(e), "error"); }
  };
  const openFolder = async () => {
    const f = await openDialog({ directory: true, title: t("Open a LaTeX project folder") });
    if (!f) return;
    try {
      const p = await api.importFolder(f as string);
      openProject(p.path);
    } catch (e) { toast(errMsg(e), "error"); }
  };
  const cloneGit = () =>
    setDialog({
      kind: "prompt", title: t("Clone from Git"), label: t("Repository URL (GitHub, GitLab, Overleaf Git bridge…)"), value: "", okText: t("Clone"),
      onOk: async (url) => {
        toast(t("Cloning…"));
        try { const p = await api.gitClone(url.trim()); openProject(p.path); } catch (e) { toast(errMsg(e), "error"); }
      },
    });

  const newItems = [
    { label: t("Blank project"), icon: <Plus size={14} />, onClick: () => setDialog({ kind: "newProject", mode: "blank" }) },
    { label: t("From a template…"), icon: <LayoutTemplate size={14} />, onClick: () => setDialog({ kind: "templates" }) },
    { divider: true },
    { label: t("Import Overleaf / zip…"), icon: <FileArchive size={14} />, onClick: importZip },
    { label: t("Import Word document (.docx)…"), icon: <FileText size={14} />, onClick: importDocx },
    { label: t("Join a shared project…"), icon: <Radio size={14} />, onClick: () => setDialog({ kind: "join" }) },
    { label: t("Open existing folder…"), icon: <FolderOpen size={14} />, onClick: openFolder },
    { label: t("Clone from Git…"), icon: <GitBranch size={14} />, onClick: cloneGit },
  ];

  const act = async (fn: () => Promise<unknown>, ok?: string) => {
    try { await fn(); if (ok) toast(ok, "success"); reload(); } catch (e) { toast(errMsg(e), "error"); }
  };

  const tex = env?.tex;
  return (
    <div className="dash">
      <div className="dash-side">
        <div className="row" style={{ padding: "0 6px 14px", gap: 10 }}>
          <img src="/logo.svg" width={30} height={30} alt="" />
          <div>
            <div style={{ fontWeight: 800, fontSize: 16 }}>VellTeX</div>
            <div className="faint small">{t("Local LaTeX, no limits")}</div>
          </div>
        </div>
        <MenuButton className="btn primary" label={<><Plus size={16} /> {t("New project")}</>} items={newItems} />
        <div style={{ height: 10 }} />
        {([
          ["all", t("All projects"), <Layers size={15} />],
          ["recent", t("Recent"), <Clock size={15} />],
          ["cloud", t("In cloud folders"), <Cloud size={15} />],
          ["git", t("Git repositories"), <GitBranch size={15} />],
          ["archived", t("Archived"), <Archive size={15} />],
        ] as const).map(([k, label, icon]) => (
          <div key={k} className={`nav ${filter === k ? "on" : ""}`} onClick={() => setFilter(k)}>{icon}{label}</div>
        ))}
        <div style={{ flex: 1 }} />
        <div className="nav" onClick={() => setDialog({ kind: "setup" })}><Download size={15} /> {t("Set up TeX & Pandoc")}</div>
        <div className="nav" onClick={() => setDialog({ kind: "settings" })}><Gear size={15} /> {t("Settings")}</div>
        <div className="env-card small">
          {tex ? (
            <div className="col" style={{ gap: 4 }}>
              <div className="row"><CheckCircle2 size={14} color="var(--accent)" /><b>{tex.name}</b></div>
              <div className="faint" title={tex.binDir}>{tex.bundled ? t("Bundled portable install") : tex.binDir}</div>
              <div className="faint">{t("{tools} tools · {engines}/4 engines", { tools: Object.keys(tex.tools).length, engines: ["pdflatex", "xelatex", "lualatex", "biber"].filter((e) => tex.tools[e]).length })}</div>
            </div>
          ) : env ? (
            <div className="col" style={{ gap: 6 }}>
              <div className="row"><AlertTriangle size={14} color="var(--warn)" /><b>{t("No TeX found")}</b></div>
              <button className="btn small" onClick={() => setDialog({ kind: "setup", focus: "tex" })}>{t("Set up TeX…")}</button>
            </div>
          ) : <span className="spinner" />}
        </div>
      </div>
      <div className="dash-main">
        <div className="row">
          <div className="grow">
            <h1>{filter === "archived" ? t("Archived projects") : t("Projects")}</h1>
            <div className="muted small">{t("Stored in {folder}", { folder: env?.projectsRoot ?? "" })}</div>
          </div>
          <div className="row" style={{ width: 320 }}>
            <Search size={15} className="muted" />
            <input className="input grow" placeholder={t("Search projects…")} value={q} onChange={(e) => setQ(e.target.value)} />
          </div>
        </div>
        {projects === null ? <div className="empty"><span className="spinner" /></div> : list.length === 0 ? (
          <div className="empty" style={{ marginTop: 60 }}>
            <p style={{ fontSize: 15 }}>{q ? t("No matching projects.") : t("No projects yet.")}</p>
            <div className="row" style={{ justifyContent: "center" }}>
              <button className="btn primary" onClick={() => setDialog({ kind: "templates" })}><LayoutTemplate size={15} /> {t("Start from a template")}</button>
              <button className="btn" onClick={importZip}><FileArchive size={15} /> {t("Import Overleaf zip")}</button>
              <button className="btn" onClick={openFolder}><FolderOpen size={15} /> {t("Open folder")}</button>
            </div>
          </div>
        ) : (
          <table className="proj-table">
            <thead>
              <tr><th>{t("Title")}</th><th>{t("Compiler")}</th><th>{t("Location")}</th><th>{t("Last modified")}</th><th style={{ width: 200 }} /></tr>
            </thead>
            <tbody>
              {list.map((p) => (
                <tr key={p.path} onDoubleClick={() => { if (p.exists) openProject(p.path); else toast(t("This folder no longer exists."), "error"); }}>
                  <td>
                    <div className="pname" onClick={(e) => { e.stopPropagation(); if (p.exists) openProject(p.path); else toast(t("This folder no longer exists."), "error"); }} onDoubleClick={(e) => e.stopPropagation()}>{p.meta.name}</div>
                    <div className="faint small">{p.meta.mainFile}{p.meta.tags.map((t) => <span key={t} className="chip" style={{ marginLeft: 6 }}>{t}</span>)}</div>
                  </td>
                  <td className="muted">{ENGINE_LABEL[p.meta.engine] ?? p.meta.engine}</td>
                  <td>
                    <div className="row small">
                      {p.cloud && <span className="chip"><Cloud size={11} /> {p.cloud}</span>}
                      {p.isGit && <span className="chip"><GitBranch size={11} /> Git</span>}
                      {!p.exists && <span className="chip" style={{ color: "var(--danger)" }}>{t("missing")}</span>}
                      {!p.cloud && !p.isGit && p.exists && <span className="faint">{t("Local")}</span>}
                    </div>
                  </td>
                  <td className="muted">{fmtTime(p.modified)}</td>
                  <td>
                    <div className="actions">
                      <button className="btn ghost icon small" title={t("Show in {fileManager}", { fileManager: fileManager() })} onClick={() => api.openFolder(p.path).catch((e) => toast(errMsg(e), "error"))}><FolderInput size={14} /></button>
                      <button className="btn ghost icon small" title={t("Rename")} onClick={() => setDialog({ kind: "prompt", title: t("Rename project"), label: t("New name"), value: p.meta.name, onOk: (v) => act(() => api.renameProject(p.path, v)) })}><Pencil size={14} /></button>
                      <button className="btn ghost icon small" title={t("Duplicate")} onClick={() => setDialog({ kind: "prompt", title: t("Duplicate project"), label: t("Name of the copy"), value: t("{name} (copy)", { name: p.meta.name }), onOk: (v) => act(() => api.duplicateProject(p.path, v), t("Project duplicated.")) })}><Copy size={14} /></button>
                      <button className="btn ghost icon small" title={t("Download as Overleaf-ready zip")} onClick={async () => {
                        const dest = await saveDialog({ defaultPath: `${p.meta.name}.zip`, filters: [{ name: "Zip", extensions: ["zip"] }] });
                        if (dest) act(() => api.exportZip(p.path, dest), t("Zip saved. Upload it on Overleaf via New Project → Upload Project."));
                      }}><Download size={14} /></button>
                      <button className="btn ghost icon small" title={p.meta.archived ? t("Restore") : t("Archive")} onClick={() => act(() => api.updateProjectMeta(p.path, { ...p.meta, archived: !p.meta.archived }))}>{p.meta.archived ? <ArchiveRestore size={14} /> : <Archive size={14} />}</button>
                      <button className="btn ghost icon small" title={t("Move to {trash}", { trash: trash() })} onClick={() => setDialog({
                        kind: "confirm", title: t("Move the project to the {trash}?", { trash: trash() }), danger: true, okText: t("Move to {trash}", { trash: trash() }),
                        message: t("“{name}” ({path}) will be moved to the {trash}. You can restore it from there.", { name: p.meta.name, path: p.path, trash: trash() }),
                        onOk: () => act(() => p.exists ? api.trashProject(p.path) : api.forgetProject(p.path), t("Moved to the {trash}.", { trash: trash() })),
                      })}><Trash2 size={14} /></button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
