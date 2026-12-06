import { useEffect, useState } from "react";
import { useStore } from "./store";
import Dashboard from "./components/Dashboard";
import EditorLayout from "./components/EditorLayout";
import Dialogs from "./components/Dialogs";
import { UpdateNotice } from "./components/Updates";
import { startUpdateChecks } from "./updates";
import { startAgentBridge } from "../agent/webview/bridge";
import { AgentActivity } from "../agent/webview/AgentUi";

function useTheme() {
  const theme = useStore((s) => s.settings.theme);
  const [systemDark, setSystemDark] = useState(() => window.matchMedia("(prefers-color-scheme: dark)").matches);
  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const fn = () => setSystemDark(mq.matches);
    mq.addEventListener("change", fn);
    return () => mq.removeEventListener("change", fn);
  }, []);
  const dark = theme === "dark" || (theme === "system" && systemDark);
  useEffect(() => {
    document.documentElement.dataset.theme = dark ? "dark" : "light";
  }, [dark]);
  return dark;
}

export default function App() {
  const init = useStore((s) => s.init);
  const view = useStore((s) => s.view);
  const projectPath = useStore((s) => s.project?.path);
  const loaded = useStore((s) => s.settingsLoaded);
  const toasts = useStore((s) => s.toasts);
  const dark = useTheme();

  useEffect(() => {
    init();
    // Block the webview's default file-drop navigation and context menu outside inputs.
    const prevent = (e: DragEvent) => e.preventDefault();
    window.addEventListener("dragover", prevent);
    window.addEventListener("drop", prevent);
    return () => {
      window.removeEventListener("dragover", prevent);
      window.removeEventListener("drop", prevent);
    };
  }, [init]);

  // Tool calls from AI agents (agent/README.md), once settings are loaded.
  useEffect(() => {
    if (loaded) startAgentBridge().catch((e) => console.error("agent bridge", e));
  }, [loaded]);

  // Look for a new release shortly after start-up and once a day (Settings → Updates).
  useEffect(() => {
    if (loaded) startUpdateChecks();
  }, [loaded]);

  if (!loaded) return <div className="pdf-empty"><span className="spinner" /></div>;
  return (
    <>
      {view === "dashboard" ? <Dashboard /> : <EditorLayout key={projectPath} dark={dark} />}
      <Dialogs />
      <AgentActivity />
      <UpdateNotice />
      <div className="toasts">
        {toasts.map((t) => (
          <div key={t.id} className={`toast ${t.kind}`}>{t.text}</div>
        ))}
      </div>
    </>
  );
}
