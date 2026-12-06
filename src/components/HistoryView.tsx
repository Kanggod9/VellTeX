import { useEffect, useMemo, useRef, useState } from "react";
import { Tag, RotateCcw, X } from "lucide-react";
import { useStore } from "../store";
import { api, errMsg, type DiffLine, type HistoryEntry } from "../api";
import { docs, flushDoc, replaceDocText } from "../docs";
import { rebuildIndex } from "../editor/projectIndex";
import { fmtTime } from "./ui";

/** Overleaf-style history: versions of the current file on the right, diff against the current text. */
export default function HistoryView() {
  const { project, activeFile, toast, setDialog } = useStore();
  const [entries, setEntries] = useState<HistoryEntry[]>([]);
  const [sel, setSel] = useState<HistoryEntry | null>(null);
  const [diff, setDiff] = useState<DiffLine[] | null>(null);
  const [onlyFile, setOnlyFile] = useState(true);
  const listSeq = useRef(0);

  const reload = () => {
    if (!project) return;
    const seq = ++listSeq.current;
    api.historyList(project.path, onlyFile && activeFile ? activeFile : undefined)
      .then((res) => { if (seq === listSeq.current) setEntries(res); })
      .catch((e) => { if (seq === listSeq.current) toast(errMsg(e), "error"); });
  };
  useEffect(() => {
    setSel(null);
    setDiff(null);
    reload();
  }, [project?.path, activeFile, onlyFile]);

  useEffect(() => {
    if (!project || !sel) {
      setDiff(null);
      return;
    }
    let cancelled = false;
    setDiff(null);
    api.historyDiff(project.path, sel.hash, null, sel.file)
      .then((res) => { if (!cancelled) setDiff(res); })
      .catch((e) => { if (!cancelled) toast(errMsg(e), "error"); });
    return () => { cancelled = true; };
  }, [project?.path, sel]);

  const changed = useMemo(() => diff?.filter((d) => d.kind !== "eq").length ?? 0, [diff]);

  const restore = async () => {
    if (!project || !sel) return;
    let text: string;
    try {
      text = await api.historyGet(project.path, sel.hash);
    } catch (e) {
      toast(errMsg(e), "error");
      return;
    }
    const target = sel;
    setDialog({
      kind: "confirm", title: "Restore this version?", okText: "Restore",
      message: `${target.file} will be replaced with the version from ${new Date(target.ts).toLocaleString()}. The current text is kept in history, so you can undo this.`,
      onOk: async () => {
        try {
          // Save unsaved edits, then pin the current text as a labelled version: without the label,
          // the restore's own save (within 2 minutes) would overwrite that version in history.
          if (docs.has(target.file)) await flushDoc(project.path, target.file);
          await api.historyCheckpoint(project.path, target.file, `Before restoring the version from ${new Date(target.ts).toLocaleString()}`).catch(() => false);
          await api.writeText(project.path, target.file, text);
          if (docs.has(target.file)) replaceDocText(target.file, text);
          const st = useStore.getState();
          useStore.setState({ showHistory: false });
          st.openFile(target.file);
          st.markDirty();
          st.scheduleAutoCompile();
          rebuildIndex(project.path, st.tree).catch(() => {});
          toast("Version restored.", "success");
        } catch (e) { toast(errMsg(e), "error"); }
      },
    });
  };

  return (
    <div className="history">
      <div className="diff">
        {!sel ? (
          <div className="empty">Select a version on the right to compare it with the current file.<br /><span className="faint">VellTeX keeps a local version every time a file is saved (edits within 2 minutes are grouped).</span></div>
        ) : !diff ? <div className="empty"><span className="spinner" /></div> : (
          <>
            <div className="row" style={{ padding: "8px 12px", borderBottom: "1px solid var(--border)", position: "sticky", top: 0, background: "var(--panel)", fontFamily: "var(--font-ui)" }}>
              <b>{sel.file}</b>
              <span className="muted">{new Date(sel.ts).toLocaleString()} → now · {changed} changed line(s)</span>
              <div className="grow" />
              <button className="btn small" onClick={restore}><RotateCcw size={13} /> Restore this version</button>
            </div>
            {diff.map((d, i) => (
              <div key={i} className={`diff-line ${d.kind}`}>
                <span className="ln">{d.oldLine ?? ""}</span>
                <span className="ln">{d.newLine ?? ""}</span>
                <span>{d.kind === "add" ? "+ " : d.kind === "del" ? "- " : "  "}{d.text}</span>
              </div>
            ))}
          </>
        )}
      </div>
      <div className="hlist">
        <div className="panel-head">
          <h3>History</h3>
          <button className="btn ghost icon small" title="Close history" onClick={() => useStore.setState({ showHistory: false })}><X size={15} /></button>
        </div>
        <div style={{ padding: 8, display: "flex", gap: 6, borderBottom: "1px solid var(--border)" }}>
          <label className="check small"><input type="checkbox" checked={onlyFile} onChange={(e) => setOnlyFile(e.target.checked)} /> Only {activeFile?.split("/").pop() ?? "this file"}</label>
          <div className="grow" />
          <button className="btn small" onClick={() => setDialog({
            kind: "prompt", title: "Label this version", label: "Label (e.g. 'Submitted to supervisor')", value: "", okText: "Add label",
            onOk: (label) => {
              if (!project) return;
              useStore.getState().saveAll()
                .then(() => api.historyLabel(project.path, label))
                .then((n) => { toast(`Labelled ${n} files.`, "success"); reload(); })
                .catch((e) => toast(errMsg(e), "error"));
            },
          })}><Tag size={13} /> Label version</button>
        </div>
        {entries.length === 0 && <div className="empty small">No saved versions yet.</div>}
        {entries.map((e, i) => (
          <div key={i} className={`hentry ${sel === e ? "sel" : ""}`} onClick={() => setSel(e)}>
            <div className="row">
              <b className="grow" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{e.label ? <><Tag size={12} /> {e.label}</> : e.file}</b>
              <span className="faint small">{fmtTime(e.ts)}</span>
            </div>
            <div className="small muted">
              {e.label ? e.file : null}
              {!e.label && <><span style={{ color: "var(--accent)" }}>+{e.added}</span> <span style={{ color: "var(--danger)" }}>−{e.removed}</span> · {new Date(e.ts).toLocaleTimeString()}</>}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
