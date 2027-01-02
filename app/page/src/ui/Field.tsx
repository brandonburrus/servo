import { history, historyField, historyKeymap, isolateHistory, redo, standardKeymap, undo } from "@codemirror/commands";
import { Annotation, type ChangeSpec, EditorSelection, EditorState, type Extension, Prec } from "@codemirror/state";
import { type Command, EditorView, ViewPlugin, drawSelection, keymap } from "@codemirror/view";
import { useEffect, useImperativeHandle, useLayoutEffect, useRef, type Ref } from "react";
import type { Mention, Said } from "../model/mention";
import type { How } from "../model/names";
import { isCommand } from "../model/system";
import { type Typed, apartFrom, nextLine } from "../model/typed";
import { tips as cards } from "./LinkCard";
import { tips } from "./Mention";
import { markdown, mentions, renamed } from "./markdown";
import * as Spoken from "./spoken";
import { type Format, type PageState, pageExtensions } from "./page-format";

/** What a field holds beside its text: the steps that can be undone, and the caret. */
export type KeptField = { readonly state: unknown };
const KEPT = { history: historyField };

export interface FieldHandle {
  kept(): KeptField;
  /** Go on with what another field of the same draft has. */
  takesOver(it: KeptField): void;
  format(it: Format): void;
  focus(): void;
  /** Put `text` in place of all there is, with the caret at `at`, as one step that can be undone. */
  write(text: string, at: number): void;
  /** Put words where the caret is, apart from those around it. */
  insert(words: string): void;
  /** What is said is written from the caret on, in `text`, which can be newer than what was drawn. */
  beginsSpeech(text: string): void;
  /** Write what settled, and show the words that can still change. It answers whether there is still a place for them. */
  says(settled: string, pending: string): boolean;
  /** Nothing more is said, and the words stay or go. */
  endsSpeech(keeps: boolean): void;
  /** Somebody else gets the next words, and the text stays as it is. */
  leavesSpeech(): void;
  /** Where the next words go, while somebody speaks. */
  spokenTo(): number | null;
  /**
   * Whether the caret is on the first line, or with `by` 1 on the last. `isLoose` counts a line that is wrapped as one.
   */
  isOnEdge(by: -1 | 1, isLoose: boolean): boolean;
}

/** How a change came to be, when it was not typed. What the app put there itself is not told to it. */
const how = Annotation.define<How | "undone" | "told">();
/** The caret is put where it is, whatever begins its line. */
const exact = Annotation.define<true>();

const STYLES = { strong: "**", emphasized: "*", code: "`", struck: "~~", underlined: "<u>" } as const;
const closeOf = (mark: string) => (mark === "<u>" ? "</u>" : mark);

interface FieldProps {
  text: string; hint: string; change: (text: string, caret: number, how: How | "undone") => void;
  /** What the text names, to draw it. */
  named: (text: string) => Said[];
  /** Show more of `mention` than its tip, when there is more. */
  shows?: (it: Element, mention: Mention) => boolean;
  open: (it: Mention) => void;
  /** Whether what is pasted was taken as something else than its words. */
  pasted: (data: DataTransfer) => boolean;
  /** The list that is open for it, by the ID of its element. */
  list?: string | undefined;
  /** The caret went elsewhere, or nowhere when some text is selected. */
  moved: (caret: number) => void;
  /** Whether the key was taken. */
  press: (event: KeyboardEvent) => boolean;
  handle: Ref<FieldHandle>;
  /** The field that this one goes on from, when it opens. */
  before?: KeptField | null;
  page?: { told: (it: PageState) => void; isPlain: boolean };
}

