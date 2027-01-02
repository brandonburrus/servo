import { type EditorState, StateEffect, StateField, type TransactionSpec } from "@codemirror/state";
import { Decoration, EditorView, WidgetType } from "@codemirror/view";

/** Where a recording writes: what it wrote so far, and the words after that which can still change. */
interface Spoken {
  from: number;
  to: number;
  pending: string;
}

const set = StateEffect.define<Spoken | null>();

/** The words that can still change. They are not in the text yet. */
class Pending extends WidgetType {
  constructor(private readonly words: string) {
    super();
  }
  override eq(it: Pending) {
    return it.words === this.words;
  }
  override toDOM() {
    return Object.assign(document.createElement("span"), { className: "spk", textContent: this.words });
  }
  override updateDOM(dom: HTMLElement) {
    dom.textContent = this.words;
    return true;
  }
}

export const spoken = StateField.define<Spoken | null>({
  create: () => null,
  update(now, it) {
    for (const effect of it.effects) if (effect.is(set)) return effect.value;
    if (!now || !it.docChanged) return now;
    // What is typed beside the words is not theirs, and with the whole text their place is gone.
    if (!it.newDoc.length && it.startState.doc.length) return null;
    return { ...now, from: it.changes.mapPos(now.from, -1), to: it.changes.mapPos(now.to, -1) };
  },
  provide: (field) => EditorView.decorations.from(field, (it) =>
    it?.pending ? Decoration.set(Decoration.widget({ widget: new Pending(it.pending), side: -1 }).range(it.to)) : Decoration.none),
});

/** Write from the caret on. */
export const begins = ({ selection: { main: { head } } }: EditorState): TransactionSpec =>
  ({ selection: { anchor: head }, effects: set.of({ from: head, to: head, pending: "" }) });

/** The place is gone, since all of the text is another one. */
export const isOver = set.of(null);

/** All of the text becomes `text`. What was said keeps its place where something was only added before or after it. */
export function moves(state: EditorState, text: string) {
  const it = state.field(spoken), was = state.doc.toString();
  if (!it) return isOver;
  if (text.startsWith(was.slice(0, it.to))) return set.of(it);
  const by = text.length - was.length;
  return text.endsWith(was) ? set.of({ ...it, from: it.from + by, to: it.to + by }) : isOver;
}

/** Put what settled into the text, and show what can still change after it. */
export function says(state: EditorState, settled: string, pending: string): TransactionSpec {
  const { from, to } = state.field(spoken)!;
  const before = to > 0 ? state.sliceDoc(to - 1, to) : "";
  // Words that go on have their own spaces. The first ones are set apart from what they follow.
  const spaced = (words: string, isFirst: boolean, after: string) => {
    const said = words.replace(/\s+/g, " ");
    if (!isFirst) return said;
    const own = said.trimStart();
    return own && /\S/.test(after) ? ` ${own}` : own;
  };
  const insert = spaced(settled, from === to, before);
  const isFirst = from === to && !insert;
  const at = to + insert.length;
  const { main } = state.selection;
  return {
    ...(insert ? { changes: { from: to, insert } } : {}),
    // A caret that the owner put elsewhere stays there.
    ...(insert && main.empty && main.head === to ? { selection: { anchor: at } } : {}),
    effects: set.of({ from, to: at, pending: spaced(pending, isFirst, insert.slice(-1) || before) }),
    scrollIntoView: main.empty && main.head === to,
  };
}

/** Nothing more comes. The words stay, apart from one that follows them, or go again. */
export function ends(state: EditorState, keeps: boolean): TransactionSpec {
  const { from, to } = state.field(spoken)!;
  const { main } = state.selection;
  const joins = keeps && from < to && /\S/.test(state.sliceDoc(to - 1, to)) && /[\p{L}\p{N}]/u.test(state.sliceDoc(to, to + 1));
  return {
    ...(joins ? { changes: { from: to, insert: " " }, ...(main.empty && main.head === to ? { selection: { anchor: to + 1 } } : {}) } : {}),
    ...(!keeps && from < to ? { changes: { from, to } } : {}),
    effects: set.of(null),
  };
}
