import { useEffect, useMemo, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { Search, Download, Upload, RefreshCw, CheckCircle2 } from "lucide-react";
import { useStore } from "../store";
import { api, errMsg, type PackageInfo } from "../api";

export default function PackagesPanel() {
  const { env, project, toast, refreshTree } = useStore();
  const [installed, setInstalled] = useState<PackageInfo[] | null>(null);
  const [q, setQ] = useState("");
  const [remote, setRemote] = useState<PackageInfo[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  useEffect(() => {
    if (env?.tex) api.pkgInstalled().then(setInstalled).catch((e) => toast(errMsg(e), "error"));
  }, [env?.tex?.binDir, env?.tex?.kind]);

  const filtered = useMemo(() => {
    if (!installed) return [];
    const t = q.toLowerCase();
    return t ? installed.filter((p) => p.name.toLowerCase().includes(t) || p.description.toLowerCase().includes(t)).slice(0, 300) : installed.slice(0, 200);
  }, [installed, q]);

  const searchRemote = async () => {
    setBusy("search");
    try { setRemote(await api.pkgSearch(q)); } catch (e) { toast(errMsg(e), "error"); } finally { setBusy(null); }
  };
  const install = async (name: string) => {
    setBusy(name);
    try {
      await api.pkgInstall([name]);
      toast(`Installed ${name}.`, "success");
      setInstalled(await api.pkgInstalled(true));
      setRemote((r) => r?.map((p) => (p.name === name ? { ...p, installed: true } : p)) ?? null);
    } catch (e) { toast(errMsg(e), "error"); } finally { setBusy(null); }
  };
  const importLocal = async (scope: "project" | "global") => {
    const files = await openDialog({ multiple: true, title: "Choose downloaded package files (.sty, .cls, .bst, .zip, .ins, fonts…)", filters: [{ name: "TeX packages", extensions: ["sty", "cls", "bst", "zip", "ins", "dtx", "def", "cfg", "bbx", "cbx", "otf", "ttf", "clo"] }] });
    if (!files) return;
    setBusy("import");
    try {
      const r = await api.pkgImport((Array.isArray(files) ? files : [files]) as string[], scope, project?.path);
      toast(`Imported ${r.installedFiles.length} file(s) into ${scope === "project" ? "this project" : r.target}. ${r.notes.join(" ")}`, "success");
      if (scope === "project") refreshTree();
    } catch (e) { toast(errMsg(e), "error"); } finally { setBusy(null); }
  };

  const tex = env?.tex;
  return (
    <>
      <div className="panel-head"><h3>Packages</h3></div>
      <div className="col" style={{ padding: 8, borderBottom: "1px solid var(--border)" }}>
        <div className="small">{tex ? <><CheckCircle2 size={12} color="var(--accent)" /> {tex.name} · {installed ? `${installed.length} packages installed` : "…"}</> : "No TeX distribution"}</div>
        <div className="row">
          <input className="input grow" placeholder="Filter installed / search CTAN…" value={q} onChange={(e) => setQ(e.target.value)} onKeyDown={(e) => e.key === "Enter" && q && !busy && searchRemote()} />
          <button className="btn small" title="Search the TeX Live repository" disabled={!q || !!busy} onClick={searchRemote}>{busy === "search" ? <span className="spinner" /> : <Search size={14} />}</button>
        </div>
        <div className="small muted">Downloaded a package (e.g. a journal's .cls)?</div>
        <div className="row">
          <button className="btn small grow" disabled={!!busy || !project} onClick={() => importLocal("project")} title="Copy into the project folder — also works on Overleaf"><Upload size={13} /> Into project</button>
          <button className="btn small grow" disabled={!!busy} onClick={() => importLocal("global")} title="Install into TEXMFLOCAL for all projects"><Upload size={13} /> For all projects</button>
        </div>
        {tex && (
          <button className="btn small" disabled={!!busy} onClick={async () => {
            setBusy("update");
            toast(`Updating ${tex.name}… this can take a while.`);
            try {
              await api.pkgUpdateAll();
              setInstalled(await api.pkgInstalled(true));
              toast(`${tex.name} is up to date.`, "success");
            } catch (e) { toast(errMsg(e), "error"); } finally { setBusy(null); }
          }}>{busy === "update" ? <span className="spinner" /> : <RefreshCw size={13} />} Update all packages</button>
        )}
      </div>
      <div className="panel-body">
        {remote && (
          <>
            <div className="faint small" style={{ padding: "6px 12px" }}>Repository results ({remote.length}) <a href="#" onClick={() => setRemote(null)}>clear</a></div>
            {remote.map((p) => (
              <div key={p.name} className="list-item">
                <div className="row"><b className="grow">{p.name}</b>{p.installed ? <span className="chip">installed</span> : <button className="btn small" disabled={!!busy} onClick={() => install(p.name)}>{busy === p.name ? <span className="spinner" /> : <Download size={12} />} Install</button>}</div>
                <div className="small muted">{p.description}</div>
              </div>
            ))}
          </>
        )}
        {!remote && filtered.map((p) => (
          <div key={p.name} className="list-item">
            <b>{p.name}</b>
            <div className="small muted">{p.description}</div>
          </div>
        ))}
      </div>
    </>
  );
}
