import { useEffect, useMemo, useRef, useState } from "react";
import type { Text } from "@codemirror/state";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Lightbulb, Sparkles, Download, Package, ExternalLink, X, Copy, Wand2, RotateCcw } from "lucide-react";
import { useStore } from "../store";
import { collabReadOnly, heldFile, readOnlyMessage, useCollab } from "../collab";
import { api, errMsg, type LogEntry } from "../api";
import { askAI, extractLatexBlock, SYSTEM_DEBUG } from "../aiClient";
import { currentText } from "../docs";
import { getActiveView, viewForFile } from "../editor/commands";
import { joinPath, kbd } from "../platform";
import { t } from "../i18n";

type Filter = "all" | "error" | "warning" | "typesetting" | "raw" | "files";

export default function LogsPanel() {
  const s = useStore();
  const r = s.compile.result;
  const [filter, setFilter] = useState<Filter>("all");
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const [ai, setAi] = useState<Record<string, string>>({});
  const [aiBusy, setAiBusy] = useState<string | null>(null);
  const aiCancel = useRef<{ cancel?: () => void }>({});
  useEffect(() => () => { aiCancel.current.cancel?.(); }, []);

  // `key` identifies a problem across recompiles (so an AI answer or an expanded entry survives an
  // auto-compile while the same error is still there); `rkey` is unique within this result for React.
  const entries = useMemo(() => {
    if (!r) return [];
    const order = { error: 0, warning: 1, typesetting: 2, info: 3 } as const;
    return [...r.entries]
      .sort((a, b) => order[a.level] - order[b.level])
      .map((entry, idx) => {
        const key = `${entry.level}|${entry.file ?? ""}|${entry.line ?? ""}|${entry.message}`;
        return { entry, key, rkey: `${key}|${idx}` };
      });
  }, [r]);

  if (!r) return <div className="logs"><div className="empty">{t("No compile yet.")}</div></div>;
  const shown = entries.filter(({ entry }) => filter === "all" || entry.level === filter);

  const explain = async (e: LogEntry, key: string) => {
    if (!s.settings.ai.enabled) return s.toast(t("The AI assistant is disabled in Settings → AI assistant."), "error");
    aiCancel.current.cancel?.();
    const sig: { cancel?: () => void } = {};
    aiCancel.current = sig;
    const projPath = s.project?.path;
    setAiBusy(key);
    setAi((x) => ({ ...x, [key]: "" }));
    let context = "";
    if (e.file && e.line && projPath) {
      const text = currentText(e.file) ?? (await api.readText(projPath, e.file).catch(() => ""));
      const lines = text.split("\n");
      const a = Math.max(0, e.line - 8), b = Math.min(lines.length, e.line + 6);
      context = lines.slice(a, b).map((l, k) => `${a + k + 1}${a + k + 1 === e.line ? ">" : " "} ${l}`).join("\n");
    }
    const mainText = s.project ? (currentText(s.project.meta.mainFile) ?? "") : "";
    const preamble = mainText.split("\\begin{document}")[0].slice(0, 6000);
    const prompt = `Compiler: ${r.engine}. Error from the ${e.source} log:\n\n${e.content || e.message}\n\n` +
      (context ? `Source (${e.file}, line ${e.line} marked with >):\n\`\`\`latex\n${context}\n\`\`\`\n\n` : "") +
      (preamble ? `Preamble of the main file:\n\`\`\`latex\n${preamble}\n\`\`\`` : "");
    try {
      const done = await askAI(
        SYSTEM_DEBUG,
        [{ role: "user", content: prompt }],
        (d) => { if (aiCancel.current === sig) setAi((x) => ({ ...x, [key]: (x[key] ?? "") + d })); },
        sig,
      );
      if (aiCancel.current !== sig) return;
      if (done.error) setAi((x) => ({ ...x, [key]: `⚠ ${done.error}` }));
      else if (done.text) setAi((x) => ({ ...x, [key]: x[key] || done.text }));
    } catch (err) {
      if (aiCancel.current === sig) setAi((x) => ({ ...x, [key]: `⚠ ${errMsg(err)}` }));
    } finally {
      if (aiCancel.current === sig) setAiBusy(null);
    }
  };

  const applyAiFix = async (e: LogEntry, answer: string) => {
    if (collabReadOnly()) {
      s.toast(readOnlyMessage(), "error");
      return;
    }
    const code = extractLatexBlock(answer);
    if (!code) return;
    const isPreamblePkg = code.split("\n").every((l) => /^\s*(?:\\usepackage(?:\[[^\]]*\])?\{[^}]+\}|%.*)?\s*$/.test(l)) && /\\usepackage/.test(code);
    const mainFile = s.project?.meta.mainFile;
    if (isPreamblePkg && mainFile) {
      await s.openFile(mainFile);
      // The shared editor view switches documents asynchronously: wait until it really shows the file.
      const v = await viewForFile(mainFile);
      if (v) {
        const docText = v.state.doc.toString();
        const idx = docText.indexOf("\\begin{document}");
        if (idx >= 0) {
          v.dispatch({ changes: { from: idx, to: idx, insert: `${code}\n` }, selection: { anchor: idx + code.length }, scrollIntoView: true });
          v.focus();
          s.toast(kbd(t("Added package line before \\begin{document} (Ctrl+Z to undo).")), "success");
          return;
        }
      }
    }
    const localFile = e.file && !e.file.includes(":") && !e.file.startsWith("/") ? e.file : null;
    if (localFile && e.line) {
      await s.openFile(localFile, e.line);
      const v = await viewForFile(localFile);
      if (!v) {
        s.toast(t("Could not open {file}; the fix was not applied.", { file: localFile }), "error");
        return;
      }
      const { from, to } = fixRange(v.state.doc, e.line, code);
      v.dispatch({ changes: { from, to, insert: code }, selection: { anchor: from, head: from + code.length }, scrollIntoView: true });
      v.focus();
      const a = v.state.doc.lineAt(from).number, b = v.state.doc.lineAt(from + code.length).number;
      s.toast(kbd(t("Applied AI fix to {place} (Ctrl+Z to undo).", { place: `${localFile}:${a === b ? a : `${a}–${b}`}` })), "success");
      return;
    }
    const v = getActiveView();
    if (v) {
      const sel = v.state.selection.main;
      v.dispatch({ changes: { from: sel.from, to: sel.to, insert: code }, scrollIntoView: true });
      v.focus();
      s.toast(kbd(t("Inserted AI fix at cursor (Ctrl+Z to undo).")), "success");
    } else {
      await navigator.clipboard.writeText(code);
      s.toast(t("Copied AI fix to clipboard."), "info");
    }
  };

  const installFor = async (file: string) => s.setDialog({ kind: "missingPackage", file });
  // Files deleted here while VellTeX was closed, still shared: restored or deleted, not installed.
  const held = useCollab((c) => c.status?.pendingDeletions) ?? [];

  return (
    <div className="logs">
      <div className="logs-head">
        <div className="seg">
          {([["all", t("All ({n})", { n: entries.length })], ["error", t("Errors ({n})", { n: r.errors })], ["warning", t("Warnings ({n})", { n: r.warnings })], ["typesetting", t("Typesetting ({n})", { n: r.typesetting })], ["raw", t("Raw log")], ["files", t("Other files")]] as const).map(([k, l]) => (
            <button key={k} className={filter === k ? "on" : ""} onClick={() => setFilter(k)}>{l}</button>
          ))}
        </div>
        <div className="grow" />
        <span className="faint small">
          {r.status} · {(r.durationMs / 1000).toFixed(2)}s · {r.passes.map((p) => `${p.label} ${(p.ms / 1000).toFixed(2)}s`).join(" → ")}
        </span>
        <button className="btn ghost icon small" title={t("Back to PDF")} onClick={() => s.setRightView("pdf")}><X size={15} /></button>
      </div>
      {filter === "raw" ? (
        <>
          <div className="row" style={{ marginBottom: 6 }}>
            <button className="btn small" onClick={() => navigator.clipboard.writeText(r.rawLog)}><Copy size={13} /> {t("Copy log")}</button>
          </div>
          <pre className="raw-log">{r.rawLog || r.consoleTail || t("(empty log)")}</pre>
          {r.bibLog && <><h4>{t("Bibliography log")}</h4><pre className="raw-log">{r.bibLog}</pre></>}
        </>
      ) : filter === "files" ? (
        <div className="col">
          {r.outputFiles.map((f) => (
            <div key={f} className="row list-item" style={{ borderRadius: 6 }}>
              <span className="grow mono">{f}</span>
              <button className="btn small" onClick={async () => {
                const dest = await saveDialog({ defaultPath: f });
                if (!dest) return;
                try {
                  await api.copyFileOut(joinPath(r.buildDir, f), dest);
                  s.toast(t("Saved."), "success");
                } catch (e) { s.toast(errMsg(e), "error"); }
              }}><Download size={13} /> {t("Save")}</button>
            </div>
          ))}
          <div className="faint small">{t("Build folder: {folder}", { folder: r.buildDir })}</div>
        </div>
      ) : shown.length === 0 ? (
        <div className="empty">
          {r.status === "success" ? t("✓ No problems. The document compiled cleanly.") : r.status === "failure" ? (
            <><p>{t("TeX stopped without a clear error message. Check the raw log.")}</p><pre className="raw-log" style={{ textAlign: "left" }}>{r.consoleTail.slice(-1500)}</pre></>
          ) : t("Nothing to show.")}
        </div>
      ) : (
        shown.map(({ entry: e, key, rkey }) => {
          const answer = ai[key];
          const fixCode = answer && aiBusy !== key ? extractLatexBlock(answer) : null;
          return (
            <div key={rkey} className={`log-entry ${e.level}`}>
              <div className="lh" onClick={() => {
                if (e.file && e.line && !e.file.includes(":") && !e.file.startsWith("/")) s.openFile(e.file, e.line);
                setOpen((o) => ({ ...o, [key]: !o[key] }));
              }}>
                <div className="grow">
                  <div className="msg">{e.message}</div>
                  <div className="row" style={{ marginTop: 2 }}>
                    {e.file && <span className="loc">{e.file}{e.line ? `:${e.line}` : ""}</span>}
                    {e.package && <span className="chip">{e.package}</span>}
                    {e.source !== "latex" && <span className="chip">{e.source}</span>}
                  </div>
                </div>
              </div>
              {(open[key] || e.level === "error") && e.content && <pre>{e.content}</pre>}
              {e.hint && (open[key] || e.level === "error") && (
                <div className="hint">
                  <div className="ht"><Lightbulb size={14} color="var(--warn)" /> {e.hint.title}</div>
                  <div>{e.hint.explanation}</div>
                  {e.hint.suggestions.length > 0 && <ul>{e.hint.suggestions.map((x, k) => <li key={k}>{x}</li>)}</ul>}
                  {e.hint.url && <a href="#" onClick={(ev) => { ev.preventDefault(); openUrl(e.hint!.url!); }}>{t("Learn more")} <ExternalLink size={11} /></a>}
                </div>
              )}
              {(open[key] || e.level === "error") && (
                <div className="row" style={{ padding: "6px 10px", borderTop: "1px solid var(--border)" }}>
                  {e.missingFile && r.sandbox && !heldFile(e.missingFile, held) && (
                    <span className="small row grow">
                      <span className="grow">{t("The sandbox's TeX Live does not have {file}. Download the full version in Accessories, or add the file to the project.", { file: e.missingFile })}</span>
                      <button className="btn small" onClick={() => s.setDialog({ kind: "setup", focus: "docker" })}>{t("Accessories…")}</button>
                    </span>
                  )}
                  {e.missingFile && (!r.sandbox || heldFile(e.missingFile, held)) && (heldFile(e.missingFile, held)
                    ? <button className="btn small primary" onClick={() => s.setDialog({ kind: "collabDeletions" })}><RotateCcw size={13} /> {t("Restore or delete {file}…", { file: e.missingFile })}</button>
                    : <button className="btn small primary" onClick={() => installFor(e.missingFile!)}><Package size={13} /> {t("Install the package for {file}", { file: e.missingFile })}</button>)}
                  <button className="btn small" disabled={aiBusy !== null} onClick={() => explain(e, key)}>{aiBusy === key ? <span className="spinner" /> : <Sparkles size={13} />} {t("Ask AI to explain & fix")}</button>
                </div>
              )}
              {answer !== undefined && (
                <div className="ai-answer">
                  <AiAnswerBody text={answer || "…"} />
                  {fixCode && (
                    <div className="row" style={{ marginTop: 8 }}>
                      <button className="btn small primary" onClick={() => applyAiFix(e, answer)}><Wand2 size={12} /> {t("Apply AI Fix")}</button>
                      <button className="btn small" onClick={() => navigator.clipboard.writeText(fixCode).then(() => s.toast(t("Copied fix to clipboard."), "info"))}><Copy size={12} /> {t("Copy fix")}</button>
                    </div>
                  )}
                </div>
              )}
            </div>
          );
        })
      )}
    </div>
  );
}

