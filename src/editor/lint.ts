// Instant spelling / grammar / LaTeX-structure diagnostics (Rust vt-lint) merged with compile errors.
import { linter, lintGutter, type Diagnostic, forceLinting } from "@codemirror/lint";
import type { EditorView } from "@codemirror/view";
import { api, type LogEntry } from "../api";
import { useStore } from "../store";

let currentFile: string | null = null;
export function setLintFile(f: string | null) {
  currentFile = f;
}

function compileDiagnostics(view: EditorView): Diagnostic[] {
  const r = useStore.getState().compile.result;
  if (!r || !currentFile) return [];
  const out: Diagnostic[] = [];
  const doc = view.state.doc;
  const curLower = currentFile.toLowerCase();
  for (const e of r.entries as LogEntry[]) {
    if (!e.file || !e.line || e.file.toLowerCase() !== curLower) continue;
    if (e.line > doc.lines) continue;
    const line = doc.line(e.line);
    out.push({
      from: line.from,
      to: line.to,
      severity: e.level === "error" ? "error" : e.level === "warning" ? "warning" : "info",
      source: "compiler",
      message: e.message + (e.hint ? `\n\n💡 ${e.hint.title}: ${e.hint.suggestions[0] ?? e.hint.explanation}` : ""),
      markClass: e.level === "typesetting" ? "cm-lint-typesetting" : undefined,
    });
  }
  return out;
}

export function latexLinter() {
  return [
    linter(
      async (view) => {
        const s = useStore.getState().settings.lint;
        const meta = useStore.getState().project?.meta;
        const text = view.state.doc.toString();
        const opts = {
          structure: s.structure,
          spelling: s.spelling,
          grammar: s.grammar,
          dialect: meta?.spellLanguage || s.dialect,
          userWords: [...s.userWords, ...(meta?.dictionary ?? [])],
          disabledRules: s.disabledRules,
        };
        let diags: Diagnostic[] = [];
        const fileAtStart = currentFile;
        if (fileAtStart && /\.(tex|ltx)$/i.test(fileAtStart) && (s.structure || s.spelling || s.grammar)) {
          try {
            const res = await api.lint(text, opts);
            // Guard against stale async results if the user switched files or kept typing.
            if (currentFile !== fileAtStart || view.state.doc.toString() !== text) {
              return compileDiagnostics(view);
            }
            const len = view.state.doc.length;
            diags = res
              .filter((d) => d.to <= len && d.from <= d.to)
              .map((d) => {
                const actions = d.suggestions.slice(0, 5).map((sug) => ({
                  name: sug === "" ? "Remove" : sug.length > 24 ? sug.slice(0, 22) + "…" : sug,
                  apply(v: EditorView, from: number, to: number) {
                    v.dispatch({ changes: { from, to, insert: sug } });
                  },
                }));
                if (d.kind === "spelling") {
                  actions.push({
                    name: "Add to dictionary",
                    apply(v: EditorView, from: number, to: number) {
                      const word = v.state.sliceDoc(from, to).trim();
                      if (!word) return;
                      const st = useStore.getState();
                      const next = Array.from(new Set([...st.settings.lint.userWords, word]));
                      st.setSettings({ lint: { userWords: next } }).then(() => forceLinting(v));
                    },
                  });
                  actions.push({
                    name: "Add to project dictionary",
                    apply(v: EditorView, from: number, to: number) {
                      const word = v.state.sliceDoc(from, to).trim();
                      if (!word) return;
                      const st = useStore.getState();
                      if (!st.project) return;
                      const next = Array.from(new Set([...(st.project.meta.dictionary ?? []), word]));
                      st.updateMeta({ dictionary: next }).then(() => forceLinting(v));
                    },
                  });
                } else if (d.kind !== "syntax") {
                  actions.push({
                    name: "Ignore rule",
                    apply(v: EditorView) {
                      const st = useStore.getState();
                      const next = Array.from(new Set([...st.settings.lint.disabledRules, d.rule]));
                      st.setSettings({ lint: { disabledRules: next } }).then(() => forceLinting(v));
                    },
                  });
                }
                return {
                  from: d.from,
                  to: Math.max(d.to, d.from),
                  severity: d.severity === "hint" ? "hint" : d.severity,
                  source: d.kind,
                  message: d.message,
                  markClass: `cm-lint-${d.kind}`,
                  actions,
                } as Diagnostic;
              });
          } catch (e) {
            console.warn("lint failed", e);
          }
        }
        return [...diags, ...compileDiagnostics(view)];
      },
      { delay: 250 },
    ),
    lintGutter({ hoverTime: 150 }),
  ];
}
