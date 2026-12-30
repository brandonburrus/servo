/** The Markdown in a message while it is typed. Its marks stay, and it is sent as it is. */
export interface Typed {
  from: number;
  to: number;
  kind: "mark" | "strong" | "emphasized" | "struck" | "code" | "heading" | "quote" | "item" | "command" | "bang" | "shell";
  /** Of a heading, 1 to 6. */
  level?: number;
}

/** A longer text stays plain, because every key reads it again. */
const MOST = 20_000;

const W = "[\\p{L}\\p{N}_]";
/** The name of a command at the start of a message. The path of a file has another slash or a dot. */
export const COMMAND = /^\/\p{L}[\p{L}\p{N}\-_:]*(?=\s|$)/u;
/** Whether it is a command line for the shell. */
export const isShell = (text: string) => text.startsWith("!");

const HEADING = /^ {0,3}(#{1,6}) +\S.*$/;
const QUOTE = /^ {0,3}(>+).*$/;
const ITEM = /^ *([-*+]|\d{1,9}[.)]) +/;
const SPANS: [RegExp, Typed["kind"]][] = [
  [/(?<!`)(`+)(?!`).+?(?<!`)\1(?!`)/gu, "code"],
  [new RegExp(`(?<!${W}|\\\\)(\\*\\*|__)(?=\\S).+?(?<=\\S)\\1(?!${W})`, "gu"), "strong"],
  [
    new RegExp(`(?<!${W}|[\\\\*])([*_])(?=[^\\s*_])[^*_\\n]*?(?<=\\S)\\1(?!${W}|\\*)`, "gu"),
    "emphasized",
  ],
  [/(?<!~)(~~)(?=[^\s~]).+?(?<=\S)\1(?!~)/gu, "struck"],
];

/**
 * The parts of `text`. Code that is typed at the end of its line looks like code before its last mark is there,
 * so that nothing moves when the mark comes. `caret` says where that is.
 */
export function partsOf(text: string, caret?: number): Typed[] {
  if (text.length > MOST) return [];
  if (isShell(text)) return [{ from: 0, to: 1, kind: "bang" }, { from: 1, to: text.length, kind: "shell" }];
  const parts: Typed[] = [];
  const command = text === "/" ? text : COMMAND.exec(text)?.[0];
  if (command) parts.push({ from: 0, to: command.length, kind: "command" });
  let fence: string | null = null;
  let at = 0;
  for (const line of text.split(/(?<=\n)/)) {
    const from = at;
    at += line.length;
    const words = line.trimStart();
    if (fence !== null) {
      const closes = words.startsWith(fence);
      parts.push({ from, to: at, kind: closes ? "mark" : "code" });
      if (closes) fence = null;
    } else if (words.startsWith("```") || words.startsWith("~~~")) {
      fence = words.slice(0, 3);
      parts.push({ from, to: at, kind: "mark" });
    } else {
      parts.push(...startOf(line.replace(/\n$/, ""), from), ...spansOf(line, from, caret));
    }
  }
  return parts;
}

function startOf(line: string, from: number): Typed[] {
  for (const [pattern, kind] of [[HEADING, "heading"], [QUOTE, "quote"], [ITEM, "item"]] as const) {
    const found = pattern.exec(line);
    if (!found) continue;
    const mark = found[1]!;
    const start = from + line.indexOf(mark);
    const own = { from: start, to: start + mark.length };
    if (kind === "item") return [{ ...own, kind }];
    const whole: Typed = { from, to: from + line.length, kind };
    return [kind === "heading" ? { ...whole, level: mark.length } : whole, { ...own, kind: "mark" }];
  }
  return [];
}

/** Code without its last mark. */
const OPEN = /(?<!`)(`+)(?!`)(?:(?!(?<!`)\1(?!`)).)+$/u;

function spansOf(line: string, from: number, caret?: number): Typed[] {
  const parts: Typed[] = [];
  const words = line.replace(/\n$/, "");
  for (const [pattern, kind] of SPANS) {
    for (const found of line.matchAll(pattern)) {
      const start = from + found.index;
      const end = start + found[0].length;
      const mark = found[1]!.length;
      // In code nothing is a mark.
      if (parts.some((it) => it.kind === "code" && it.from <= start && it.to >= end)) continue;
      parts.push(
        { from: start, to: end, kind }, { from: start, to: start + mark, kind: "mark" },
        { from: end - mark, to: end, kind: "mark" },
      );
    }
    const open = kind === "code" && caret === from + words.length ? OPEN.exec(words) : null;
    const start = from + (open?.index ?? 0);
    // In code that ends there, the mark is its last one.
    if (open && !parts.some((it) => it.from <= start && it.to > start))
      parts.push({ from: start, to: caret!, kind }, { from: start, to: start + open[1]!.length, kind: "mark" });
  }
  return parts;
}

/** The spaces before and after `words` that keep them out of a mention that they are typed right behind or before. The end of a sentence can stand right behind one. */
export function apartFrom(words: string, isBehind: boolean, isBefore: boolean): [before: string, after: string] {
  return [isBehind && /^[^\s.,;:!?)\]}'"]/.test(words) ? " " : "", isBefore && /\S$/.test(words) ? " " : ""];
}

/** What is left of `was`, where the field reads `now` after some of it was deleted. Deleting adds nothing, so a break more is one that the browser put there. */
export function leftOf(was: string, now: string): string {
  if (!now.endsWith("\n")) return now;
  let from = 0;
  while (from < now.length && now[from] === was[from]) from += 1;
  let to = 0;
  while (to < now.length - from && now.at(-1 - to) === was.at(-1 - to)) to += 1;
  return from + to < now.length || now.length > was.length ? now.slice(0, -1) : now;
}
