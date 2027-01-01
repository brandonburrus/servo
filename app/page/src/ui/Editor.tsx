import { defaultKeymap, history, historyKeymap, indentLess, indentMore } from "@codemirror/commands";
import { indentUnit } from "@codemirror/language";
import { EditorSelection, EditorState, type Extension, Prec, RangeSet, RangeSetBuilder, StateEffect, StateField } from "@codemirror/state";
import {
  Decoration, type DecorationSet, EditorView, GutterMarker, ViewPlugin, type ViewUpdate, drawSelection, gutter, highlightActiveLine, highlightSpecialChars, keymap, lineNumbers,
} from "@codemirror/view";
import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Edit } from "../model/edits";
import { HIDDEN_ONES, spelled } from "../model/seen";
import type { Spot } from "../model/files";
import type { FindInFile } from "../model/find-in-file";
import { useStore } from "../model/store";
import { ROOM, bringAcross, useSought } from "./FindInFile";
import { useSpot } from "./spot";
import { Beside } from "./PickedBar";

/** The colors are read again when nothing was typed for this long. */
const REST = 60;
/** What can be done with a selection made by keys stands there when no more come. */
const SETTLED = 350;

const inks = new Map<string, Decoration>();
const ink = (color: string) => {
  let it = inks.get(color);
  if (!it) inks.set(color, (it = Decoration.mark({ attributes: { style: `color:var(${color})${color === "--kk" ? ";font-style:italic" : ""}` } })));
  return it;
};
const again = StateEffect.define<null>();

/** The app's own colors, for the lines near the view. While the owner types, they go along with the text. */
const inColors = (edit: Edit) => ViewPlugin.fromClass(class {
  decorations: DecorationSet;
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly view: EditorView) {
    this.decorations = this.read(view);
  }
  update(update: ViewUpdate) {
    if (update.docChanged) {
      this.decorations = this.decorations.map(update.changes);
      clearTimeout(this.timer);
      this.timer = setTimeout(() => {
        this.timer = undefined;
        this.view.dispatch({ effects: again.of(null) });
      }, REST);
    } else if (update.transactions.some((it) => it.effects.some((one) => one.is(again))) || (update.viewportChanged && !this.timer)) this.decorations = this.read(update.view);
  }
  destroy() {
    clearTimeout(this.timer);
  }
  private read({ state: { doc }, viewport }: EditorView): DecorationSet {
    const made = new RangeSetBuilder<Decoration>();
    for (const { from, parts } of edit.colors(doc, doc.lineAt(viewport.from).number, doc.lineAt(viewport.to).number)) {
      let at = from;
      for (const { text, color } of parts) {
        const end = at + text.length;
        if (color && end > viewport.from && at < viewport.to) made.add(at, end, ink(color));
        at = end;
      }
    }
    return made.finish();
  }
}, { decorations: (it) => it.decorations });

const isNew = new (class extends GutterMarker {
  override elementClass = "m";
})();
const newLines = StateEffect.define<ReadonlySet<number>>();
/** The lines that are others than before the session. */
const news = StateField.define<RangeSet<GutterMarker>>({
  create: () => RangeSet.empty,
  update(marks, { changes, effects, state }) {
    marks = marks.map(changes);
    for (const it of effects) {
      if (!it.is(newLines)) continue;
      const numbers = [...it.value].filter((n) => n >= 1 && n <= state.doc.lines).sort((a, b) => a - b);
      marks = RangeSet.of(numbers.map((n) => isNew.range(state.doc.line(n).from)));
    }
    return marks;
  },
});

const hitLines = StateEffect.define<readonly [first: number, last: number]>();
const isHit = Decoration.line({ class: "hit1" });
/** The lines that a message names, until something is typed or selected here. */
const hits = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(marks, { docChanged, effects, state, selection }) {
    if (docChanged || selection) marks = Decoration.none;
    for (const it of effects) {
      if (!it.is(hitLines)) continue;
      const [first, last] = it.value;
      const lines: number[] = [];
      for (let n = Math.max(first, 1); n <= Math.min(last, state.doc.lines); n += 1) lines.push(state.doc.line(n).from);
      marks = Decoration.set(lines.map((from) => isHit.range(from)));
    }
    return marks;
  },
  provide: (it) => EditorView.decorations.from(it),
});