/** The message field: Markdown that looks like what it will be while it is typed. Its text is what is sent. */
export function Field({ handle, ...props }: FieldProps) {
  const own = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView>(null);
  const plug = useRef<Styled>(null);
  const extended = useRef<Extension>([]);
  const now = useRef(props);
  now.current = props;
  const { text, hint, list, named } = props;

  useLayoutEffect(() => {
    const styled = markdown((text) => now.current.named(text));
    plug.current = styled;
    const all = [styled, now.current.page ? pageExtensions(styled, (it) => now.current.page?.told(it)) : [], extensions(styled, now)];
    extended.current = all;
    const { before, text } = now.current;
    const it = new EditorView({ parent: own.current!, state: before ? EditorState.fromJSON(before.state, { extensions: all }, KEPT) : EditorState.create({ doc: text, selection: { anchor: text.length }, extensions: all }) });
    view.current = it;
    return () => {
      view.current = null;
      tips.hide();
      cards.hide();
      it.destroy();
    };
  }, []);
  const takes = (text: string) => {
    const it = view.current!;
    if (text === it.state.doc.toString()) return;
    it.dispatch({
      changes: { from: 0, to: it.state.doc.length, insert: text }, selection: { anchor: text.length }, scrollIntoView: true, effects: Spoken.moves(it.state, text),
      annotations: [how.of("told"), exact.of(true), isolateHistory.of("full")],
    });
  };
  useLayoutEffect(() => takes(text), [text]);
  // A name gets its color once it is known to be one.
  const names = named(text).map((it) => `${it.from}-${it.to}${it.mention?.tip ?? ""}${it.mention?.name ?? ""}`).join();
  useLayoutEffect(() => view.current!.dispatch({ effects: renamed.of(null) }), [names]);
  const isPlain = !!props.page?.isPlain;
  useLayoutEffect(() => {
    view.current!.plugin(plug.current!)!.isPlain = isPlain;
    view.current!.dispatch({ effects: renamed.of(null) });
  }, [isPlain]);
  useLayoutEffect(() => {
    const it = view.current!.contentDOM;
    it.dataset.ph = it.ariaPlaceholder = hint;
  }, [hint]);
  useLayoutEffect(() => {
    const it = view.current!.contentDOM;
    if (list) it.setAttribute("aria-controls", list);
    else it.removeAttribute("aria-controls");
    it.ariaExpanded = list ? "true" : null;
  }, [list]);
  useEffect(() => () => { tips.hide(); cards.hide(); }, []);

  useImperativeHandle(handle, () => ({
    kept: () => ({ state: view.current!.state.toJSON(KEPT) }),
    takesOver: (it) => view.current!.setState(EditorState.fromJSON(it.state, { extensions: extended.current }, KEPT)),
    write(text, at) {
      const it = view.current!;
      it.focus();
      it.dispatch({ changes: { from: 0, to: it.state.doc.length, insert: text }, selection: { anchor: at }, scrollIntoView: true, effects: Spoken.isOver, annotations: isolateHistory.of("before") });
    },
    insert(words) {
      const it = view.current!;
      const { doc, selection: { main: { from, to } } } = it.state;
      const isApart = /^\s/u.test(doc.sliceString(to, to + 1));
      const insert = (/\S$/u.test(doc.sliceString(Math.max(0, from - 1), from)) ? " " : "") + (isApart ? words.trimEnd() : words);
      it.focus();
      it.dispatch({ changes: { from, to, insert }, selection: { anchor: from + insert.length + (isApart ? 1 : 0) }, scrollIntoView: true, annotations: isolateHistory.of("full") });
    },
    beginsSpeech(text) {
      takes(text);
      const it = view.current!;
      it.dispatch({ ...Spoken.begins(it.state), annotations: exact.of(true) });
    },
    says(settled, pending) {
      const it = view.current!;
      if (!it.state.field(Spoken.spoken)) return false;
      // Like pasted words, they name no file. Each sentence can be taken back by itself.
      it.dispatch({ ...Spoken.says(it.state, settled, pending), annotations: [how.of("pasted"), exact.of(true), isolateHistory.of("full")] });
      return true;
    },
    endsSpeech(keeps) {
      const it = view.current;
      if (it?.state.field(Spoken.spoken)) it.dispatch({ ...Spoken.ends(it.state, keeps), annotations: [how.of("pasted"), exact.of(true), isolateHistory.of("full")] });
    },
    leavesSpeech: () => view.current?.dispatch({ effects: Spoken.isOver }),
    spokenTo: () => view.current?.state.field(Spoken.spoken)?.to ?? null,
    isOnEdge(by, isLoose) {
      const it = view.current!;
      const { doc, selection: { main } } = it.state;
      if (!main.empty) return false;
      const line = doc.lineAt(main.head);
      if (line.number !== (by < 0 ? 1 : doc.lines)) return false;
      if (isLoose && main.head === doc.length) return true;
      const [at, edge] = [it.coordsAtPos(main.head), it.coordsAtPos(by < 0 ? 0 : doc.length)];
      return !at || !edge || Math.abs(at.bottom - edge.bottom) < 0.5 * it.defaultLineHeight;
    },
    focus: () => view.current!.focus(),
    format: (it) => view.current!.contentDOM.dispatchEvent(new CustomEvent("format", { detail: it })),
  }));
  return <div ref={own} className="mdbox" />;
}

