import { useEffect, useImperativeHandle, useLayoutEffect, useRef, type Ref } from "react";
import type { Mention, Said } from "../model/mention";
import type { How } from "../model/names";
import { apartFrom, leftOf, partsOf } from "../model/typed";
import { mentionNode, tips } from "./Mention";
import { isCommand } from "../model/system";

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
  /**
   * Whether the caret is on the first line, or with `by` 1 on the last. `isLoose` counts a line that is wrapped as one.
   */
  isOnEdge(by: -1 | 1, isLoose: boolean): boolean;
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
function draw(root: HTMLElement, text: string, names: Said[], caret?: number): Map<Element, Said> {
  const mentions = new Map<Element, Said>();
  const parts = [...partsOf(text, caret), ...names.map((it) => ({ from: it.from, to: it.to, kind: it.isMark ? "page" : "name", level: undefined }) as const)];
  const marks = [...text.matchAll(MARKS)].flatMap((it) => [it.index, it.index + it[0].length]);
  const cuts = [...new Set([0, text.length, ...parts.flatMap((it) => [it.from, it.to]), ...marks])]
    .filter((at) => !names.some((it) => it.mention && it.from < at && it.to > at)).sort((a, b) => a - b);
  const nodes: Node[] = [];
  for (let at = 0; at + 1 < cuts.length; at += 1) {
    const [from, to] = [cuts[at]!, cuts[at + 1]!];
    const own = parts.filter((it) => it.from <= from && it.to >= to);
    const said = document.createTextNode(text.slice(from, to));
    const name = names.find((it) => it.mention && it.from === from);
    if (name) {
      const it = mentionNode(text.slice(from, to), name, name.mention!);
      it.classList.add(...own.flatMap((one) => (one.kind === "name" ? [] : one.level ? ["mh", `h${one.level}`] : [CLASSES[one.kind]])));
      mentions.set(it, name);
      nodes.push(it);
    } else if (!own.length) nodes.push(said);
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
  // What is there already stays, so that no letter that was typed is drawn a second time.
  const old = [...root.childNodes];
  const isSame = (was: Node | undefined, now: Node) => {
    if (!was?.isEqualNode(now)) return false;
    const said = mentions.get(now as Element);
    if (said) {
      mentions.delete(now as Element);
      mentions.set(was as Element, said);
    }
    return true;
  };
  let from = 0;
  while (from < Math.min(old.length, nodes.length) && isSame(old[from], nodes[from]!)) from += 1;
  let to = 0;
  while (to < Math.min(old.length, nodes.length) - from && isSame(old.at(-1 - to), nodes.at(-1 - to)!)) to += 1;
  for (const it of old.slice(from, old.length - to)) it.remove();
  const after = to ? old.at(-to)! : null;
  for (const it of nodes.slice(from, nodes.length - to)) root.insertBefore(it, after);
  return mentions;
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
  // The caret that the browser put there itself stays, unless it is behind a break, which only looks like the next line.
  const { anchorNode: own, anchorOffset } = getSelection()!;
  const is = own instanceof Text && !own.data.slice(0, anchorOffset).endsWith("\n") ? selection(root) : null;
  if (from === to && is?.[0] === from && is[1] === to) return;
  const place = (at: number): [Node, number] => {
    let left = at;
    for (const [n, it] of root.childNodes.entries()) {
      if (it instanceof HTMLBRElement) continue;
      const { length, data } = it instanceof Text ? it : { data: it.textContent!, length: it.textContent!.length };
      if (left < length || (left === length && !data.endsWith("\n"))) {
        // A mention has no place for the caret in it.
        if (it instanceof HTMLElement && it.isContentEditable === false) return [root, left ? n + 1 : n];
        return [it instanceof Text ? it : it.firstChild!, left];
      }
      left -= length;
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

const keyOf = (names: Said[]) => names.map((it) => `${it.from}-${it.to}${it.mention?.tip ?? ""}`).join();

export function Field({ text, hint, list, named, open, change, moved, press, pasted, handle }: {
  text: string; hint: string; change: (text: string, caret: number, how: How | "undone") => void;
  /** What the text names, to draw it. */
  named: (text: string) => Said[];
  open: (it: Mention) => void;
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
  const mentions = useRef(new Map<Element, Said>());
  /** The mentions of `now` that are drawn as one. What is typed at the end of a line is still its words, unless it was a mention before. */
  const settled = (now: string): Said[] => {
    const at = caret.current && caret.current[0] === caret.current[1] ? caret.current[0] : -1;
    const before = [...mentions.current].map(([node]) => node.textContent);
    return named(now).map((it) => {
      const isTyped = at >= it.to && at <= (it.end ?? it.to) && /^(\n|$)/.test(now.slice(it.end ?? it.to)) && !before.includes(now.slice(it.from, it.to));
      return isTyped ? { ...it, mention: undefined } : it;
    });
  };
  const paint = (now: string) => {
    const names = settled(now);
    tips.hide();
    mentions.current = draw(own.current!, now, names, caret.current?.[1]);
    drawn.current = keyOf(names);
  };
  /** The mention that ends, or begins, at `at`. */
  const beside = (at: number, side: "from" | "to") => [...mentions.current.values()].find((it) => it[side] === at);
  const mentionAt = (target: EventTarget) => {
    const node = target instanceof Element ? target.closest(".fm") : null;
    const said = node && mentions.current.get(node);
    return said ? { node, mention: said.mention! } : null;
  };

  const isOther = (now: string) => keyOf(settled(now)) !== drawn.current;
  const last = useRef({ moved, paint, beside, isOther, edit: (_: string, __: [number, number]) => {} });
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
    isOnEdge(by, isLoose) {
      const root = own.current!;
      const now = shown.current ?? "";
      const at = selection(root);
      if (!at || at[0] !== at[1]) return false;
      const isUp = by < 0;
      if ((isUp ? now.slice(0, at[0]) : now.slice(at[0])).includes("\n")) return false;
      if (isLoose && at[0] === now.length) return true;
      const caret = getSelection()!.getRangeAt(0);
      const rest = document.createRange();
      rest.selectNodeContents(root);
      if (isUp) rest.setEnd(caret.startContainer, caret.startOffset);
      else rest.setStart(caret.endContainer, caret.endOffset);
      const lines = [...rest.getClientRects()].filter((it) => it.height);
      return !lines.length || Math.max(...lines.map((it) => it.bottom)) - Math.min(...lines.map((it) => it.top)) < 1.5 * lines[0]!.height;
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
    if (!isActive) return;
    select(own.current!, text.length, text.length);
    own.current!.scrollTop = own.current!.scrollHeight;
  }, [text]);
  // A name gets its color once it is known to be one.
  const names = keyOf(settled(text));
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
      if (!at || textOf(own.current!) !== shown.current) return;
      const isOne = at[0] === at[1];
      if (isOne && last.current.isOther(shown.current)) {
        last.current.paint(shown.current);
        select(own.current!, ...at);
      }
      last.current.moved(isOne && !last.current.beside(at[0], "to") ? at[0] : -1);
    };
    document.addEventListener("selectionchange", look);
    return () => document.removeEventListener("selectionchange", look);
  }, []);

  const show = (now: string, at: [number, number], how: How | "undone") => {
    shown.current = now;
    caret.current = at;
    // It says first what became of the names. No list opens for one that is there already.
    const isBehind = [...mentions.current.keys()].some((it) => now.slice(0, at[1]).endsWith(it.textContent!) && /^(\s|$)/.test(now.slice(at[1])));
    change(now, isBehind ? -1 : at[1], how);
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
  last.current = { moved, paint, beside, isOther, edit };
  const typed = (how = "") => {
    if (isComposing.current) return;
    marksEnd(own.current!);
    const read = textOf(own.current!);
    const now = how.startsWith("delete") ? leftOf(shown.current ?? "", read) : read;
    const [from, to] = selection(own.current!) ?? [now.length, now.length];
    const at: [number, number] = [Math.min(from, now.length), Math.min(to, now.length)];
    const was = shown.current ?? "";
    if (now !== was) {
      const from = at[0] - (now.length - was.length);
      const words = now.slice(from, at[0]);
      const isOne = at[0] === at[1] && words && was.slice(0, from) + words + was.slice(from) === now;
      return isOne ? put(from, from, words) : edit(now, at);
    }
    // Nothing was said, but the browser can have left a break, which hides the hint.
    paint(now);
    select(own.current!, ...at);
  };
  /** Put `words` there, apart from the mentions beside them. */
  const put = (from: number, to: number, words: string, how?: How) => {
    const was = shown.current ?? "";
    const [before, after] = apartFrom(words, !!beside(from, "to"), !!beside(to, "from"));
    const at = from + before.length + words.length;
    edit(was.slice(0, from) + before + words + after + was.slice(to), [at, at], how);
  };
  // WebKit's own way of adding a line leaves a second break and the caret before it.
  const insert = (what: string, how?: How) => {
    const was = shown.current ?? "";
    const [from, to] = selection(own.current!) ?? [was.length, was.length];
    // What is pasted is a step of its own.
    if (how) lastTyped.current = 0;
    put(from, to, what, how);
    if (how) lastTyped.current = 0;
  };
  /** Take the whole mention before or after the caret. */
  const removes = (isBefore: boolean): boolean => {
    const at = selection(own.current!);
    const it = at && at[0] === at[1] ? beside(at[0], isBefore ? "to" : "from") : undefined;
    if (!it) return false;
    const was = shown.current ?? "";
    lastTyped.current = 0;
    edit(was.slice(0, it.from) + was.slice(it.to), [it.from, it.from]);
    return true;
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
      // macOS would show how a word could go on, and take it away again, in the text itself.
      {...{ writingsuggestions: "false" }}
      style={{ userSelect: "text", WebkitUserSelect: "text" }}
      onInput={(event) => typed((event.nativeEvent as InputEvent).inputType)}
      onCompositionStart={() => { isComposing.current = true; }}
      onCompositionEnd={() => { isComposing.current = false; typed(); }}
      onKeyDown={(event) => {
        // The key that ends a composition is not one for the app.
        if (event.nativeEvent.isComposing || event.keyCode === 229) return;
        if (isCommand(event) && event.key.toLowerCase() === "z") {
          event.preventDefault();
          if (event.shiftKey) go(next.current, past.current);
          else go(past.current, next.current);
        } else if (press(event)) event.preventDefault();
        else if ((event.key === "Backspace" || event.key === "Delete") && !isCommand(event) && removes(event.key === "Backspace")) event.preventDefault();
        else if (event.key === "Enter") {
          event.preventDefault();
          insert("\n");
        }
      }}
      // The caret stays where it is, and goes nowhere into a mention.
      onMouseDown={(event) => mentionAt(event.target) && event.preventDefault()}
      onMouseOver={(event) => {
        const it = mentionAt(event.target);
        if (it) tips.show(it.node, it.mention.tip);
        else tips.hide();
      }}
      onMouseLeave={() => tips.hide()}
      onClick={(event) => {
        const it = mentionAt(event.target);
        if (!it) return;
        tips.hide();
        open(it.mention);
      }}
      onPaste={(event) => {
        event.preventDefault();
        if (!pasted(event.clipboardData)) insert(event.clipboardData.getData("text/plain").replace(/\r\n?/g, "\n"), "pasted");
      }}
    />
  );
}