/** What the search found, in order, and which of them is shown. */
interface Hits { all: { from: number; to: number }[]; now: number }
const newHits = StateEffect.define<Hits>();
const [found, foundNow] = ["fnd", "fnw"].map((it) => Decoration.mark({ class: it })) as [Decoration, Decoration];
const sought = StateField.define<Hits>({
  create: () => ({ all: [], now: 0 }),
  update(hits, { changes, effects }) {
    for (const it of effects) if (it.is(newHits)) return it.value;
    if (changes.empty || !hits.all.length) return hits;
    // They are looked for again once the owner stops typing.
    return { ...hits, all: hits.all.map((it) => ({ from: changes.mapPos(it.from, 1), to: changes.mapPos(it.to, -1) })) };
  },
});
/** Only those near the view are marked, since there can be very many. */
const marksFound = ViewPlugin.fromClass(class {
  decorations: DecorationSet;
  constructor(view: EditorView) {
    this.decorations = this.read(view);
  }
  update(update: ViewUpdate) {
    if (update.viewportChanged || update.startState.field(sought) !== update.state.field(sought)) this.decorations = this.read(update.view);
  }
  private read({ state, viewport }: EditorView): DecorationSet {
    const { all, now } = state.field(sought);
    const made = new RangeSetBuilder<Decoration>();
    let [low, high] = [0, all.length];
    while (low < high) {
      const at = (low + high) >> 1;
      if (all[at]!.to < viewport.from) low = at + 1;
      else high = at;
    }
    for (let at = low; at < all.length && all[at]!.from <= viewport.to; at += 1)
      if (all[at]!.from < all[at]!.to) made.add(all[at]!.from, all[at]!.to, at === now ? foundNow : found);
    return made.finish();
  }
}, { decorations: (it) => it.decorations });

/** The lines around `number` up to an empty one, for a double click on it. */
function blockOf({ doc }: EditorState, number: number): [number, number] {
  const goes = (n: number) => n >= 1 && n <= doc.lines && doc.line(n).text.trim() !== "";
  let [a, b] = [number, number];
  while (goes(a - 1)) a -= 1;
  while (goes(b + 1)) b += 1;
  return [a, b];
}

/** The numbers pick whole lines: one with a click, and several by dragging or with `⇧`. */
function pickLines(view: EditorView, at: number, event: MouseEvent): boolean {
  if (event.button !== 0) return false;
  event.preventDefault();
  view.focus();
  const { state } = view;
  const number = state.doc.lineAt(at).number;
  const pick = (from: number, to: number) => {
    const { doc } = view.state;
    const [first, last] = [doc.line(Math.min(from, to)).from, doc.line(Math.max(from, to))];
    const end = Math.min(last.to + 1, doc.length);
    view.dispatch({ selection: from <= to ? EditorSelection.range(first, end) : EditorSelection.range(end, first), userEvent: "select.pointer" });
  };
  if (event.detail > 1) {
    pick(...blockOf(state, number));
    return true;
  }
  const { main } = state.selection;
  const from = event.shiftKey ? state.doc.lineAt(main.anchor > main.head ? Math.max(main.anchor - 1, main.from) : main.anchor).number : number;
  // A click on the only line that is picked lets go of it.
  const line = state.doc.line(number);
  if (!event.shiftKey && !main.empty && main.from === line.from && main.to === Math.min(line.to + 1, state.doc.length)) {
    view.dispatch({ selection: { anchor: line.from } });
    return true;
  }
  pick(from, number);
  let y = event.clientY;
  let scroller: HTMLElement | null = view.dom.closest(".cme");
  const reach = () => pick(from, view.state.doc.lineAt(view.lineBlockAtHeight(y - view.documentTop).from).number);
  const move = (next: MouseEvent) => {
    y = next.clientY;
    reach();
  };
  // Past an edge the lines go on, faster the farther the pointer is.
  let frame = requestAnimationFrame(function step() {
    const box = scroller?.getBoundingClientRect();
    const past = !box ? 0 : y < box.top ? y - box.top : y > box.bottom ? y - box.bottom : 0;
    if (past) {
      scroller!.scrollTop += past / 4;
      reach();
    }
    frame = requestAnimationFrame(step);
  });
  const end = () => {
    scroller = null;
    cancelAnimationFrame(frame);
    window.removeEventListener("mousemove", move);
    window.removeEventListener("mouseup", end);
  };
  window.addEventListener("mousemove", move);
  window.addEventListener("mouseup", end);
  return true;
}

