import { useMemo, useState } from "react";
import { CaseSensitive, Regex, WholeWord, Replace, FileText } from "lucide-react";
import { useStore } from "../store";
import { api, errMsg, type SearchHit } from "../api";
import { flushAll, docs, reloadDocFromDisk } from "../docs";
import { rebuildIndex } from "../editor/projectIndex";

export default function SearchPanel() {
  const { project, openFile, toast, setDialog } = useStore();
  const [q, setQ] = useState("");
  const [rep, setRep] = useState("");
  const [showRep, setShowRep] = useState(false);
  const [cs, setCs] = useState(false);
  const [re, setRe] = useState(false);
  const [ww, setWw] = useState(false);
  const [result, setResult] = useState<{ criteria: string; hits: SearchHit[] } | null>(null);
  const criteria = JSON.stringify([project?.path, q, re, cs, ww]);
  const hits = result?.criteria === criteria ? result.hits : null;
  const [busy, setBusy] = useState(false);

  const run = async () => {
    if (!project || !q) return;
    setBusy(true);
    try {
      await flushAll(project.path);
      setResult({ criteria, hits: await api.searchProject(project.path, q, re, cs, ww) });
    } catch (e) { toast(errMsg(e), "error"); } finally { setBusy(false); }
  };
  const grouped = useMemo(() => {
    const m = new Map<string, SearchHit[]>();
    for (const h of hits ?? []) {
      if (!m.has(h.file)) m.set(h.file, []);
      m.get(h.file)!.push(h);
    }
    return [...m.entries()];
  }, [hits]);

  return (
    <>
      <div className="panel-head"><h3>Search project</h3></div>
      <div className="col" style={{ padding: 8, borderBottom: "1px solid var(--border)" }}>
        <div className="row">
          <input className="input grow" autoFocus placeholder="Search in all files…" value={q} onChange={(e) => setQ(e.target.value)} onKeyDown={(e) => e.key === "Enter" && run()} />
        </div>
        <div className="row">
          <button className={`btn ghost icon small ${cs ? "active" : ""}`} title="Match case" onClick={() => setCs(!cs)}><CaseSensitive size={15} /></button>
          <button className={`btn ghost icon small ${ww ? "active" : ""}`} title="Whole word" onClick={() => setWw(!ww)}><WholeWord size={15} /></button>
          <button className={`btn ghost icon small ${re ? "active" : ""}`} title="Regular expression" onClick={() => setRe(!re)}><Regex size={15} /></button>
          <button className={`btn ghost icon small ${showRep ? "active" : ""}`} title="Replace" onClick={() => setShowRep(!showRep)}><Replace size={15} /></button>
          <div className="grow" />
          <button className="btn small primary" onClick={run} disabled={!q || busy}>{busy ? <span className="spinner" /> : "Search"}</button>
        </div>
        {showRep && (
          <div className="row">
            <input className="input grow" placeholder="Replace with…" value={rep} onChange={(e) => setRep(e.target.value)} />
            <button className="btn small" disabled={!q || !hits?.length} onClick={() => setDialog({
              kind: "confirm", title: "Replace in all files?", okText: "Replace all",
              message: `Replace every occurrence of "${q}" with "${rep}" in the project? Previous versions stay in History.`,
              onOk: async () => {
                try {
                  await useStore.getState().saveAll();
                  const n = await api.replaceProject(project!.path, q, rep, re, cs, ww);
                  for (const f of [...docs.keys()]) {
                    try { await reloadDocFromDisk(project!.path, f); } catch { /* continue remaining open files */ }
                  }
                  const st = useStore.getState();
                  st.markDirty();
                  st.scheduleAutoCompile();
                  rebuildIndex(project!.path, st.tree).catch(() => {});
                  toast(`Replaced ${n} occurrence(s).`, "success");
                  run();
                } catch (e) { toast(errMsg(e), "error"); }
              },
            })}>All</button>
          </div>
        )}
      </div>
      <div className="panel-body">
        {hits && <div className="faint small" style={{ padding: "6px 12px" }}>{hits.length} result(s) in {grouped.length} file(s)</div>}
        {grouped.map(([file, list]) => (
          <div key={file}>
            <div className="search-file"><FileText size={13} /> {file} <span className="badge">{list.length}</span></div>
            {list.map((h, i) => (
              <div key={i} className="search-hit" onClick={() => openFile(h.file, h.line, h.from)} title={`${h.file}:${h.line}`}>
                <span className="faint">{h.line}: </span>
                {h.text.slice(0, h.from - h.previewFrom)}
                <mark>{h.text.slice(h.from - h.previewFrom, h.to - h.previewFrom)}</mark>
                {h.text.slice(h.to - h.previewFrom, h.to - h.previewFrom + 60)}
              </div>
            ))}
          </div>
        ))}
      </div>
    </>
  );
}
