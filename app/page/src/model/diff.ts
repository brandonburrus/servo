import type * as Servo from "servo-protocol";
import { type Colored, colored } from "./colors";
import { spelled } from "./seen";

/** One line of a file or of a change. `at` counts them from 0, over all hunks. */
export interface Line {
  at: number;
  side: "both" | "before" | "after";
  /** Its number in the file: the newer one, but for a line that is gone. */
  n: number;
  /** The number in the older file, for a second column. */
  old: number;
  text: string;
  /** The hunk it is in. */
  part: number;
}

/** What stands on one row: the older side and the newer one, or the name of a hunk. */
export type Row =
  | { kind: "line"; line: Line }
  | { kind: "pair"; before: Line | null; after: Line | null }
  | { kind: "gap"; part: number; name: string };

/** How one file differs, as rows of the same height. */
export class Diff {
  readonly lines: Line[] = [];
  readonly longest: number;
  readonly hasBoth: boolean;
  /** Lines of a file from Windows all end in a character that nobody has to see. One that lost it does show it. */
  private readonly endsInReturns: boolean;
  private names: string[] = [];
  private starts: number[] = [];
  private colors = new Map<string, Map<number, Colored[]>>();
  private one: Row[] | null = null;
  private two: Row[] | null = null;

  constructor(hunks: Servo.Hunk[], private readonly language: string | null) {
    hunks.forEach((hunk, part) => {
      let old = hunk.before;
      let n = hunk.after;
      this.names.push(hunk.under ?? "");
      this.starts.push(this.lines.length);
      for (const it of hunk.lines) {
        const side: Line["side"] = it.side === "before" ? "before" : it.side === "after" ? "after" : "both";
        this.lines.push({ at: this.lines.length, side, n: side === "before" ? old : n, old, text: it.text, part });
        if (side !== "after") old += 1;
        if (side !== "before") n += 1;
      }
    });
    this.longest = this.lines.reduce((most, it) => Math.max(most, columnsOf(it.text)), 0);
    this.endsInReturns = this.lines.length > 0 && this.lines.every((it) => it.text.endsWith("\r"));
    this.hasBoth = this.lines.some((it) => it.side === "before") && this.lines.some((it) => it.side !== "before");
  }

  /** A file as it is, for a view that shows no change. */
  static whole(text: string, language: string | null): Diff {
    const lines = text.split("\n");
    if (lines.at(-1) === "") lines.pop();
    return new Diff([{ before: 1, after: 1, lines: lines.map((it) => ({ side: "both", text: it })) }], language);
  }

  /** The name of each hunk stands before it, but not at the very top of a file. */
  private gap(part: number): Row[] {
    const first = this.lines[this.starts[part]!];
    return !first || (part === 0 && first.n <= 1) ? [] : [{ kind: "gap", part, name: this.names[part]! }];
  }

  rows(columns: 1 | 2): Row[] {
    if (columns === 1)
      return (this.one ??= this.names.flatMap((_, part) => [...this.gap(part), ...this.of(part).map((line): Row => ({ kind: "line", line }))]));
    return (this.two ??= this.names.flatMap((_, part) => [...this.gap(part), ...paired(this.of(part))]));
  }

  private of = (part: number) => this.lines.slice(this.starts[part], this.starts[part + 1]);

  /** The text of a line in its colors. A whole side of a hunk is read at once, because a string or a comment can be long. */
  colorsOf(line: Line): Colored[] {
    const isOld = line.side === "before";
    const key = `${line.part}${isOld ? "-" : "+"}`;
    let known = this.colors.get(key);
    if (!known) {
      const own = this.of(line.part).filter((it) => it.side === "both" || (it.side === "before") === isOld);
      const parts = colored(own.map((it) => shown(this.endsInReturns ? it.text.slice(0, -1) : it.text)).join("\n"), this.language);
      known = new Map(own.map((it, at) => [it.at, parts[at] ?? []]));
      this.colors.set(key, known);
    }
    return known.get(line.at) ?? [];
  }
}