/** What one step in is in this file. */
function unitOf(state: EditorState): string {
  let least = Infinity;
  for (let n = 1; n <= Math.min(state.doc.lines, 400); n += 1) {
    const space = /^(\t| {2,})(?=\S)/.exec(state.doc.line(n).text)?.[0];
    if (space === "\t") return "\t";
    if (space) least = Math.min(least, space.length);
  }
  return least === Infinity ? "    " : " ".repeat(Math.min(least, 8));
}

const tab = {
  key: "Tab",
  run: (view: EditorView) => {
    const { state } = view;
    if (state.selection.ranges.some((it) => !it.empty)) return indentMore(view);
    const unit = state.facet(indentUnit);
    view.dispatch(state.changeByRange((it) => {
      const before = state.doc.lineAt(it.head).text.slice(0, it.head - state.doc.lineAt(it.head).from);
      const insert = unit === "\t" ? unit : " ".repeat(unit.length - (before.length % unit.length));
      return { changes: { from: it.head, insert }, range: EditorSelection.cursor(it.head + insert.length) };
    }), { scrollIntoView: true, userEvent: "input" });
    return true;
  },
  shift: indentLess,
};

const extensions = (edit: Edit, label: string, unit: string): Extension => [
  edit.separator === null ? [] : EditorState.lineSeparator.of(edit.separator),
  history(), drawSelection(), highlightActiveLine(), news, hits, sought, Prec.high(marksFound),
  lineNumbers({ domEventHandlers: { mousedown: (view, line, event) => pickLines(view, line.from, event as MouseEvent) } }),
  gutter({ class: "cm-news", markers: (view) => view.state.field(news) }),
  highlightSpecialChars({
    specialChars: HIDDEN_ONES,
    render: (code) => Object.assign(document.createElement("span"), { className: "cm-hid", textContent: spelled(String.fromCodePoint(code)) }),
  }),
  EditorState.tabSize.of(4), indentUnit.of(unit),
  EditorView.contentAttributes.of({ "aria-label": label }),
  Prec.high(keymap.of([tab, { key: "Mod-s", run: () => (void edit.save(), true) }])), keymap.of([...historyKeymap, ...defaultKeymap]),
  inColors(edit),
  EditorView.domEventHandlers({ blur: () => void edit.save() }),
  EditorView.updateListener.of((it) => edit.hears?.(it)),
];

