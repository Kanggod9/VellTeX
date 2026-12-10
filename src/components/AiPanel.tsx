import { useEffect, useRef, useState } from "react";
import { Sparkles, Send, Square, Trash2, Wand2, KeyRound, ClipboardPaste } from "lucide-react";
import { useStore } from "../store";
import { api, type ChatMessage } from "../api";
import { askAI, extractLatexBlock, SYSTEM_LATEX } from "../aiClient";
import { getActiveView, getActiveViewFile } from "../editor/commands";
import { currentText } from "../docs";
import { keychain } from "../platform";
import { t, tk } from "../i18n";

const QUICK = [
  { label: tk("Fix grammar"), prompt: "Fix grammar, spelling and punctuation in the selected LaTeX. Keep all commands, labels, citations and math unchanged. Return only the corrected LaTeX." },
  { label: tk("Academic tone"), prompt: "Rewrite the selected LaTeX in a clear, concise academic style suitable for a scholarly paper or thesis. Keep all commands, labels, citations and math unchanged. Return only the LaTeX." },
  { label: tk("Shorten"), prompt: "Shorten the selected LaTeX by about 30% without losing technical content. Keep commands, labels, citations and math. Return only the LaTeX." },
  { label: tk("Explain"), prompt: "Explain what the selected LaTeX code does, briefly." },
  { label: tk("To table"), prompt: "Convert the selected data or description into a booktabs LaTeX table (table environment with caption and label). Return only the LaTeX." },
  { label: tk("Equation"), prompt: "Write the LaTeX (amsmath) for the equation described in the selection. Return only the LaTeX." },
];

// Conversations survive switching side panels (the panel unmounts), one per project.
type Selection = { file: string; from: number; to: number; text: string };
type Turn = ChatMessage & { selection?: Selection | null };
const chatCache = new Map<string, Turn[]>();