/**
 * The lines an AI snippet should replace. The prompt asks for a snippet that "can replace the
 * offending lines", so it may repeat unchanged context lines: pick the window of the snippet's
 * size around the error line whose lines match the snippet best. A one-line snippet, or one with
 * no matching context line, replaces just the error line.
 */
function fixRange(doc: Text, errLine: number, code: string): { from: number; to: number } {
  const snip = code.split("\n").map((x) => x.trim());
  const n = snip.length;
  const L = Math.max(1, Math.min(errLine, doc.lines));
  let best = { a: L, b: L, score: 0 };
  if (n > 1) {
    for (let a = Math.max(1, L - n + 1); a <= L && a + n - 1 <= doc.lines; a++) {
      let score = 0;
      for (let i = 0; i < n; i++) if (snip[i] && doc.line(a + i).text.trim() === snip[i]) score++;
      if (score > best.score) best = { a, b: a + n - 1, score };
    }
  }
  return { from: doc.line(best.a).from, to: doc.line(best.b).to };
}

function AiAnswerBody({ text }: { text: string }) {
  const parts = text.split(/```(?:\w+)?\n?/);
  return (
    <>
      {parts.map((p, i) => (i % 2 === 1 ? <pre key={i} style={{ margin: "6px 0", borderRadius: 6, border: "1px solid var(--border)" }}>{p}</pre> : <span key={i}>{p}</span>))}
    </>
  );
}