/** The text of a file, to read, to select from, and to type in. `bar` stands beside what is selected. */
export function Editor({ edit, label, marked, hit, bar, typed, spot, find }: {
  edit: Edit; label: string;
  /** The numbers of lines that are others than before, in the file on the disk, once they are known. */
  marked: ReadonlySet<number> | undefined;
  /** Lines to bring into view once. */
  hit: { lines: [first: number, last: number]; isShown: boolean } | null;
  bar: (from: number, to: number, clear: () => void) => ReactNode;
  /** The owner changed the text. */
  typed: () => void;
  /** Where the view was left. */
  spot: Spot;
  find: FindInFile;
}) {
  const own = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView>(null);
  const [picked, setPicked] = useState<{ from: number; to: number; top: number; bottom: number } | null>(null);
  /** Changes a moment after the text did, for the search. */
  const [version, setVersion] = useState(0);
  useLayoutEffect(() => {
    let state = edit.state;
    if (!state) {
      const bare = EditorState.create({ doc: edit.doc });
      state = EditorState.create({ doc: edit.doc, extensions: extensions(edit, label, unitOf(bare)) });
    }
    const it = new EditorView({ state, parent: own.current! });
    view.current = it;
    edit.state = state;
    edit.dispatch = (spec) => it.dispatch(spec);
    edit.focus = () => it.focus();
    if (edit.wantsFocus) edit.toText();
    let isDown = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let again: ReturnType<typeof setTimeout> | undefined;
    const settle = () => {
      const { main } = it.state.selection;
      if (main.empty) return setPicked(null);
      const { top } = it.documentPadding;
      const last = it.lineBlockAt(Math.max(main.to - 1, main.from));
      setPicked({ from: main.from, to: main.to, top: top + it.lineBlockAt(main.from).top, bottom: top + last.bottom });
    };
    edit.hears = (update) => {
      edit.saw(update.state);
      if (update.docChanged && edit.isUnsaved) typed();
      if (update.docChanged && find.isOpen) {
        clearTimeout(again);
        again = setTimeout(() => setVersion((n) => n + 1), REST);
      }
      if (!update.docChanged && !update.selectionSet) return;
      clearTimeout(timer);
      setPicked(null);
      if (!isDown && !update.state.selection.main.empty) timer = setTimeout(settle, SETTLED);
    };
    const down = () => {
      isDown = true;
    };
    const up = () => {
      if (!isDown) return;
      isDown = false;
      clearTimeout(timer);
      // The editor takes the click first.
      timer = setTimeout(settle);
    };
    it.dom.addEventListener("mousedown", down, true);
    window.addEventListener("mouseup", up);
    settle();
    return () => {
      clearTimeout(timer);
      clearTimeout(again);
      window.removeEventListener("mouseup", up);
      it.dispatch({ effects: newHits.of({ all: [], now: 0 }) });
      edit.state = it.state;
      edit.dispatch = edit.focus = null;
      edit.hears = null;
      it.destroy();
      view.current = null;
      void edit.save();
    };
  }, [edit]);
  // The editor is there by now.
  const box = useSpot(spot);
  const { isOpen } = useStore(find);
  useSought<{ from: number; to: number }>(find, box, version, {
    all: (pattern) => [...view.current!.state.doc.toString().matchAll(pattern)].map((it) => ({ from: it.index, to: it.index + it[0].length })),
    at: (it) => it.from,
    top: () => view.current!.lineBlockAtHeight(Math.max(0, box.current!.scrollTop - ROOM - view.current!.documentPadding.top)).from,
    mark: (all, now) => view.current?.dispatch({ effects: newHits.of({ all, now }) }),
    show: ({ from, to }) => {
      const it = view.current!;
      const outer = box.current!;
      const { top, height } = it.lineBlockAt(from);
      const y = ROOM + it.documentPadding.top + top;
      if (y < outer.scrollTop + ROOM + 8 || y + height > outer.scrollTop + outer.clientHeight - 24) outer.scrollTop = y - outer.clientHeight / 3;
      // Where it is in its line is only known once the line is drawn.
      it.requestMeasure({
        key: "sought",
        read: () => [it.coordsAtPos(from, 1), it.coordsAtPos(to, -1)] as const,
        write: ([a, b]) => {
          const gutters = it.dom.querySelector<HTMLElement>(".cm-gutters")?.offsetWidth ?? 0;
          if (a && b) bringAcross(new DOMRect(a.left, a.top, b.right - a.left, a.bottom - a.top), it.scrollDOM, gutters + 8);
        },
      });
    },
  });
  // Unsaved text has other numbers. The marks go along with what is typed until it is saved and they are read again.
  useEffect(() => {
    if (marked && !edit.isUnsaved) view.current!.dispatch({ effects: newLines.of(marked) });
  }, [edit, marked]);
  useEffect(() => {
    if (!hit || hit.isShown) return;
    hit.isShown = true;
    const it = view.current!;
    it.dispatch({ effects: hitLines.of(hit.lines) });
    const show = () => {
      const { doc } = it.state;
      const from = it.lineBlockAt(doc.line(Math.min(Math.max(hit.lines[0], 1), doc.lines)).from);
      const outer = box.current;
      if (outer) outer.scrollTop = Math.max(0, it.documentPadding.top + from.top - outer.clientHeight / 3);
    };
    show();
    // The lines get their real height a moment later.
    const frame = requestAnimationFrame(show);
    return () => cancelAnimationFrame(frame);
  }, [edit, hit]);
  const clear = () => {
    const it = view.current!;
    it.dispatch({ selection: { anchor: it.state.selection.main.head } });
  };
  return (
    <div ref={box} className={`paper scroll cme ${isOpen ? "fnr" : ""}`} data-sought>
      <div>
        <div ref={own} style={{ display: "contents" }} />
        {picked && <Beside top={picked.top} bottom={picked.bottom}>{bar(picked.from, picked.to, clear)}</Beside>}
      </div>
    </div>
  );
}
