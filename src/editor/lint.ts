// Instant spelling / grammar / LaTeX-structure diagnostics (Rust vt-lint) merged with compile errors.
import { linter, lintGutter, type Diagnostic } from "@codemirror/lint";
import { StateEffect } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { api, type LogEntry } from "../api";
import { docText } from "../docs";
import { useStore } from "../store";
import { effectiveDialect } from "../settings";
import { t } from "../i18n";

let currentFile: string | null = null;
export function setLintFile(f: string | null) {
  currentFile = f;
}

const relintEffect = StateEffect.define<null>();

/** Re-runs the linter shortly, e.g. after a word was added to a dictionary or after a compile.
 *  (CodeMirror's `forceLinting` only acts while a lint run is already pending.) */
export function requestRelint(view: EditorView) {
  view.dispatch({ effects: relintEffect.of(null) });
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
        const project = useStore.getState().project;
        const meta = project?.meta;
        const opts = {
          structure: s.structure,
          spelling: s.spelling,
          grammar: s.grammar,
          dialect: effectiveDialect(meta, s.dialect),
          userWords: [...s.userWords, ...(meta?.dictionary ?? [])],
          disabledRules: s.disabledRules,
        };
        let diags: Diagnostic[] = [];
        const fileAtStart = currentFile;
        if (fileAtStart && /\.(tex|ltx)$/i.test(fileAtStart) && (s.structure || s.spelling || s.grammar)) {
          try {
            const text = docText(view.state.doc);
            const res = await api.lint(text, opts, project?.path);
            // Guard against stale async results if the user switched files or kept typing.
            if (currentFile !== fileAtStart || docText(view.state.doc) !== text) {
              return compileDiagnostics(view);
            }
            const len = view.state.doc.length;
            diags = res
              .filter((d) => d.to <= len && d.from <= d.to)
              .map((d) => {
                const actions = d.suggestions.slice(0, 5).map((sug) => ({
                  name: sug === "" ? t("Remove") : sug.length > 24 ? sug.slice(0, 22) + "…" : sug,
                  apply(v: EditorView, from: number, to: number) {
                    v.dispatch({ changes: { from, to, insert: sug } });
                  },
                }));
                // Spelling, and "write as two words" findings on a single unknown word.
                if (d.kind === "spelling" || d.rule === "harper:SplitWords") {
                  actions.push({
                    name: t("Add to dictionary"),
                    apply(v: EditorView, from: number, to: number) {
                      const word = v.state.sliceDoc(from, to).trim();
                      if (!word) return;
                      const st = useStore.getState();
                      const next = Array.from(new Set([...st.settings.lint.userWords, word]));
                      st.setSettings({ lint: { userWords: next } }).then(() => requestRelint(v));
                    },
                  });
                  actions.push({
                    name: t("Add to project dictionary"),
                    apply(v: EditorView, from: number, to: number) {
                      const word = v.state.sliceDoc(from, to).trim();
                      if (!word) return;
                      const st = useStore.getState();
                      if (!st.project) return;
                      const next = Array.from(new Set([...(st.project.meta.dictionary ?? []), word]));
                      st.updateMeta({ dictionary: next }).then(() => requestRelint(v));
                    },
                  });
                } else if (d.kind !== "syntax") {
                  actions.push({
                    name: t("Ignore rule"),
                    apply(v: EditorView) {
                      const st = useStore.getState();
                      const next = Array.from(new Set([...st.settings.lint.disabledRules, d.rule]));
                      st.setSettings({ lint: { disabledRules: next } }).then(() => requestRelint(v));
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
      {
        delay: 250,
        needsRefresh: (update) => update.transactions.some((tr) => tr.effects.some((e) => e.is(relintEffect))),
      },
    ),
    lintGutter({ hoverTime: 150 }),
  ];
}
