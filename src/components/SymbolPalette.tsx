import { useMemo, useState } from "react";
import { X } from "lucide-react";
import { symbolCategories } from "../data/symbols";
import { useStore } from "../store";
import { t } from "../i18n";

export default function SymbolPalette({ onInsert }: { onInsert: (cmd: string) => void }) {
  const [cat, setCat] = useState(symbolCategories[0]?.id ?? "");
  const [q, setQ] = useState("");
  const list = useMemo(() => {
    if (q.trim()) {
      const t = q.toLowerCase();
      return symbolCategories.flatMap((c) => c.symbols).filter((s) => s.name.toLowerCase().includes(t) || s.cmd.toLowerCase().includes(t) || s.tags?.some((x) => x.includes(t)));
    }
    return symbolCategories.find((c) => c.id === cat)?.symbols ?? [];
  }, [cat, q]);
  return (
    <div className="symbols">
      <div className="cats">
        <input className="input" style={{ width: 160, height: 26 }} placeholder={t("Search symbols…")} value={q} onChange={(e) => setQ(e.target.value)} />
        {symbolCategories.map((c) => (
          <button key={c.id} className={!q && cat === c.id ? "on" : ""} onClick={() => { setCat(c.id); setQ(""); }}>{t(c.name)}</button>
        ))}
        <div className="grow" />
        <button className="btn ghost icon small" onClick={() => useStore.setState({ showSymbols: false })}><X size={14} /></button>
      </div>
      <div className="grid">
        {list.map((s) => (
          <div
            key={s.cmd}
            className="sym"
            title={s.pkg ? `${s.cmd}  ${t("(needs {command})", { command: `\\usepackage{${s.pkg}}` })}` : s.cmd}
            onClick={() => onInsert(s.cmd.replace(/\{a\}/g, "{${1:a}}").replace(/\{A\}/g, "{${1:A}}"))}
          >
            {s.char}
          </div>
        ))}
      </div>
    </div>
  );
}
