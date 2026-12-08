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
import { FILE_MANAGER, TRASH } from "../platform";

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
    const f = await openDialog({ title: "Import an Overleaf / LaTeX project zip", filters: [{ name: "Zip archive", extensions: ["zip"] }] });
    if (!f) return;
    try {
      const p = await api.importZip(f as string);
      toast(`Imported "${p.meta.name}" (main file: ${p.meta.mainFile}, ${ENGINE_LABEL[p.meta.engine] ?? p.meta.engine}).`, "success");
      openProject(p.path);
    } catch (e) { toast(errMsg(e), "error"); }
  };
  const importDocx = async () => {
    const f = await pickFile({ title: "Import a Word document", filters: [{ name: "Word document", extensions: ["docx", "docm"] }] });
    if (!f) return;
    toast("Converting the Word document to LaTeX…");
    try {
      const { project, report } = await api.docxImport(f);
      await openProject(project.path);
      toast(`Converted "${project.meta.name}" to LaTeX with ${report.converter}.`, "success");
      if (report.warnings.length) {
        setDialog({ kind: "report", title: "Word import notes", intro: `The document was converted with ${report.converter}. Check these points:`, items: report.warnings });
      }
    } catch (e) { toast(errMsg(e), "error"); }
  };
  const openFolder = async () => {
    const f = await openDialog({ directory: true, title: "Open a LaTeX project folder" });
    if (!f) return;
    try {
      const p = await api.importFolder(f as string);
      openProject(p.path);
    } catch (e) { toast(errMsg(e), "error"); }
  };
  const cloneGit = () =>
    setDialog({
      kind: "prompt", title: "Clone from Git", label: "Repository URL (GitHub, GitLab, Overleaf Git bridge…)", value: "", okText: "Clone",
      onOk: async (url) => {
        toast("Cloning…");
        try { const p = await api.gitClone(url.trim()); openProject(p.path); } catch (e) { toast(errMsg(e), "error"); }
      },
    });

  const newItems = [
    { label: "Blank project", icon: <Plus size={14} />, onClick: () => setDialog({ kind: "newProject", mode: "blank" }) },
    { label: "From a template…", icon: <LayoutTemplate size={14} />, onClick: () => setDialog({ kind: "templates" }) },
    { divider: true },
    { label: "Import Overleaf / zip…", icon: <FileArchive size={14} />, onClick: importZip },
    { label: "Import Word document (.docx)…", icon: <FileText size={14} />, onClick: importDocx },
    { label: "Join a shared project…", icon: <Radio size={14} />, onClick: () => setDialog({ kind: "join" }) },
    { label: "Open existing folder…", icon: <FolderOpen size={14} />, onClick: openFolder },
    { label: "Clone from Git…", icon: <GitBranch size={14} />, onClick: cloneGit },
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
            <div className="faint small">Local LaTeX, no limits</div>
          </div>
        </div>
        <MenuButton className="btn primary" label={<><Plus size={16} /> New project</>} items={newItems} />
        <div style={{ height: 10 }} />
        {([
          ["all", "All projects", <Layers size={15} />],
          ["recent", "Recent", <Clock size={15} />],
          ["cloud", "In cloud folders", <Cloud size={15} />],
          ["git", "Git repositories", <GitBranch size={15} />],
          ["archived", "Archived", <Archive size={15} />],
        ] as const).map(([k, label, icon]) => (
          <div key={k} className={`nav ${filter === k ? "on" : ""}`} onClick={() => setFilter(k)}>{icon}{label}</div>
        ))}
        <div style={{ flex: 1 }} />
        <div className="nav" onClick={() => setDialog({ kind: "setup" })}><Download size={15} /> Set up TeX &amp; Pandoc</div>
        <div className="nav" onClick={() => setDialog({ kind: "settings" })}><Gear size={15} /> Settings</div>
        <div className="env-card small">
          {tex ? (
            <div className="col" style={{ gap: 4 }}>
              <div className="row"><CheckCircle2 size={14} color="var(--accent)" /><b>{tex.name}</b></div>
              <div className="faint" title={tex.binDir}>{tex.bundled ? "Bundled portable install" : tex.binDir}</div>
              <div className="faint">{Object.keys(tex.tools).length} tools · {["pdflatex", "xelatex", "lualatex", "biber"].filter((t) => tex.tools[t]).length}/4 engines</div>
            </div>
          ) : env ? (
            <div className="col" style={{ gap: 6 }}>
              <div className="row"><AlertTriangle size={14} color="var(--warn)" /><b>No TeX found</b></div>
              <button className="btn small" onClick={() => setDialog({ kind: "setup", focus: "tex" })}>Set up TeX…</button>
            </div>
          ) : <span className="spinner" />}
        </div>
      </div>
      <div className="dash-main">
        <div className="row">
          <div className="grow">
            <h1>{filter === "archived" ? "Archived projects" : "Projects"}</h1>
            <div className="muted small">Stored in {env?.projectsRoot}</div>
          </div>
          <div className="row" style={{ width: 320 }}>
            <Search size={15} className="muted" />
            <input className="input grow" placeholder="Search projects…" value={q} onChange={(e) => setQ(e.target.value)} />
          </div>
        </div>
        {projects === null ? <div className="empty"><span className="spinner" /></div> : list.length === 0 ? (
          <div className="empty" style={{ marginTop: 60 }}>
            <p style={{ fontSize: 15 }}>{q ? "No matching projects." : "No projects yet."}</p>
            <div className="row" style={{ justifyContent: "center" }}>
              <button className="btn primary" onClick={() => setDialog({ kind: "templates" })}><LayoutTemplate size={15} /> Start from a template</button>
              <button className="btn" onClick={importZip}><FileArchive size={15} /> Import Overleaf zip</button>
              <button className="btn" onClick={openFolder}><FolderOpen size={15} /> Open folder</button>
            </div>
          </div>
        ) : (
          <table className="proj-table">
            <thead>
              <tr><th>Title</th><th>Compiler</th><th>Location</th><th>Last modified</th><th style={{ width: 200 }} /></tr>
            </thead>
            <tbody>
              {list.map((p) => (
                <tr key={p.path} onDoubleClick={() => { if (p.exists) openProject(p.path); else toast("This folder no longer exists.", "error"); }}>
                  <td>
                    <div className="pname" onClick={(e) => { e.stopPropagation(); if (p.exists) openProject(p.path); else toast("This folder no longer exists.", "error"); }} onDoubleClick={(e) => e.stopPropagation()}>{p.meta.name}</div>
                    <div className="faint small">{p.meta.mainFile}{p.meta.tags.map((t) => <span key={t} className="chip" style={{ marginLeft: 6 }}>{t}</span>)}</div>
                  </td>
                  <td className="muted">{ENGINE_LABEL[p.meta.engine] ?? p.meta.engine}</td>
                  <td>
                    <div className="row small">
                      {p.cloud && <span className="chip"><Cloud size={11} /> {p.cloud}</span>}
                      {p.isGit && <span className="chip"><GitBranch size={11} /> Git</span>}
                      {!p.exists && <span className="chip" style={{ color: "var(--danger)" }}>missing</span>}
                      {!p.cloud && !p.isGit && p.exists && <span className="faint">Local</span>}
                    </div>
                  </td>
                  <td className="muted">{fmtTime(p.modified)}</td>
                  <td>
                    <div className="actions">
                      <button className="btn ghost icon small" title={`Show in ${FILE_MANAGER}`} onClick={() => api.openFolder(p.path).catch((e) => toast(errMsg(e), "error"))}><FolderInput size={14} /></button>
                      <button className="btn ghost icon small" title="Rename" onClick={() => setDialog({ kind: "prompt", title: "Rename project", label: "New name", value: p.meta.name, onOk: (v) => act(() => api.renameProject(p.path, v)) })}><Pencil size={14} /></button>
                      <button className="btn ghost icon small" title="Duplicate" onClick={() => setDialog({ kind: "prompt", title: "Duplicate project", label: "Name of the copy", value: `${p.meta.name} (copy)`, onOk: (v) => act(() => api.duplicateProject(p.path, v), "Project duplicated.") })}><Copy size={14} /></button>
                      <button className="btn ghost icon small" title="Download as Overleaf-ready zip" onClick={async () => {
                        const dest = await saveDialog({ defaultPath: `${p.meta.name}.zip`, filters: [{ name: "Zip", extensions: ["zip"] }] });
                        if (dest) act(() => api.exportZip(p.path, dest), "Zip saved. Upload it on Overleaf via New Project → Upload Project.");
                      }}><Download size={14} /></button>
                      <button className="btn ghost icon small" title={p.meta.archived ? "Restore" : "Archive"} onClick={() => act(() => api.updateProjectMeta(p.path, { ...p.meta, archived: !p.meta.archived }))}>{p.meta.archived ? <ArchiveRestore size={14} /> : <Archive size={14} />}</button>
                      <button className="btn ghost icon small" title={`Move to ${TRASH}`} onClick={() => setDialog({
                        kind: "confirm", title: `Move project to the ${TRASH}?`, danger: true, okText: `Move to ${TRASH}`,
                        message: `"${p.meta.name}" (${p.path}) will be moved to the ${TRASH}. You can restore it from there.`,
                        onOk: () => act(() => p.exists ? api.trashProject(p.path) : api.forgetProject(p.path), `Moved to the ${TRASH}.`),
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
