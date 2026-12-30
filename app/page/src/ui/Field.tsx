import { useEffect, useImperativeHandle, useLayoutEffect, useRef, type Ref } from "react";
import type { How, Name } from "../model/names";
import { leftOf, partsOf } from "../model/typed";

const CLASSES = {
  mark: "mk2", strong: "mb", emphasized: "mi", struck: "ms", code: "mc", heading: "mh", quote: "mq", item: "ml",
  command: "cmd2", bang: "bang", shell: "mcode", name: "at", page: "at onpage",
} as const;

export interface FieldHandle {
  focus(): void;
  /** Put `text` in place of all there is, with the caret at `at`, as one step that can be undone. */
  write(text: string, at: number): void;
  /** Put words where the caret is, apart from those around it. */
  insert(words: string): void;
}

/** What is typed, without the break that only gives an empty last line its room. */
function textOf(root: Node): string {
  let text = "";
  for (const it of root.childNodes) {
    if (it.nodeType === Node.TEXT_NODE) text += (it as Text).data;
    else if (it instanceof HTMLBRElement) text += it.dataset.end === undefined ? "\n" : "";
    else text += textOf(it);
  }
  return text;
}

/** A break that a browser puts at the end when the last words are deleted only gives room too. */
function marksEnd(root: HTMLElement) {
  let it: Node | null = root;
  while (it && !(it instanceof HTMLBRElement)) it = it.lastChild;
  if (it) (it as HTMLBRElement).dataset.end = "";
}

