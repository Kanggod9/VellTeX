import { useEffect, useMemo, useState } from "react";
import { Tag, RotateCcw, X } from "lucide-react";
import { useStore } from "../store";
import { api, errMsg, type DiffLine, type HistoryEntry } from "../api";
import { docs, flushDoc, replaceDocText } from "../docs";
import { fmtTime } from "./ui";

/** Overleaf-style history: versions of the current file on the right, diff against the current text. */
export default function HistoryView() {
  const { project, activeFile, toast, setDialog } = useStore();
  const [entries, setEntries] = useState<HistoryEntry[]>([]);
  const [sel, setSel] = useState<HistoryEntry | null>(null);
  const [diff, setDiff] = useState<DiffLine[] | null>(null);
  const [onlyFile, setOnlyFile] = useState(true);

  const reload = () => {
    if (!project) return;
    api.historyList(project.path, onlyFile && activeFile ? activeFile : undefined).then(setEntries).catch((e) => toast(errMsg(e), "error"));
  };
  useEffect(reload, [project?.path, activeFile, onlyFile]);

  useEffect(() => {
    if (!project || !sel) return setDiff(null);
    api.historyDiff(project.path, sel.hash, null, sel.file).then(setDiff).catch((e) => toast(errMsg(e), "error"));
  }, [sel]);

  const changed = useMemo(() => diff?.filter((d) => d.kind !== "eq").length ?? 0, [diff]);

  const restore = async () => {
    if (!project || !sel) return;
    const text = await api.historyGet(project.path, sel.hash);
    setDialog({
      kind: "confirm", title: "Restore this version?", okText: "Restore",
      message: `${sel.file} will be replaced with the version from ${new Date(sel.ts).toLocaleString()}. The current text is kept in history, so you can undo this.`,
      onOk: async () => {
        try {
          // Save unsaved edits, then pin the current text as a labelled version: without the label,
          // the restore's own save (within 2 minutes) would overwrite that version in history.
          if (docs.has(sel.file)) await flushDoc(project.path, sel.file);
          await api.historyCheckpoint(project.path, sel.file, `Before restoring the version from ${new Date(sel.ts).toLocaleString()}`).catch(() => false);
          await api.writeText(project.path, sel.file, text);
          if (docs.has(sel.file)) replaceDocText(sel.file, text);
          useStore.setState({ showHistory: false });
          useStore.getState().openFile(sel.file);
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
            onOk: (label) => project && api.historyLabel(project.path, label).then((n) => { toast(`Labelled ${n} files.`, "success"); reload(); }),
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
