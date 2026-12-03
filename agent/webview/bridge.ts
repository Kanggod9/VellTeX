// Receives tool calls from the agent relay (Rust, agent/bridge/src/relay.rs) and answers them.
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import catalog from "../protocol/tools.json";
import { handlers } from "./handlers";
import { errMsg } from "../../src/api";

interface ToolDef {
  name: string;
  title: string;
  inputSchema: { properties: Record<string, any>; required?: string[] };
}
const tools = new Map<string, ToolDef>((catalog.tools as unknown as ToolDef[]).map((t) => [t.name, t]));

/** What agents are doing, for the indicator in the window. */
export const useAgentActivity = create<{ running: string[]; last: { title: string; ok: boolean; at: number } | null; count: number }>(() => ({
  running: [],
  last: null,
  count: 0,
}));

function typeOk(v: unknown, s: any): boolean {
  switch (s?.type) {
    case "string":
      return typeof v === "string";
    case "integer":
      return typeof v === "number" && Number.isInteger(v);
    case "number":
      return typeof v === "number" && Number.isFinite(v);
    case "boolean":
      return typeof v === "boolean";
    case "array":
      return Array.isArray(v);
    case "object":
      return !!v && typeof v === "object" && !Array.isArray(v);
    default:
      return true;
  }
}

/** Check arguments against the tool's schema (types, enums, required, unknown fields). */
export function validate(tool: ToolDef, args: Record<string, unknown>): void {
  const props = tool.inputSchema.properties ?? {};
  for (const r of tool.inputSchema.required ?? []) {
    if (args[r] === undefined || args[r] === null) throw new Error(`${tool.name}: missing required argument "${r}"`);
  }
  for (const [k, v] of Object.entries(args)) {
    const s = props[k];
    if (!s) throw new Error(`${tool.name}: unknown argument "${k}" (expected: ${Object.keys(props).join(", ") || "none"})`);
    if (v === undefined || v === null) continue;
    if (!typeOk(v, s)) throw new Error(`${tool.name}: "${k}" must be ${s.type === "integer" ? "an integer" : `a ${s.type}`}`);
    if (s.enum && !s.enum.includes(v)) throw new Error(`${tool.name}: "${k}" must be one of ${s.enum.join(", ")}`);
    if (s.type === "array" && s.items?.enum) {
      for (const x of v as unknown[]) if (!s.items.enum.includes(x)) throw new Error(`${tool.name}: "${k}" items must be among ${s.items.enum.join(", ")}`);
    }
  }
}

let started = false;

export async function startAgentBridge() {
  if (started) return;
  started = true;
  if (import.meta.env.DEV) {
    for (const name of tools.keys()) if (!handlers[name]) console.warn(`agent tool ${name} has no handler`);
  }
  await listen<{ id: number; tool: string; args: Record<string, unknown> }>("agent-request", async (e) => {
    const { id, tool, args } = e.payload;
    const def = tools.get(tool);
    useAgentActivity.setState((s) => ({ running: [...s.running, def?.title ?? tool], count: s.count + 1 }));
    let reply: { id: number; ok: boolean; result?: unknown; error?: string };
    try {
      const h = handlers[tool];
      if (!def || !h) throw new Error(`unknown tool ${tool}`);
      validate(def, args ?? {});
      const result = await h(args ?? {});
      reply = { id, ok: true, result: result === undefined ? null : result };
    } catch (err) {
      reply = { id, ok: false, error: errMsg(err) };
    }
    useAgentActivity.setState((s) => {
      const i = s.running.indexOf(def?.title ?? tool);
      const running = i === -1 ? s.running : [...s.running.slice(0, i), ...s.running.slice(i + 1)];
      return { running, last: { title: def?.title ?? tool, ok: reply.ok, at: Date.now() } };
    });
    await invoke("agent_respond", reply).catch((err) => console.error("agent_respond failed", err));
  });
  await invoke("agent_ready").catch(() => {});
}
