// Streaming AI helper: wraps the backend `ai_chat` command and its `ai-delta` events.
import { listen } from "@tauri-apps/api/event";
import { api, type AiDone, type ChatMessage } from "./api";
import { useStore } from "./store";

export const SYSTEM_LATEX = `You are a LaTeX expert embedded in VellTeX, a local LaTeX editor (TeX Live 2026, Overleaf-compatible).
Be concise and concrete. When you propose LaTeX code, put it in a single fenced block with the language tag "latex".
Prefer minimal, standard solutions that also compile on Overleaf.`;

export const SYSTEM_DEBUG = `${SYSTEM_LATEX}
You are helping debug a LaTeX compile error. Answer in this structure:
**Cause** — one or two sentences explaining what went wrong, in plain language.
**Fix** — the concrete change, then a corrected snippet in a \`\`\`latex block that can replace the offending lines.
If the error is caused by a missing package, name the package and the \\usepackage line.`;

const GEMINI_THREE_LEVEL_MODELS = new Set(["gemini-4-carbon", "gemini-4-argon"]);

export function aiConfig() {
  const a = useStore.getState().settings.ai;
  const effort =
    a.provider === "gemini" && GEMINI_THREE_LEVEL_MODELS.has(a.model) && (a.effort === "xhigh" || a.effort === "max")
      ? "high"
      : a.effort;
  const maxTokens = a.provider === "gemini" ? 32768 : 16000;
  return { provider: a.provider, model: a.model, baseUrl: a.baseUrl, effort, maxTokens };
}

export async function askAI(system: string, messages: ChatMessage[], onDelta: (text: string) => void, signal?: { cancel?: () => void }): Promise<AiDone> {
  const requestId = `ai-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
  let cancelled = false;
  let started = false;
  const cancel = () => {
    cancelled = true;
    if (started) void api.aiCancel(requestId).catch(console.error);
  };
  if (signal) signal.cancel = cancel;
  let unlisten: (() => void) | undefined;
  try {
    unlisten = await listen<{ requestId: string; text: string }>("ai-delta", (e) => {
      if (!cancelled && e.payload.requestId === requestId) onDelta(e.payload.text);
    });
    if (cancelled) return { requestId, text: "", stopReason: "cancelled", model: null, error: null };
    started = true;
    return await api.aiChat(requestId, aiConfig(), system, messages);
  } finally {
    if (signal?.cancel === cancel) delete signal.cancel;
    unlisten?.();
  }
}

/** Extract the first ```latex fenced block from a reply. */
export function extractLatexBlock(text: string): string | null {
  const fences = /^ {0,3}(`{3,})([^`\r\n]*)\r?\n([\s\S]*?)^ {0,3}\1`*[ \t]*\r?$/gm;
  for (const match of text.matchAll(fences)) {
    if (/^(?:latex|tex)?$/i.test(match[2].trim())) return match[3].replace(/\r?\n$/, "");
  }
  return null;
}
