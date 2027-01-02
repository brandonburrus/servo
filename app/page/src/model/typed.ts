/** The Markdown in a message while it is typed. It is sent as it is. */
export interface Typed {
  from: number;
  to: number;
  kind:
    | "underlined" | "mark" | "strong" | "emphasized" | "struck" | "code" | "link" | "heading" | "quote" | "item" | "task" | "rule" | "fence" | "block"
    | "command" | "bang" | "shell";
  /** Of a heading, 1 to 6, and how far in an item is, from 0 on. */
  level?: number;
  /** Of a mark: it is seen while the caret is from here to there, and otherwise only what it does. */
  near?: [from: number, to: number];
  /** Its last mark is not typed yet. */
  isOpen?: boolean;
  /** Of a task. */
  isDone?: boolean;
  /** Of the line that begins code: what the code is written in. That line is followed by the code's own. */
  language?: string;
  /** Of a line of code, or of its fence: whether it is the first or the last of them. */
  edge?: "first" | "last" | "both" | undefined;
}

/** A longer text stays plain, because every key reads it again. */
const MOST = 20_000;
/** In a longer line, words have no style. */
const LONG = 4_000;

const W = "[\\p{L}\\p{N}_]";
/** The name of a command at the start of a message. The path of a file has another slash or a dot. */
export const COMMAND = /^\/\p{L}[\p{L}\p{N}\-_:]*(?=\s|$)/u;
/** Whether it is a command line for the shell. */
export const isShell = (text: string) => text.startsWith("!");

const HEADING = /^ {0,3}(#{1,6}) +/;
const QUOTE = /^ {0,3}(?:> ?)*(?:> |>(?=[^\s>]))/;
const TASK = /^( *)[-*+] +\[([ xX])\] +/;
const ITEM = /^( *)([-*+]|\d{1,9}[.)]) +/;
const RULE = /^ {0,3}(?:(?:- *){3,}|(?:\* *){3,}|(?:_ *){3,})$/;
const FENCE = /^ {0,3}(`{3,}|~{3,}) *([^\s`]*)[^`]*$/;

/** A pattern such as `*.ts` and a name such as `__init__` are no styles, since their signs would not be seen any more. */
type Span = "strong" | "emphasized" | "struck" | "code";
const SPANS: [RegExp, Span[]][] = [
  [/(?<!`)(`+)(?!`).+?(?<!`)\1(?!`)/gu, ["code"]],
  [new RegExp(`(?<!${W}|[\\\\*])(\\*\\*\\*)(?=[^\\s*./]).+?(?<=[^\\s*])\\1(?!${W}|\\*)`, "gu"), ["strong", "emphasized"]],
  [new RegExp(`(?<!${W}|[\\\\*_])(\\*\\*|__(?=[^_\\n]*\\s))(?=[^\\s*_./]).+?(?<=\\S)\\1(?!${W}|[*_])`, "gu"), ["strong"]],
  [new RegExp(`(?<!${W}|[\\\\*])([*_])(?=[^\\s*_./])[^*_\\n]*?(?<=\\S)\\1(?!${W}|\\*)`, "gu"), ["emphasized"]],
  [/(?<!~)(~~)(?=[^\s~]).+?(?<=\S)\1(?!~)/gu, ["struck"]],
];
const LINK = /(?<![!\\])\[([^[\]\n]+)\]\(([^()\s]+(?:\([^()\s]*\))?)\)/gu;
const ADDRESS = /(?<![\p{L}\p{N}(<"'])https?:\/\/[^\s<>]*[^\s<>.,;:!?)\]}'"*_~`]/gu;

/**
 * The parts of `text`. Bold text and code that are typed at the end of their line look so before their last mark is there,
 * so that nothing moves when it comes. `caret` says where that is.
 */
export function partsOf(text: string, caret?: number): Typed[] {
  if (text.length > MOST) return [];
  if (isShell(text)) return [{ from: 0, to: 1, kind: "bang" }, { from: 1, to: text.length, kind: "shell" }];
  const parts: Typed[] = [];
  const command = text === "/" ? text : COMMAND.exec(text)?.[0];
  if (command) parts.push({ from: 0, to: command.length, kind: "command" });
  /** The code that is open: its mark, and its first line. */
  let code: { fence: string; first: Typed } | null = null;
  let at = 0;
  let isAfterText = false;
  for (const line of text.split("\n")) {
    const from = at;
    const to = from + line.length;
    at = to + 1;
    const fence = line.length > LONG ? null : FENCE.exec(line);
    if (code) {
      const closes = !!fence && fence[1]!.startsWith(code.fence) && !line.trim().replaceAll(code.fence[0]!, "");
      parts.push(closes ? { from, to, kind: "fence", edge: "last" } : { from, to, kind: "block" });
      if (closes) code = null;
    } else if (fence) {
      code = { fence: fence[1]!, first: { from, to, kind: "fence", edge: "first", language: fence[2]! } };
      parts.push(code.first);
    } else if (!isAfterText && RULE.test(line)) parts.push({ from, to, kind: "rule" });
    else {
      const begin = startOf(line, from);
      parts.push(...begin, ...spansOf(line, from, begin.find((it) => it.near)?.to ?? from, caret));
    }
    isAfterText = !code && !fence && !!line.trim();
  }
  // Code that nothing ends yet goes to the end of the text.
  if (code) parts.at(-1)!.edge = parts.at(-1) === code.first ? "both" : "last";
  return parts;
}

/** What begins a line says what it is. It is gone as soon as it is typed, and `near` no caret. */
function startOf(line: string, from: number): Typed[] {
  const to = from + line.length;
  const begins = (mark: string, it: Pick<Typed, "kind" | "level" | "isDone">): Typed[] =>
    [{ from, to, ...it }, { from, to: from + mark.length, kind: "mark", near: [-1, -1] }];
  const depth = (spaces: string) => Math.min(Math.floor(spaces.length / 2), 6);
  const heading = HEADING.exec(line);
  if (heading) return begins(heading[0], { kind: "heading", level: heading[1]!.length });
  const quote = QUOTE.exec(line);
  if (quote) return begins(quote[0], { kind: "quote" });
  const task = TASK.exec(line);
  if (task) return begins(task[0], { kind: "task", level: depth(task[1]!), isDone: task[2] !== " " });
  const item = ITEM.exec(line);
  return item ? begins(item[0], { kind: "item", level: depth(item[1]!) }) : [];
}

/** Code, or bold text, without its last mark. */
const OPEN: [RegExp, Span][] = [
  [/(?<!`)(`+)(?!`)(?:(?!(?<!`)\1(?!`)).)+$/u, "code"],
  [new RegExp(`(?<!${W}|[\\\\*])(\\*\\*)(?=[^\\s*/.])(?:(?!\\*\\*).)+$`, "u"), "strong"],
];

