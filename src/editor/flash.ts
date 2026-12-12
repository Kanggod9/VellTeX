// A short highlight on a range of the editor (the word found from a PDF double-click).
import { StateEffect, StateField } from "@codemirror/state";
import { Decoration, EditorView, type DecorationSet } from "@codemirror/view";

const setFlash = StateEffect.define<{ from: number; to: number; alt: boolean } | null>();
const flashMarkA = Decoration.mark({ class: "cm-sync-flash" });
const flashMarkB = Decoration.mark({ class: "cm-sync-flash-alt" });

export const flashField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(value, tr) {
    value = value.map(tr.changes);
    for (const e of tr.effects) {
      if (e.is(setFlash)) {
        const mark = e.value?.alt ? flashMarkB : flashMarkA;
        value = e.value && e.value.to > e.value.from ? Decoration.set([mark.range(e.value.from, e.value.to)]) : Decoration.none;
      }
    }
    return value;
  },
  provide: (f) => EditorView.decorations.from(f),
});

const timers = new WeakMap<EditorView, number>();
let flashToggle = false;

/** Cancels any pending flash timer and clears the flash decoration on `view`. */
export function clearFlash(view: EditorView) {
  window.clearTimeout(timers.get(view));
  timers.delete(view);
  if (view.state.field(flashField, false)?.size) {
    view.dispatch({ effects: setFlash.of(null) });
  }
}

/** Highlights `from`–`to` for `ms` milliseconds (replacing an earlier flash that is still showing). */
export function flashRange(view: EditorView, from: number, to: number, ms = 1600) {
  window.clearTimeout(timers.get(view));
  flashToggle = !flashToggle;
  view.dispatch({ effects: setFlash.of({ from, to, alt: flashToggle }) });
  timers.set(
    view,
    window.setTimeout(() => {
      timers.delete(view);
      if (view.dom.isConnected) view.dispatch({ effects: setFlash.of(null) });
    }, ms),
  );
}
