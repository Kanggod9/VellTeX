// A short highlight on a range of the editor (the word found from a PDF double-click).
import { StateEffect, StateField } from "@codemirror/state";
import { Decoration, EditorView, type DecorationSet } from "@codemirror/view";

const setFlash = StateEffect.define<{ from: number; to: number } | null>();
const flashMark = Decoration.mark({ class: "cm-sync-flash" });

export const flashField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(value, tr) {
    value = value.map(tr.changes);
    for (const e of tr.effects) {
      if (e.is(setFlash)) value = e.value && e.value.to > e.value.from ? Decoration.set([flashMark.range(e.value.from, e.value.to)]) : Decoration.none;
    }
    return value;
  },
  provide: (f) => EditorView.decorations.from(f),
});

const timers = new WeakMap<EditorView, number>();

/** Highlights `from`–`to` for `ms` milliseconds (replacing an earlier flash that is still showing). */
export function flashRange(view: EditorView, from: number, to: number, ms = 1600) {
  window.clearTimeout(timers.get(view));
  view.dispatch({ effects: setFlash.of({ from, to }) });
  timers.set(
    view,
    window.setTimeout(() => {
      timers.delete(view);
      if (view.dom.isConnected) view.dispatch({ effects: setFlash.of(null) });
    }, ms),
  );
}