function spansOf(line: string, from: number, begin: number, caret?: number): Typed[] {
  const parts: Typed[] = [];
  if (line.length > LONG) return parts;
  const words = " ".repeat(begin - from) + line.slice(begin - from);
  const isTaken = (start: number, end: number) =>
    parts.some((it) => ((it.kind === "code" || it.kind === "link") && it.from <= start && it.to >= end) || (it.kind === "mark" && it.from < end && it.to > start && !(it.from >= start && it.to <= end)));
  const put = (start: number, end: number, mark: number, kinds: Typed["kind"][]) => {
    const near: [number, number] = [start, end];
    parts.push(...kinds.map((kind) => ({ from: start, to: end, kind })), { from: start, to: start + mark, kind: "mark", near });
    return near;
  };
  for (const [pattern, kinds] of SPANS) {
    for (const found of words.matchAll(pattern)) {
      const start = from + found.index;
      const end = start + found[0].length;
      const mark = found[1]!.length;
      // In code nothing is a mark.
      if (isTaken(start, start + mark) || isTaken(end - mark, end)) continue;
      parts.push({ from: end - mark, to: end, kind: "mark", near: put(start, end, mark, kinds) });
    }
    if (kinds[0] !== "code") continue;
    for (const found of words.matchAll(LINK)) {
      const start = from + found.index;
      const end = start + found[0].length;
      if (isTaken(start, start + 1) || isTaken(end - 1, end)) continue;
      const near: [number, number] = [start, end];
      const close = start + 1 + found[1]!.length;
      parts.push({ from: start + 1, to: close, kind: "link" }, { from: start, to: start + 1, kind: "mark", near }, { from: close, to: end, kind: "mark", near });
    }
    for (const found of words.matchAll(/<u>([^<\n]+)<\/u>/gu)) {
      const start = from + found.index;
      const end = start + found[0].length;
      if (isTaken(start, start + 3) || isTaken(end - 4, end)) continue;
      const near: [number, number] = [start, end];
      parts.push({ from: start, to: end, kind: "underlined" }, { from: start, to: start + 3, kind: "mark", near }, { from: end - 4, to: end, kind: "mark", near });
    }
    for (const found of words.matchAll(ADDRESS)) {
      const start = from + found.index;
      if (!parts.some((it) => it.from <= start && it.to >= start + found[0].length)) parts.push({ from: start, to: start + found[0].length, kind: "link" });
    }
  }
  if (caret !== from + words.length) return parts;
  for (const [pattern, kind] of OPEN) {
    const open = pattern.exec(words);
    const start = from + (open?.index ?? 0);
    // In code that ends there, the mark is its last one.
    if (open && !parts.some((it) => it.from <= start && it.to > start)) {
      put(start, caret, open[1]!.length, [kind]);
      parts.at(-2)!.isOpen = true;
    }
  }
  return parts;
}

/** What a new line after `at` begins with, in a list or a quote. An item that is empty ends its list, and `from` is where it began. */
export function nextLine(text: string, at: number): { insert: string; from: number } | null {
  const from = text.lastIndexOf("\n", at - 1) + 1;
  const end = text.indexOf("\n", at);
  const line = text.slice(from, end < 0 ? text.length : end);
  const it = partsOf(text).find((it) => it.from === from && ["quote", "task", "item"].includes(it.kind));
  const mark = (QUOTE.exec(line) ?? TASK.exec(line) ?? ITEM.exec(line))?.[0];
  if (!it || !mark || at < from + mark.length) return null;
  if (line === mark) return { insert: "", from };
  const next = mark.replace(/\d+/, (n) => String(Number(n) + 1)).replace(/\[[xX]\]/, "[ ]");
  return { insert: `\n${next}`, from: at };
}

/** The spaces before and after `words` that keep them out of a mention that they are typed right behind or before. The end of a sentence can stand right behind one. */
export function apartFrom(words: string, isBehind: boolean, isBefore: boolean): [before: string, after: string] {
  return [isBehind && /^[^\s.,;:!?)\]}'"]/.test(words) ? " " : "", isBefore && /\S$/.test(words) ? " " : ""];
}