const TAB = 4;
/** What can't be seen is written out, but for a tab, which code is full of. */
const shown = (text: string) => text.split("\t").map((it) => spelled(it).replace(/\n/g, "\\n")).join("\t");
const columnsOf = (text: string) => {
  let columns = 0;
  for (const it of text) columns += it === "\t" ? TAB - (columns % TAB) : it.codePointAt(0)! >= 0x1100 ? 2 : 1;
  return columns;
};

/** Lines that are gone beside those that took their place. */
function paired(lines: Line[]): Row[] {
  const rows: Row[] = [];
  let gone: Line[] = [];
  let came: Line[] = [];
  const settle = () => {
    for (let at = 0; at < Math.max(gone.length, came.length); at += 1)
      rows.push({ kind: "pair", before: gone[at] ?? null, after: came[at] ?? null });
    gone = [];
    came = [];
  };
  for (const line of lines) {
    if (line.side === "before") {
      if (came.length) settle();
      gone.push(line);
    } else if (line.side === "after") came.push(line);
    else {
      settle();
      rows.push({ kind: "pair", before: line, after: line });
    }
  }
  settle();
  return rows;
}

/** Lines that the owner picked, from one to another of the same hunk, and in two columns of one side. */
export interface Picked {
  a: number;
  b: number;
  side: "before" | "after" | null;
}

/** From `a` as far towards `b` as its own hunk goes. What is between two hunks was not shown, so it can't be sent. */
export function reach(diff: Diff, a: number, b: number, side: Picked["side"]): Picked {
  const { lines } = diff;
  let end = b;
  while (lines[end] && lines[end]!.part !== lines[a]!.part) end += end > a ? -1 : 1;
  return { a, b: end, side };
}

export const isPicked = (it: Line, picked: Picked | null, column: "before" | "after" | null) =>
  !!picked && it.at >= Math.min(picked.a, picked.b) && it.at <= Math.max(picked.a, picked.b) &&
  (picked.side === null || (picked.side === column && (it.side === "both" || it.side === column)));

/** The picked lines as they are sent: the ones that the file has, or those that are gone when it has none. */
export function excerptOf(diff: Diff, picked: Picked, path: string): { excerpt: Servo.Excerpt; name: string } | null {
  const own = diff.lines.filter((it) => isPicked(it, picked, picked.side));
  const now = own.filter((it) => it.side !== "before");
  const isOld = picked.side === "before" ? now.length < own.length : !now.length;
  const lines = isOld ? own : now;
  if (!lines.length) return null;
  const [from, to] = [lines[0]!, lines.at(-1)!].map((it) => (isOld ? it.old : it.n)) as [number, number];
  const name = `${isOld ? "Removed line" : "Line"}${to > from ? `s ${from} to ${to}` : ` ${from}`}`;
  return { excerpt: { path, first: from, last: to, text: lines.map((it) => it.text).join("\n"), ...(isOld ? { old: true } : {}) }, name };
}

/** The lines around `at` up to an empty one, for a double click. */
export function blockAt(diff: Diff, at: number, side: Picked["side"]): Picked {
  const { lines } = diff;
  const goes = (it: Line | undefined) => it && it.part === lines[at]!.part && it.text.trim() !== "";
  let a = at;
  let b = at;
  while (goes(lines[a - 1])) a -= 1;
  while (goes(lines[b + 1])) b += 1;
  return { a, b, side };
}

/** The language that a file's name says, for the colors. */
export function languageOf(path: string): string | null {
  const name = path.split("/").at(-1)!.toLowerCase();
  if (name === "dockerfile" || name === "makefile") return name;
  const at = name.lastIndexOf(".");
  const end = at < 0 ? "" : name.slice(at + 1);
  return LANGUAGES[end] ?? (end || null);
}
// Only where the highlighter does not know the ending itself.
const LANGUAGES: Record<string, string> = {
  mts: "typescript", cts: "typescript", lock: "ini", cfg: "ini", conf: "ini", svg: "xml", vue: "xml", astro: "xml", mdx: "markdown", jsonl: "json",
};
