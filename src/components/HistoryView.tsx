import { useEffect, useMemo, useRef, useState } from "react";
import { Tag, RotateCcw, X } from "lucide-react";
import { useStore } from "../store";
import { api, errMsg, type DiffLine, type HistoryEntry } from "../api";
import { docs, flushDoc, replaceDocText } from "../docs";
import { collabReadOnly, collabText, editShared, flushCollab, readOnlyMessage } from "../collab";
import { rebuildIndex } from "../editor/projectIndex";
import { fmtTime } from "./ui";
import { currentLocale, t, tn } from "../i18n";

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
    if (collabReadOnly()) {
      toast(readOnlyMessage(), "error");
      return;
    }
    let text: string;
    try {
      text = await api.historyGet(project.path, sel.hash);
    } catch (e) {
      toast(errMsg(e), "error");
      return;
    }
    const target = sel;
    setDialog({
      kind: "confirm", title: t("Restore this version?"), okText: t("Restore"),
      message: t("{file} will be replaced with the version from {date}. The current text is kept in history, so you can undo this.", { file: target.file, date: new Date(target.ts).toLocaleString(currentLocale()) }),
      onOk: async () => {
        try {
          // Save unsaved edits, then pin the current text as a labelled version: without the label,
          // the restore's own save (within 2 minutes) would overwrite that version in history.
          if (docs.has(target.file)) await flushDoc(project.path, target.file);
          await api.historyCheckpoint(project.path, target.file, t("Before restoring the version from {date}", { date: new Date(target.ts).toLocaleString(currentLocale()) })).catch(() => false);
          const shared = collabText(project.path, target.file);
          if (shared) {
            editShared(project.path, target.file, [{ from: 0, to: shared.length, insert: text }]);
            await flushCollab();
          } else {
            await api.writeText(project.path, target.file, text);
            if (docs.has(target.file)) replaceDocText(target.file, text);
          }
          const st = useStore.getState();
          useStore.setState({ showHistory: false });
          st.openFile(target.file);
          st.markDirty();
          st.scheduleAutoCompile();
          rebuildIndex(project.path, st.tree).catch(() => {});
          toast(t("Version restored."), "success");
        } catch (e) { toast(errMsg(e), "error"); }
      },
    });
  };

  return (
    <div className="history">
      <div className="diff">
        {!sel ? (
          <div className="empty">{t("Select a version on the right to compare it with the current file.")}<br /><span className="faint">{t("VellTeX keeps a local version every time a file is saved (edits within 2 minutes are grouped).")}</span></div>
        ) : !diff ? <div className="empty"><span className="spinner" /></div> : (
          <>
            <div className="row" style={{ padding: "8px 12px", borderBottom: "1px solid var(--border)", position: "sticky", top: 0, background: "var(--panel)", fontFamily: "var(--font-ui)" }}>
              <b>{sel.file}</b>
              <span className="muted">{t("{date} → now", { date: new Date(sel.ts).toLocaleString(currentLocale()) })} · {tn("{n} changed line", "{n} changed lines", changed)}</span>
              <div className="grow" />
              <button className="btn small" onClick={restore}><RotateCcw size={13} /> {t("Restore this version")}</button>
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
          <h3>{t("History")}</h3>
          <button className="btn ghost icon small" title={t("Close history")} onClick={() => useStore.setState({ showHistory: false })}><X size={15} /></button>
        </div>
        <div style={{ padding: 8, display: "flex", gap: 6, borderBottom: "1px solid var(--border)" }}>
          <label className="check small"><input type="checkbox" checked={onlyFile} onChange={(e) => setOnlyFile(e.target.checked)} /> {t("Only {file}", { file: activeFile?.split("/").pop() ?? t("this file") })}</label>
          <div className="grow" />
          <button className="btn small" onClick={() => setDialog({
            kind: "prompt", title: t("Label this version"), label: t("Label (e.g. 'Submitted to supervisor')"), value: "", okText: t("Add label"),
            onOk: (label) => {
              if (!project) return;
              useStore.getState().saveAll()
                .then(() => api.historyLabel(project.path, label))
                .then((n) => { toast(tn("Labelled {n} file.", "Labelled {n} files.", n), "success"); reload(); })
                .catch((e) => toast(errMsg(e), "error"));
            },
          })}><Tag size={13} /> {t("Label version")}</button>
        </div>
        {entries.length === 0 && <div className="empty small">{t("No saved versions yet.")}</div>}
        {entries.map((e, i) => (
          <div key={i} className={`hentry ${sel === e ? "sel" : ""}`} onClick={() => setSel(e)}>
            <div className="row">
              <b className="grow" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{e.label ? <><Tag size={12} /> {e.label}</> : e.file}</b>
              <span className="faint small">{fmtTime(e.ts)}</span>
            </div>
            <div className="small muted">
              {e.label ? e.file : null}
              {!e.label && <><span style={{ color: "var(--accent)" }}>+{e.added}</span> <span style={{ color: "var(--danger)" }}>−{e.removed}</span> · {new Date(e.ts).toLocaleTimeString(currentLocale())}</>}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
