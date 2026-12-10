// The agent's visible footprint in the window: an activity indicator, and Settings → AI agents.
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Bot, Copy, Check } from "lucide-react";
import { useAgentActivity } from "./bridge";
import { useStore } from "../../src/store";
import { errMsg } from "../../src/api";
import { t, tn, tx } from "../../src/i18n";
import "./agent.css";

/** Small pill in the bottom-right corner while an agent works (and for a few seconds after). */
export function AgentActivity() {
  const { running, last } = useAgentActivity();
  const [, tick] = useState(0);
  useEffect(() => {
    if (!last) return;
    const t = window.setTimeout(() => tick((n) => n + 1), 6050);
    return () => window.clearTimeout(t);
  }, [last?.at]);
  const recent = last && Date.now() - last.at < 6000;
  if (!running.length && !recent) return null;
  const text = running.length ? `${running[running.length - 1]}…` : last!.ok ? last!.title : t("{action} failed", { action: last!.title });
  return (
    <div className={`agent-activity ${running.length ? "busy" : last!.ok ? "" : "failed"}`} title={t("An AI agent is using VellTeX (Settings → AI agents)")}>
      <Bot size={14} />
      <span>{t("Agent: {action}", { action: text })}</span>
      {running.length > 0 && <span className="spinner" />}
    </div>
  );
}

interface Snippet { id: string; name: string; location: string; text: string }
interface AgentInfo { running: boolean; port: number | null; exe: string; discoveryDir: string; toolCount: number; configs: Snippet[] }

function CopyBox({ text }: { text: string }) {
  const [done, setDone] = useState(false);
  const timer = useRef<number | null>(null);
  useEffect(() => () => { if (timer.current !== null) window.clearTimeout(timer.current); }, []);
  return (
    <div className="agent-snippet">
      <pre>{text}</pre>
      <button
        className="btn ghost icon small"
        title={t("Copy")}
        onClick={() => {
          navigator.clipboard
            .writeText(text)
            .then(() => {
              setDone(true);
              if (timer.current !== null) window.clearTimeout(timer.current);
              timer.current = window.setTimeout(() => setDone(false), 1500);
            })
            .catch(() => {});
        }}
      >
        {done ? <Check size={14} /> : <Copy size={14} />}
      </button>
    </div>
  );
}

export function AgentSettings() {
  const s = useStore();
  const enabled = (s.settings as any).agent?.enabled !== false;
  const [info, setInfo] = useState<AgentInfo | null>(null);
  const [pick, setPick] = useState("claude-code");
  const count = useAgentActivity((a) => a.count);

  useEffect(() => {
    invoke<AgentInfo>("agent_info").then(setInfo).catch(() => {});
  }, []);

  const toggle = async (on: boolean) => {
    try {
      const next = await invoke<AgentInfo>("agent_set_enabled", { enabled: on });
      setInfo(next);
      await s.setSettings({ agent: { enabled: on } });
    } catch (e) {
      s.toast(errMsg(e), "error");
    }
  };

  const snippet = info?.configs.find((c) => c.id === pick);
  return (
    <div className="form-grid">
      <label>{t("Agent access")}</label>
      <div className="col">
        <label className="check">
          <input type="checkbox" checked={enabled} onChange={(e) => toggle(e.target.checked)} /> {t("Let AI agents on this computer control VellTeX")}
        </label>
        <div className="hint-text">
          {t("Agents such as Claude Code, Codex, Cursor, Gemini CLI or VS Code Copilot can open projects, edit files (as undoable edits, kept in History), compile, read errors and look at the PDF. Only programs running as you on this computer can connect: the interface listens on 127.0.0.1 and needs a secret token stored in your user folder.")}
          {info && <>{" "}{info.running ? tn("Listening on port {port}; {n} request this session.", "Listening on port {port}; {n} requests this session.", count, { port: info.port ?? "" }) : t("Off.")}</>}
        </div>
      </div>
      <label>{t("Connect an agent")}</label>
      <div className="col">
        <select className="select" value={pick} onChange={(e) => setPick(e.target.value)}>
          {info?.configs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
        </select>
        {snippet && (
          <>
            <div className="hint-text">{snippet.location === "terminal" ? t("Run in a terminal:") : t("Add to {file}:", { file: snippet.location })}</div>
            <CopyBox text={snippet.text} />
          </>
        )}
        <div className="hint-text">
          {tx("Every agent starts the same MCP server: {command} ({n} tools). If VellTeX is not running, the first tool call starts it. The server follows the newest installed release, so updates need no change here. Agents without MCP can use {cli} or the HTTP API described in the repository's {readme}.", {
            command: <code>{info?.exe ?? "velltex"} mcp</code>,
            n: info?.toolCount ?? "…",
            cli: <code>{"velltex agent call <tool> '<json>'"}</code>,
            readme: <code>agent/README.md</code>,
          })}
        </div>
      </div>
    </div>
  );
}
