import { useEffect, useRef, useState } from "react";
import { Search, Plus, ExternalLink } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useStore } from "../store";
import { api, errMsg, type Paper } from "../api";
import { index, rebuildIndex } from "../editor/projectIndex";
import { docs, currentText, flushDoc, replaceDocText } from "../docs";
import { collabReadOnly, collabText, editShared, flushCollab, readOnlyMessage } from "../collab";
import { getActiveView, getActiveViewFile, insertText } from "../editor/commands";
import { t } from "../i18n";

/** Find papers (Crossref + arXiv), add their BibTeX to the project's .bib and cite them. */
export default function CitePanel() {
  const { project, tree, toast } = useStore();
  const [q, setQ] = useState("");
  const [res, setRes] = useState<Paper[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [adding, setAdding] = useState<number | null>(null);
  const [bibFile, setBibFile] = useState<string>("");
  const [, setIdxTick] = useState(0);

  useEffect(() => {
    const fn = () => setIdxTick((t) => t + 1);
    window.addEventListener("vt-index-updated", fn);
    return () => window.removeEventListener("vt-index-updated", fn);
  }, []);

  const bibs = index.bibFiles;
  const target = bibFile || bibs[0] || "references.bib";

  const searchSeq = useRef(0);
  const search = async () => {
    if (!q.trim()) return;
    const seq = ++searchSeq.current;
    setBusy(true);
    try {
      const results = await api.papersSearch(q);
      if (seq === searchSeq.current) setRes(results);
    } catch (e) {
      if (seq === searchSeq.current) toast(errMsg(e), "error");
    } finally {
      if (seq === searchSeq.current) setBusy(false);
    }
  };

  const add = async (p: Paper, i: number) => {
    if (!project) return;
    if (collabReadOnly()) {
      toast(readOnlyMessage(), "error");
      return;
    }
    setAdding(i);
    try {
      let bib = await api.paperBibtex(p.doi, p.arxiv);
      // Readable, Google-Scholar-style key: <firstauthor><year><firsttitleword>, made unique.
      const fold = (s: string) => s.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase().replace(/[^a-z0-9]/g, "");
      const family = (p.authors[0] ?? "").trim().split(/\s+/).pop() ?? "";
      const stop = new Set(["a", "an", "the", "on", "of", "in", "for", "and", "to", "with", "via", "from", "by", "at"]);
      const word = (p.title.split(/\s+/).map(fold).find((w) => w.length > 2 && !stop.has(w)) ?? "");
      let key = `${fold(family) || "ref"}${p.year ?? ""}${word}` || "ref";
      const taken = new Set(index.bib.map((b) => b.key));
      if (taken.has(key)) {
        let n = 2;
        const suffix = (k: number) => (k <= 26 ? String.fromCharCode(96 + k) : String(k));
        while (taken.has(`${key}${suffix(n)}`)) n++;
        key = `${key}${suffix(n)}`;
      }
      bib = bib.replace(/(@\w+\s*\{)\s*[^,]*,/, `$1${key},`);
      const existing = currentText(target) ?? (await api.readText(project.path, target).catch(() => ""));
      const doc = docs.get(target);
      const newText = (existing.trimEnd() + "\n\n" + bib.trim() + "\n").trimStart();
      const active = getActiveView();
      const shared = collabText(project.path, target);
      if (getActiveViewFile() === target && active) {
        // The .bib is open in the editor: append through the editor so undo works and nothing is lost.
        active.dispatch({ changes: { from: active.state.doc.length, insert: "\n\n" + bib.trim() + "\n" } });
        await flushDoc(project.path, target);
        if (shared) await flushCollab();
      } else if (shared) {
        editShared(project.path, target, [{ from: 0, to: shared.length, insert: newText }]);
        await flushCollab();
      } else if (doc?.state) {
        doc.state = doc.state.update({ changes: { from: 0, to: doc.state.doc.length, insert: newText } }).state;
        await flushDoc(project.path, target);
      } else if (doc) {
        await api.writeText(project.path, target, newText);
        replaceDocText(target, newText);
      } else {
        await api.writeText(project.path, target, newText);
      }
      if (!bibs.length) await useStore.getState().refreshTree();
      await rebuildIndex(project.path, useStore.getState().tree ?? tree);
      const v = /\.(tex|ltx)$/i.test(getActiveViewFile() ?? "") ? getActiveView() : null;
      if (v && key) insertText(v, `\\cite{${key}}`);
      const added = v ? t("Added {key} to {file} and inserted \\cite.", { key, file: target }) : t("Added {key} to {file}.", { key, file: target });
      toast(!bibs.length ? `${added} ${t("Remember to add \\bibliography{references} or \\addbibresource{references.bib}.")}` : added, "success");
    } catch (e) { toast(errMsg(e), "error"); } finally { setAdding(null); }
  };

  return (
    <>
      <div className="panel-head"><h3>{t("Citations")}</h3></div>
      <div className="col" style={{ padding: 8, borderBottom: "1px solid var(--border)" }}>
        <div className="row">
          <input className="input grow" placeholder={t("Title, authors, DOI or arXiv id…")} value={q} onChange={(e) => setQ(e.target.value)} onKeyDown={(e) => e.key === "Enter" && search()} />
          <button className="btn small primary" onClick={search} disabled={busy}>{busy ? <span className="spinner" /> : <Search size={14} />}</button>
        </div>
        <div className="row small">
          <span className="muted">{t("Add to")}</span>
          <select className="select grow" style={{ height: 26 }} value={target} onChange={(e) => setBibFile(e.target.value)}>
            {(bibs.length ? bibs : ["references.bib"]).map((b) => <option key={b}>{b}</option>)}
          </select>
        </div>
        <div className="faint small">{t("Searches Crossref and arXiv. Only your query is sent.")}</div>
      </div>
      <div className="panel-body">
        {res?.length === 0 && <div className="empty">{t("No results.")}</div>}
        {res?.map((p, i) => (
          <div key={i} className="list-item">
            <div style={{ fontWeight: 600 }}>{p.title}</div>
            <div className="small muted">{p.authors.slice(0, 4).join(", ")}{p.authors.length > 4 ? " et al." : ""}</div>
            <div className="row small" style={{ marginTop: 4 }}>
              <span className="faint grow">{[p.venue, p.year].filter(Boolean).join(" · ")} <span className="chip">{p.source}</span></span>
              {p.url && <button className="btn ghost icon small" title={t("Open")} onClick={() => openUrl(p.url!)}><ExternalLink size={13} /></button>}
              <button className="btn small" disabled={adding !== null || (!p.doi && !p.arxiv)} onClick={() => add(p, i)}>{adding === i ? <span className="spinner" /> : <Plus size={13} />} {t("Cite")}</button>
            </div>
          </div>
        ))}
        {!res && (
          <div className="col" style={{ padding: 10 }}>
            <b className="small">{t("In this project ({n})", { n: index.bib.length })}</b>
            {index.bib.slice(0, 200).map((b, idx) => (
              <div
                key={`${b.file}:${b.key}:${idx}`}
                className="small"
                style={{ cursor: "pointer", padding: "3px 0" }}
                onClick={() => {
                  const v = /\.(tex|ltx)$/i.test(getActiveViewFile() ?? "") ? getActiveView() : null;
                  if (v) insertText(v, `\\cite{${b.key}}`);
                }}
                title={t("Insert \\cite")}
              >
                <span className="mono" style={{ color: "var(--accent)" }}>{b.key}</span> <span className="muted">{b.title.slice(0, 70)}</span>
              </div>
            ))}
          </div>
        )}
      </div>
    </>
  );
}