type Styled = ReturnType<typeof markdown>;

function extensions(styled: Styled, now: { readonly current: Omit<FieldProps, "handle"> }): Extension {
  const begins = (view: EditorView, at: number) => view.plugin(styled)!.begins.find((it) => it.from <= at && it.to >= at);
  const partAt = (view: EditorView, kind: Typed["kind"], at: number) => view.plugin(styled)!.parts.find((it) => it.kind === kind && it.from <= at && it.to >= at);
  const mentionAt = (target: EventTarget | null) => {
    const node = target instanceof Element ? target.closest(".fm,.stk") : null;
    const said = node && mentions.get(node);
    return said ? { node, mention: said.mention! } : null;
  };

  /** Put `words` in place of what is selected, apart from the mentions beside them. */
  const put = (view: EditorView, from: number, to: number, words: string, as?: How) => {
    const plugin = view.plugin(styled)!;
    const [before, after] = apartFrom(words, !!plugin.beside(from, "to"), !!plugin.beside(to, "from"));
    view.dispatch({
      changes: { from, to, insert: before + words + after }, selection: { anchor: from + before.length + words.length }, scrollIntoView: true, userEvent: "input.type",
      annotations: as ? [how.of(as), isolateHistory.of("full")] : [],
    });
  };

  const newLine: Command = (view) => {
    const { doc, selection: { main } } = view.state;
    const next = main.empty ? nextLine(doc.toString(), main.head) : null;
    if (next) view.dispatch({ changes: { from: next.from, to: main.head, insert: next.insert }, selection: { anchor: next.from + next.insert.length }, scrollIntoView: true, userEvent: "input" });
    else {
      const it = main.empty ? begins(view, main.head) : undefined;
      // Before a title, the new line goes over it.
      if (it?.kind === "heading" && main.head === it.to && doc.lineAt(it.to).to > it.to) view.dispatch({ changes: { from: it.from, insert: "\n" }, userEvent: "input" });
      else put(view, main.from, main.to, "\n");
    }
    return true;
  };

  /** At the start of an item, a title, or a quote, `⌫` makes it plain text, or brings an item one step out. */
  const plains: Command = (view) => {
    const { doc, selection: { main } } = view.state;
    const it = main.empty ? begins(view, main.head) : undefined;
    if (!it || it.to !== main.head) return false;
    const spaces = /^ */.exec(doc.sliceString(it.from, it.to))![0].length;
    view.dispatch({ changes: { from: it.from, to: spaces > 1 ? it.from + 2 : it.to }, annotations: exact.of(true), userEvent: "delete.backward" });
    return true;
  };
  /** What begins the next line goes along when the two become one. */
  const joins: Command = (view) => {
    const { doc, selection: { main } } = view.state;
    const next = main.empty && main.head < doc.length && main.head === doc.lineAt(main.head).to ? begins(view, main.head + 1) : undefined;
    if (!next || next.from !== main.head + 1) return false;
    view.dispatch({ changes: { from: main.head, to: next.to }, userEvent: "delete.forward" });
    return true;
  };

  const steps = (by: -1 | 1): Command => (view) => {
    const { doc, selection: { main } } = view.state;
    const code = partAt(view, "block", main.head);
    if (code && by > 0 && main.empty) {
      view.dispatch(view.state.replaceSelection("  "), { scrollIntoView: true, userEvent: "input" });
      return true;
    }
    const [first, last] = [doc.lineAt(main.from).number, doc.lineAt(main.to).number];
    const all = view.plugin(styled)!.begins.filter((it) => {
      const { number } = doc.lineAt(it.from);
      return number >= first && number <= last && (it.kind === "item" || it.kind === "task");
    });
    if (!all.length) return false;
    const changes = all.flatMap(({ from }): ChangeSpec[] => {
      if (by > 0) return [{ from, insert: "  " }];
      const spaces = Math.min(2, /^ */.exec(doc.lineAt(from).text)![0].length);
      return spaces ? [{ from, to: from + spaces }] : [];
    });
    view.dispatch({ changes, annotations: exact.of(true), userEvent: "input.indent" });
    return true;
  };

  /** What can have a style in the selection: its words in each line, without what begins the line. */
  const stretches = (view: EditorView) => {
    const { doc, selection: { main } } = view.state;
    const { parts } = view.plugin(styled)!;
    const all: { from: number; to: number }[] = [];
    for (let at = main.from; at <= main.to;) {
      const line = doc.lineAt(at);
      const begin = begins(view, line.from);
      const from = Math.max(main.from, begin?.from === line.from ? begin.to : line.from);
      const to = Math.max(from, Math.min(main.to, line.to));
      const said = doc.sliceString(from, to);
      const isPlain = parts.some((it) => (it.kind === "fence" || it.kind === "block" || it.kind === "rule") && it.from === line.from);
      if (!isPlain && said.trim()) all.push({ from: from + said.length - said.trimStart().length, to: to - said.length + said.trimEnd().length });
      at = line.to + 1;
    }
    return all;
  };
  const surrounds = (view: EditorView, all: { from: number; to: number }[], mark: string) => {
    const { main } = view.state.selection;
    const changes = view.state.changes(all.flatMap(({ from, to }) => [{ from, insert: mark }, { from: to, insert: closeOf(mark) }]));
    view.dispatch({ changes, selection: EditorSelection.range(changes.mapPos(main.from, 1), changes.mapPos(main.to, -1)), userEvent: "input" });
  };

  /** Style what is selected, or take the style away. */
  const styles = (kind: keyof typeof STYLES): Command => (view) => {
    const { doc, selection: { main: { empty, head } } } = view.state;
    const mark = STYLES[kind];
    const size = mark.length;
    const { parts } = view.plugin(styled)!;
    const inside = ({ from, to }: { from: number; to: number }) => parts.find((it) => it.kind === kind && it.from <= from && it.to >= to);
    const all = empty ? [{ from: head, to: head }] : stretches(view);
    if (!all.length) return true;
    const own = new Set(all.map(inside));
    const [open] = own;
    const last = empty && open && parts.find((it) => it.kind === "mark" && it.from === head && it.to === open.to);
    if (empty && open?.isOpen) {
      const closes = doc.sliceString(open.from, parts[parts.indexOf(open) + 1]!.to);
      view.dispatch({ changes: { from: head, insert: closes }, selection: { anchor: head + closes.length }, userEvent: "input" });
    } else if (last) view.dispatch({ selection: { anchor: last.to }, userEvent: "select" });
    else if (!own.has(undefined)) {
      // How long its marks are, the text says: two backticks can stand around code.
      const ends = [...own].flatMap((it) => parts.filter((one) => one.kind === "mark" && one.near?.[0] === it!.from && one.near[1] === it!.to));
      const changes = ends.map(({ from, to }) => (to - from > size && kind !== "code" && kind !== "underlined" ? { from, to: from + size } : { from, to }));
      view.dispatch({ changes, userEvent: "input" });
    } else if (empty && doc.sliceString(head - size, head) === mark && doc.sliceString(head, head + closeOf(mark).length) === closeOf(mark))
      view.dispatch({ changes: { from: head - size, to: head + closeOf(mark).length }, userEvent: "input" });
    else if (empty) view.dispatch({ changes: { from: head, insert: mark + closeOf(mark) }, selection: { anchor: head + size }, userEvent: "input" });
    else surrounds(view, all.filter((it) => !inside(it)), mark);
    return true;
  };

  /** From the start of an item or a title, the caret goes to the end of the line before. What begins the line is no place for it. */
  const back: Command = (view) => {
    const { main } = view.state.selection;
    const it = main.empty ? begins(view, main.head) : undefined;
    if (!it || it.to !== main.head || !it.from) return false;
    view.dispatch({ selection: { anchor: it.from - 1 }, scrollIntoView: true, userEvent: "select" });
    return true;
  };

  let over: Element | null = null;
  /** The mentions beside what an input method puts together. */
  let besides: { at: number; isBehind: boolean; isBefore: boolean } | null = null;
  let here: EditorView | null = null;
  const tells = (view: EditorView, as: How | "undone") => {
    const { doc, selection: { main } } = view.state;
    const plugin = view.plugin(styled);
    // No list opens for a name that is there already.
    now.current.change(doc.toString(), main.empty && plugin?.beside(main.head, "to") ? -1 : main.head, as);
  };

  return [
    ViewPlugin.define((view) => (here = view, {})), history({ newGroupDelay: 700 }), drawSelection(), EditorView.lineWrapping, Spoken.spoken,
    EditorView.contentAttributes.of((view) => ({
      class: "mdin mkd", "aria-label": "Message", "aria-multiline": "true",
      // Not in code and names, as `markdown` marks them.
      spellcheck: "true",
      // macOS would show how a word could go on, and take it away again, in the text itself.
      writingsuggestions: "false", ...(view.state.doc.length || view.state.field(Spoken.spoken)?.pending ? {} : { "data-none": "" }),
    })),
    // No caret stands before what begins a line, since it looks as if it were behind it.
    EditorState.transactionFilter.of((it) => {
      if (!it.selection || it.docChanged || it.annotation(exact) || !it.newSelection.main.empty) return it;
      const { head } = it.newSelection.main;
      const begin = here?.plugin(styled)?.begins.find((one) => one.from <= head && one.to > head);
      if (!begin) return it;
      return [it, { selection: { anchor: begin.to }, sequential: true }];
    }),
    EditorView.domEventHandlers({
      format(event: Event, view: EditorView) {
        const it = (event as CustomEvent<Format>).detail;
        if (it in STYLES) styles(it as keyof typeof STYLES)(view);
        view.focus();
        return it in STYLES;
      },
    } as never),
    Prec.highest(EditorView.domEventHandlers({
      keydown(event, view) {
        // The key that ends a composition is not one for the app.
        if (event.isComposing || event.keyCode === 229) return false;
        if (isCommand(event) && event.key.toLowerCase() === "z") {
          (event.shiftKey ? redo : undo)(view);
          return true;
        }
        return now.current.press(event);
      },
      paste(event, view) {
        const data = event.clipboardData;
        if (!data) return false;
        event.preventDefault();
        if (now.current.pasted(data)) return true;
        const words = data.getData("text/plain").replace(/\r\n?/g, "\n");
        const { main } = view.state.selection;
        const said = view.state.sliceDoc(main.from, main.to);
        // An address on words makes them a link.
        const isLink = said && /^https?:\/\/[^\s()]+$/.test(words.trim()) && !/[\n[\]]|^https?:/.test(said);
        put(view, main.from, main.to, isLink ? `[${said}](${words.trim()})` : words, "pasted");
        return true;
      },
      mousedown(event, view) {
        // The caret stays where it is, and goes nowhere into a mention.
        if (mentionAt(event.target)) {
          event.preventDefault();
          return true;
        }
        const box = (event.target as Element).closest(".mbxb");
        if (box) {
          event.preventDefault();
          const from = view.posAtDOM(box.closest(".mfd")!);
          const line = view.state.doc.lineAt(from);
          const at = line.from + line.text.indexOf("[") + 1;
          const isDone = view.state.sliceDoc(at, at + 1) !== " ";
          view.dispatch({ changes: { from: at, to: at + 1, insert: isDone ? " " : "x" }, userEvent: "input", annotations: exact.of(true) });
          return true;
        }
        view.plugin(styled)!.down();
        return false;
      },
      mouseover(event) {
        const it = mentionAt(event.target);
        if (it?.node === over) return;
        over = it?.node ?? null;
        cards.leave();
        if (!it) tips.hide();
        else if (!now.current.shows?.(it.node, it.mention)) tips.show(it.node, it.mention.tip);
      },
      mouseleave() {
        over = null;
        cards.leave();
        tips.hide();
      },
      click(event) {
        const it = mentionAt(event.target);
        if (!it) return false;
        tips.hide();
        cards.hide();
        now.current.open(it.mention);
        return true;
      },
      // CodeMirror would put the text of a file there, and without a selection take the whole line.
      drop: (event) => !!event.dataTransfer?.files.length,
      copy: (_, view) => view.state.selection.main.empty,
      cut: (_, view) => view.state.selection.main.empty,
      compositionstart(_, view) {
        const { from, to } = view.state.selection.main;
        const plugin = view.plugin(styled)!;
        besides = { at: from, isBehind: !!plugin.beside(from, "to"), isBefore: !!plugin.beside(to, "from") };
      },
      compositionend: (_, view) => void setTimeout(() => {
        if (!view.dom.isConnected) return;
        const { head } = view.state.selection.main;
        const was = besides;
        besides = null;
        const [before, after] = was && head > was.at ? apartFrom(view.state.sliceDoc(was.at, head), was.isBehind, was.isBefore) : ["", ""];
        if (before || after) view.dispatch({ changes: [{ from: was!.at, insert: before }, { from: head, insert: after }], selection: { anchor: head + before.length }, userEvent: "input.type" });
        else tells(view, "typed");
      }),
    })),
    EditorView.inputHandler.of((view, from, to, words) => {
      if (view.composing) return false;
      const plugin = view.plugin(styled)!;
      if (from !== to && /^[*_`]$/.test(words) && !view.state.sliceDoc(from, to).includes("\n")) {
        surrounds(view, stretches(view), words);
        return true;
      }
      if (!plugin.beside(from, "to") && !plugin.beside(to, "from")) return false;
      put(view, from, to, words);
      return true;
    }),
    keymap.of([
      { key: "Enter", run: newLine, shift: newLine }, { key: "Alt-Enter", run: newLine },
      { key: "ArrowLeft", run: back }, { key: "Mod-ArrowLeft", mac: "Alt-ArrowLeft", run: back },
      { key: "Backspace", run: plains }, { key: "Delete", run: joins },
      { key: "Tab", run: steps(1), shift: steps(-1) },
      { key: "Mod-b", run: styles("strong") }, { key: "Mod-i", run: styles("emphasized") }, { key: "Mod-u", run: styles("underlined") }, { key: "Mod-e", run: styles("code") }, { key: "Mod-Shift-x", run: styles("struck") },
      ...historyKeymap, ...standardKeymap,
    ]),
    EditorView.updateListener.of((it) => {
      const as = it.transactions.find((one) => one.docChanged)?.annotation(how);
      if (it.docChanged) {
        tips.hide();
        cards.hide();
      }
      if (as === "told") return;
      const isUndone = it.transactions.some((one) => one.isUserEvent("undo") || one.isUserEvent("redo"));
      if (it.docChanged) {
        if (!it.view.composing) tells(it.view, isUndone ? "undone" : (as ?? "typed"));
      } else if (it.selectionSet && it.view.hasFocus) {
        const { main } = it.state.selection;
        now.current.moved(main.empty && !it.view.plugin(styled)?.beside(main.head, "to") ? main.head : -1);
      }
    }),
  ];
}