/** What can begin or end a style. It is always apart from the letters beside it, because they come closer or go away where a part begins. */
const MARKS = /[*_~`@#]+/g;

/** Draw `text` with its Markdown. Its marks stay, so what is seen is what is sent, and no style moves a letter that is there. */
function draw(root: HTMLElement, text: string, names: Name[], caret?: number) {
  const parts = [...partsOf(text, caret), ...names.map((it) => ({ from: it.from, to: it.to, kind: it.isMark ? "page" : "name", level: undefined }) as const)];
  const marks = [...text.matchAll(MARKS)].flatMap((it) => [it.index, it.index + it[0].length]);
  const cuts = [...new Set([0, text.length, ...parts.flatMap((it) => [it.from, it.to]), ...marks])].sort((a, b) => a - b);
  const nodes: Node[] = [];
  for (let at = 0; at + 1 < cuts.length; at += 1) {
    const [from, to] = [cuts[at]!, cuts[at + 1]!];
    const own = parts.filter((it) => it.from <= from && it.to >= to);
    const said = document.createTextNode(text.slice(from, to));
    if (!own.length) nodes.push(said);
    else {
      const span = document.createElement("span");
      span.className = own.map((it) => (it.level ? `mh h${it.level}` : CLASSES[it.kind])).join(" ");
      span.append(said);
      nodes.push(span);
    }
  }
  if (text.endsWith("\n")) {
    const end = document.createElement("br");
    end.dataset.end = "";
    nodes.push(end);
  }
  root.replaceChildren(...nodes);
}

function selection(root: HTMLElement): [number, number] | null {
  const now = getSelection();
  if (!now?.rangeCount || !root.contains(now.anchorNode)) return null;
  const range = now.getRangeAt(0);
  const before = (node: Node, offset: number) => {
    const up = document.createRange();
    up.selectNodeContents(root);
    up.setEnd(node, offset);
    return textOf(up.cloneContents()).length;
  };
  return [before(range.startContainer, range.startOffset), before(range.endContainer, range.endOffset)];
}

function select(root: HTMLElement, from: number, to: number) {
  const place = (at: number): [Node, number] => {
    const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let left = at;
    for (let it = walk.nextNode() as Text | null; it; it = walk.nextNode() as Text | null) {
      if (left < it.length || (left === it.length && !it.data.endsWith("\n"))) return [it, left];
      left -= it.length;
    }
    const last = root.lastChild;
    return [root, last instanceof HTMLBRElement ? root.childNodes.length - 1 : root.childNodes.length];
  };
  const range = document.createRange();
  range.setStart(...place(from));
  range.setEnd(...place(to));
  const now = getSelection()!;
  now.removeAllRanges();
  now.addRange(range);
}

interface Step {
  text: string;
  at: [number, number];
}

const keyOf = (names: Name[]) => names.map((it) => `${it.from}-${it.to}`).join();

export function Field({ text, hint, list, named, change, moved, press, pasted, handle }: {
  text: string; hint: string; change: (text: string, caret: number, how: How | "undone") => void;
  /** What the text names, to color it. */
  named: (text: string) => Name[];
  /** Whether what is pasted was taken as something else than its words. */
  pasted: (data: DataTransfer) => boolean;
  /** The list that is open for it, by the ID of its element. */
  list?: string | undefined;
  /** The caret went elsewhere, or nowhere when some text is selected. */
  moved: (caret: number) => void;
  /** Whether the key was taken. */
  press: (event: React.KeyboardEvent) => boolean;
  handle: Ref<FieldHandle>;
}) {
  const own = useRef<HTMLDivElement>(null);
  const shown = useRef<string | null>(null);
  const isComposing = useRef(false);
  // Drawing it anew takes away what WebKit could undo, so the steps are kept here.
  const past = useRef<Step[]>([]);
  const next = useRef<Step[]>([]);
  const lastTyped = useRef(0);

  const drawn = useRef("");
  const caret = useRef<[number, number] | null>(null);
  const paint = (now: string) => {
    const names = named(now);
    draw(own.current!, now, names, caret.current?.[1]);
    drawn.current = keyOf(names);
  };

  const last = useRef({ moved, edit: (_: string, __: [number, number]) => {} });
  useImperativeHandle(handle, () => ({
    write(now, at) {
      own.current!.focus();
      lastTyped.current = 0;
      last.current.edit(now, [at, at]);
    },
    insert(words) {
      const was = shown.current ?? "";
      const [from, to] = caret.current ?? [was.length, was.length];
      const before = was.slice(0, from);
      const after = was.slice(to);
      const isApart = /^\s/u.test(after);
      const now = before + (/\S$/u.test(before) ? " " : "") + (isApart ? words.trimEnd() : words);
      const at = now.length + (isApart ? 1 : 0);
      own.current!.focus();
      lastTyped.current = 0;
      last.current.edit(now + after, [at, at]);
      lastTyped.current = 0;
    },
    focus() {
      own.current!.focus();
      const end = shown.current?.length ?? 0;
      if (!selection(own.current!)?.[1]) select(own.current!, end, end);
    },
  }));
  useLayoutEffect(() => {
    if (text === shown.current) return;
    caret.current = null;
    paint(text);
    const isActive = document.activeElement === own.current;
    shown.current = text;
    if (isActive) select(own.current!, text.length, text.length);
  }, [text]);
  // A name gets its color once it is known to be one.
  const names = keyOf(named(text));
  useLayoutEffect(() => {
    if (names === drawn.current || isComposing.current || text !== shown.current) return;
    const at = document.activeElement === own.current ? selection(own.current!) : null;
    paint(text);
    if (at) select(own.current!, ...at);
  }, [names]);
  useEffect(() => {
    past.current = [];
    next.current = [];
    const look = () => {
      if (isComposing.current || document.activeElement !== own.current) return;
      marksEnd(own.current!);
      const at = selection(own.current!);
      // What is typed says so itself, right after this.
      if (at) caret.current = at;
      if (at && textOf(own.current!) === shown.current) last.current.moved(at[0] === at[1] ? at[0] : -1);
    };
    document.addEventListener("selectionchange", look);
    return () => document.removeEventListener("selectionchange", look);
  }, []);

  const show = (now: string, at: [number, number], how: How | "undone") => {
    shown.current = now;
    caret.current = at;
    // It says first what became of the names.
    change(now, at[1], how);
    paint(now);
    select(own.current!, ...at);
  };
  const edit = (now: string, at: [number, number], how: How = "typed") => {
    const root = own.current!;
    const was = shown.current ?? "";
    if (now === was) return;
    // Quick typing is one step.
    if (performance.now() - lastTyped.current > 700 || !past.current.length)
      past.current.push({ text: was, at: [Math.min(at[0], was.length), Math.min(at[0], was.length)] });
    lastTyped.current = performance.now();
    next.current = [];
    show(now, at, how);
    const line = getSelection()?.getRangeAt(0).getBoundingClientRect();
    const box = root.getBoundingClientRect();
    if (line?.height && line.bottom > box.bottom) root.scrollTop += line.bottom - box.bottom + 6;
  };
  last.current = { moved, edit };
  const typed = (how = "") => {
    if (isComposing.current) return;
    marksEnd(own.current!);
    const read = textOf(own.current!);
    const now = how.startsWith("delete") ? leftOf(shown.current ?? "", read) : read;
    const [from, to] = selection(own.current!) ?? [now.length, now.length];
    const at: [number, number] = [Math.min(from, now.length), Math.min(to, now.length)];
    if (now !== shown.current) return edit(now, at);
    // Nothing was said, but the browser can have left a break, which hides the hint.
    paint(now);
    select(own.current!, ...at);
  };
  // WebKit's own way of adding a line leaves a second break and the caret before it.
  const insert = (what: string, how?: How) => {
    const was = shown.current ?? "";
    const [from, to] = selection(own.current!) ?? [was.length, was.length];
    // What is pasted is a step of its own.
    if (how) lastTyped.current = 0;
    edit(was.slice(0, from) + what + was.slice(to), [from + what.length, from + what.length], how);
    if (how) lastTyped.current = 0;
  };
  const go = (from: Step[], to: Step[]) => {
    const step = from.pop();
    if (!step) return;
    to.push({ text: shown.current ?? "", at: selection(own.current!) ?? [0, 0] });
    lastTyped.current = 0;
    show(step.text, step.at, "undone");
  };

  return (
    <div
      ref={own} className="mdin" contentEditable="plaintext-only" suppressContentEditableWarning role="textbox"
      aria-multiline aria-label="Message" {...(list ? { "aria-controls": list, "aria-expanded": true } : {})} aria-placeholder={hint} data-ph={hint} spellCheck={false}
      style={{ userSelect: "text", WebkitUserSelect: "text" }}
      onInput={(event) => typed((event.nativeEvent as InputEvent).inputType)}
      onCompositionStart={() => { isComposing.current = true; }}
      onCompositionEnd={() => { isComposing.current = false; typed(); }}
      onKeyDown={(event) => {
        // The key that ends a composition is not one for the app.
        if (event.nativeEvent.isComposing || event.keyCode === 229) return;
        if (event.metaKey && event.key.toLowerCase() === "z") {
          event.preventDefault();
          if (event.shiftKey) go(next.current, past.current);
          else go(past.current, next.current);
        } else if (press(event)) event.preventDefault();
        else if (event.key === "Enter") {
          event.preventDefault();
          insert("\n");
        }
      }}
      onPaste={(event) => {
        event.preventDefault();
        if (!pasted(event.clipboardData)) insert(event.clipboardData.getData("text/plain").replace(/\r\n?/g, "\n"), "pasted");
      }}
    />
  );
}