export default function AiPanel() {
  const { settings, setDialog, project, activeFile } = useStore();
  const chatKey = project?.path ?? "";
  const [msgs, setMsgs] = useState<Turn[]>(() => chatCache.get(chatKey) ?? []);
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [hasKey, setHasKey] = useState<boolean | null>(null);
  const [useFile, setUseFile] = useState(true);
  const cancel = useRef<{ cancel?: () => void }>({});
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let alive = true;
    const checkKey = () => {
      if (settings.ai.provider === "ollama") {
        if (alive) setHasKey(true);
      } else {
        api.aiHasKey(settings.ai.provider)
          .then((ok) => { if (alive) setHasKey(ok); })
          .catch(() => { if (alive) setHasKey(false); });
      }
    };
    checkKey();
    window.addEventListener("vt-ai-key-changed", checkKey);
    return () => {
      alive = false;
      window.removeEventListener("vt-ai-key-changed", checkKey);
    };
  }, [settings.ai.provider]);

  useEffect(() => {
    listRef.current?.scrollTo({ top: 1e9 });
    chatCache.set(chatKey, msgs);
  }, [msgs, chatKey]);
  // Leaving the panel stops a running answer (no hidden stream keeps using tokens); the partial
  // answer stays in the conversation.
  useEffect(() => () => { cancel.current.cancel?.(); }, []);

  const selection = () => {
    const v = getActiveView();
    if (!v || !activeFile || getActiveViewFile() !== activeFile) return null;
    const r = v.state.selection.main;
    return r.empty ? null : { file: activeFile, from: r.from, to: r.to, text: v.state.sliceDoc(r.from, r.to) };
  };

  const send = async (text: string) => {
    if (!text.trim() || busy) return;
    const sel = selection();
    let ctx = "";
    if (sel) ctx += `Selected LaTeX (from ${activeFile}):\n\`\`\`latex\n${sel.text}\n\`\`\`\n\n`;
    else if (useFile && activeFile) {
      const t = currentText(activeFile) ?? "";
      ctx += `Current file ${activeFile}${t.length > 60000 ? " (truncated to the first 60k characters)" : ""}:\n\`\`\`latex\n${t.slice(0, 60000)}\n\`\`\`\n\n`;
    }
    const userMsg: ChatMessage = { role: "user", content: text };
    const cleanPrev = msgs.filter((m) => !(m.role === "assistant" && (!m.content.trim() || m.content.startsWith("⚠ "))));
    const history = [...msgs, userMsg];
    setMsgs([...history, { role: "assistant", content: "", selection: sel }]);
    setInput("");
    setBusy(true);
    const apiMsgs: ChatMessage[] = [...cleanPrev.map(({ role, content }) => ({ role, content })), { role: "user", content: ctx + text }];
    const done = await askAI(SYSTEM_LATEX + `\nProject: ${project?.meta.name}, compiler ${project?.meta.engine}.`, apiMsgs, (d) => {
      setMsgs((m) => {
        if (!m.length) return m;
        const c = [...m];
        c[c.length - 1] = { ...c[c.length - 1], content: c[c.length - 1].content + d };
        return c;
      });
    }, cancel.current).catch((e) => ({ error: String(e), text: "", stopReason: null, requestId: "", model: null }));
    if (done.error) {
      setMsgs((m) => {
        if (!m.length) return m;
        const c = [...m];
        c[c.length - 1] = { role: "assistant", content: `⚠ ${done.error}` };
        return c;
      });
    } else {
      setMsgs((m) => {
        if (!m.length) return m;
        const last = m[m.length - 1];
        if (last.role !== "assistant" || last.content) return m;
        if (done.text) {
          const c = [...m];
          c[c.length - 1] = { ...last, content: done.text };
          return c;
        }
        // Cancelled before any text arrived: drop the empty assistant bubble.
        return m.slice(0, -1);
      });
    }
    setBusy(false);
  };

  const apply = (turn: Turn) => {
    const v = getActiveView();
    const code = extractLatexBlock(turn.content);
    if (!v || !activeFile || activeFile !== getActiveViewFile() || code === null) return;
    const sel = turn.selection;
    if (sel && (sel.file !== activeFile || sel.to > v.state.doc.length || v.state.sliceDoc(sel.from, sel.to) !== sel.text)) {
      useStore.getState().toast(t("The original selection in {file} is unavailable. Copy the suggestion to apply it manually.", { file: sel.file }));
      return;
    }
    const r = sel ?? v.state.selection.main;
    v.dispatch({ changes: { from: r.from, to: r.to, insert: code }, scrollIntoView: true });
    v.focus();
  };

  if (!settings.ai.enabled) {
    return (<><div className="panel-head"><h3>{t("AI assistant")}</h3></div><div className="empty">{t("The AI assistant is turned off.")} <button className="btn small" onClick={() => setDialog({ kind: "settings", tab: "ai" })}>{t("Settings")}</button></div></>);
  }
  return (
    <div className="chat">
      <div className="panel-head">
        <h3>{t("AI assistant")}</h3>
        <span className="faint small">{settings.ai.model}</span>
        <button className="btn ghost icon small" title={t("Clear conversation")} onClick={() => { cancel.current.cancel?.(); setBusy(false); setMsgs([]); }}><Trash2 size={14} /></button>
      </div>
      {hasKey === false && (
        <div className="col" style={{ padding: 10, borderBottom: "1px solid var(--border)" }}>
          <div className="small"><KeyRound size={13} /> {settings.ai.provider === "gemini"
            ? t("Add a Google Gemini API key (stored in {keychain}), or switch to another provider or a local model.", { keychain: keychain() })
            : t("Add an Anthropic API key (stored in {keychain}), or switch to another provider or a local model.", { keychain: keychain() })}</div>
          <button className="btn small primary" onClick={() => setDialog({ kind: "settings", tab: "ai" })}>{t("Set up AI")}</button>
        </div>
      )}
      <div className="chat-msgs" ref={listRef}>
        {msgs.length === 0 && (
          <div className="col small muted" style={{ gap: 10 }}>
            <div><Sparkles size={14} /> {t("Ask about LaTeX, your document or an error. Select text first to work on just that part.")}</div>
            <div className="row" style={{ flexWrap: "wrap" }}>
              {QUICK.map((q) => <button key={q.label} className="btn small" onClick={() => send(q.prompt)}><Wand2 size={12} /> {t(q.label)}</button>)}
            </div>
          </div>
        )}
        {msgs.map((m, i) => (
          <div key={i} className={`chat-msg ${m.role}`}>
            <MessageBody text={m.content || (busy && i === msgs.length - 1 ? "…" : "")} />
            {m.role === "assistant" && m.content && !busy && extractLatexBlock(m.content) && (
              <div className="row" style={{ marginTop: 6 }}>
                <button className="btn small" onClick={() => apply(m)}><ClipboardPaste size={12} /> {m.selection ? t("Replace selection") : t("Insert at cursor")}</button>
                <button className="btn small ghost" onClick={() => navigator.clipboard.writeText(extractLatexBlock(m.content) ?? "")}>{t("Copy")}</button>
              </div>
            )}
          </div>
        ))}
      </div>
      <div className="chat-input">
        <label className="check small muted"><input type="checkbox" checked={useFile} onChange={(e) => setUseFile(e.target.checked)} /> {t("Include the current file as context")}</label>
        <div className="row">
          <textarea className="input grow" rows={3} placeholder={t("Ask anything… (Enter to send, Shift+Enter for a new line)")} value={input}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); send(input); } }} />
          {busy ? (
            <button className="btn icon" title={t("Stop")} onClick={() => cancel.current.cancel?.()}><Square size={14} /></button>
          ) : (
            <button className="btn primary icon" title={t("Send")} onClick={() => send(input)}><Send size={14} /></button>
          )}
        </div>
      </div>
    </div>
  );
}

function MessageBody({ text }: { text: string }) {
  const parts = text.split(/```(?:\w+)?\n?/);
  return (
    <>
      {parts.map((p, i) => (i % 2 === 1 ? <pre key={i}>{p}</pre> : <span key={i}>{p}</span>))}
    </>
  );
}
