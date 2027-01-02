import type * as Servo from "servo-protocol";
import { type Colored, colored } from "./colors";
import { spelled } from "./seen";
import { Store } from "./store";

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

/** What stands on one row: the older side and the newer one, or the lines that are left out there. */
export type Row =
  | { kind: "line"; line: Line }
  | { kind: "pair"; before: Line | null; after: Line | null }
  | { kind: "gap"; name: string; fold: Fold | null };

/** Unchanged lines that are not shown, from one to another. */
export interface Fold {
  from: number;
  to: number;
  /** What the change after them is in, such as a function. */
  name: string;
}

/** As many unchanged lines stay beside a change, as Servo and GitHub have it. */
const BESIDE = 3;
/** A row that hides fewer lines than this is not worth it. */
const LEAST = 4;
/** So many lines come at once beside a change. */
const SOME = 20;
/** Colors are read for so many characters at once: a long file would hold up the page. */
const PIECE = 50_000;

/** How one file differs, as rows of the same height. */
export class Diff extends Store {
  readonly lines: Line[] = [];
  readonly hasBoth: boolean;
  /** What is folded now. Only a diff that has all lines of the file folds any. */
  folds: Fold[] = [];
  /** All that can be folded, to go back to. */
  private readonly allFolds: Fold[];
  /** Lines of a file from Windows all end in a character that nobody has to see. One that lost it does show it. */
  private readonly endsInReturns: boolean;
  private names: string[] = [];
  private starts: number[] = [];
  /** For each line of a side, the lines that are colored with it. */
  private pieces = new Map<string, Map<number, Line[]>>();
  private colors = new Map<Line[], Map<number, Colored[]>>();
  private one: Row[] | null = null;
  private two: Row[] | null = null;
  private most: number | null = null;

  /** `changed` has only the lines near each change, when `hunks` has the whole file. They say what each change is in. */
  constructor(hunks: Servo.Hunk[], private readonly language: string | null, changed: Servo.Hunk[] | null = null) {
    super();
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
    this.endsInReturns = this.lines.length > 0 && this.lines.every((it) => it.text.endsWith("\r"));
    this.hasBoth = this.lines.some((it) => it.side === "before") && this.lines.some((it) => it.side !== "before");
    this.allFolds = changed ? foldsOf(this.lines, changed) : [];
    this.folds = this.allFolds;
  }

  /** A file as it is, for a view that shows no change. */
  static whole(text: string, language: string | null): Diff {
    const lines = text.split("\n");
    if (lines.at(-1) === "") lines.pop();
    return new Diff([{ before: 1, after: 1, lines: lines.map((it) => ({ side: "both", text: it })) }], language);
  }

  get canFold(): boolean {
    return this.allFolds.length > 0;
  }

  /** Where the lines are that a fold shows next: before the change under it, after the one above it, or both. */
  wayOf(fold: Fold): "up" | "down" | "both" {
    return fold.from === 0 ? "up" : fold.to === this.lines.length - 1 ? "down" : "both";
  }
  /** Show some of what a fold hides, beside the changes next to it, or all when that is little. */
  unfold(fold: Fold) {
    const way = this.wayOf(fold);
    const from = way === "up" ? fold.from : fold.from + SOME;
    const to = way === "down" ? fold.to : fold.to - SOME;
    const rest = to - from + 1 >= LEAST ? [{ ...fold, from, to }] : [];
    this.fold(this.folds.flatMap((it) => (it === fold ? rest : [it])));
  }
  showAll() {
    this.fold([]);
  }
  foldAll() {
    this.fold(this.allFolds);
  }
  private fold(folds: Fold[]) {
    this.folds = folds;
    this.one = this.two = this.most = null;
    this.changed();
  }

  /** The columns of the longest line that is shown. */
  get longest(): number {
    return (this.most ??= this.runs().reduce((most, { lines }) => lines.reduce((so, it) => Math.max(so, columnsOf(it.text)), most), 0));
  }

  /** The lines that are shown, in pieces with something left out between them. */
  private runs(): { gap: Row | null; lines: Line[] }[] {
    const runs = this.names.flatMap((name, part) => {
      const [start, end] = [this.starts[part]!, this.starts[part + 1] ?? this.lines.length];
      const first = this.lines[start];
      // The name of each hunk stands before it, but not at the very top of a file.
      let gap: Row | null = !first || (part === 0 && first.n <= 1) ? null : { kind: "gap", name, fold: null };
      const own: { gap: Row | null; lines: Line[] }[] = [];
      let at = start;
      for (const fold of this.folds) {
        if (fold.from < start || fold.from >= end) continue;
        own.push({ gap, lines: this.lines.slice(at, fold.from) });
        gap = { kind: "gap", name: fold.name, fold };
        at = fold.to + 1;
      }
      return [...own, { gap, lines: this.lines.slice(at, end) }];
    });
    return runs.filter((it) => it.gap || it.lines.length);
  }

  rows(columns: 1 | 2): Row[] {
    const made = (of: (lines: Line[]) => Row[]) => this.runs().flatMap((it) => [...(it.gap ? [it.gap] : []), ...of(it.lines)]);
    if (columns === 1) return (this.one ??= made((lines) => lines.map((line): Row => ({ kind: "line", line }))));
    return (this.two ??= made(paired));
  }

  /** A line as it is shown. */
  textOf(line: Line): string {
    return shown(this.endsInReturns ? line.text.slice(0, -1) : line.text);
  }

  /** The text of a line in its colors. Many lines are read at once, because a string or a comment can be long. */
  colorsOf(line: Line): Colored[] {
    const isOld = line.side === "before";
    const key = `${line.part}${isOld ? "-" : "+"}`;
    let pieces = this.pieces.get(key);
    if (!pieces) {
      pieces = new Map();
      let piece: Line[] = [];
      let size = 0;
      for (const it of this.lines.slice(this.starts[line.part], this.starts[line.part + 1])) {
        if (it.side !== "both" && (it.side === "before") !== isOld) continue;
        if (size + it.text.length > PIECE) [piece, size] = [[], 0];
        size += it.text.length + 1;
        piece.push(it);
        pieces.set(it.at, piece);
      }
      this.pieces.set(key, pieces);
    }
    const piece = pieces.get(line.at)!;
    let known = this.colors.get(piece);
    if (!known) {
      const parts = colored(piece.map((it) => this.textOf(it)).join("\n"), this.language);
      known = new Map(piece.map((it, at) => [it.at, parts[at] ?? []]));
      this.colors.set(piece, known);
    }
    return known.get(line.at) ?? [];
  }
}

/** What can be folded: unchanged lines that are far from every change. */
function foldsOf(lines: Line[], changed: Servo.Hunk[]): Fold[] {
  const folds: Fold[] = [];
  let start = 0;
  const end = (to: number, isLast: boolean) => {
    const from = start === 0 ? 0 : start + BESIDE;
    const last = isLast ? to : to - BESIDE;
    if (last - from + 1 < LEAST) return;
    const next = lines[last + 1];
    const name = (next && changed.find((it) => it.after >= next.n)?.under) ?? "";
    folds.push({ from, to: last, name });
  };
  lines.forEach((it, at) => {
    if (it.side === "both") return;
    end(at - 1, false);
    start = at + 1;
  });
  // A file without a changed line is shown as it is.
  if (start > 0) end(lines.length - 1, true);
  return folds;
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
  /** Where a selection of text begins in the line `a` and ends in `b`, in characters as they are shown. Whole lines have none. */
  from?: number;
  to?: number;
  /** The words that were selected of a formatted file. */
  words?: string;
}

/** The first and the last picked line, with where the selection begins and ends in them. */
function inOrder({ a, b, from = 0, to = Infinity }: Picked) {
  const isBack = b < a || (a === b && to < from);
  return isBack ? { first: b, last: a, start: to, end: from } : { first: a, last: b, start: from, end: to };
}

/** What a selection of text has of a line, as characters from one to another, or `null` for a line that is whole or not in it. */
export function cutOf(it: Line, picked: Picked | null, column: "before" | "after" | null): [number, number] | null {
  if (picked?.from === undefined || !isPicked(it, picked, column)) return null;
  const { first, last, start, end } = inOrder(picked);
  return [it.at === first ? start : 0, it.at === last ? end : Infinity];
}

/** The word at `at`, for a double click, or the one character there. */
export function wordAt(text: string, at: number): [number, number] {
  for (const found of text.matchAll(/[\p{L}\p{N}\p{M}_$]+|\s+|./gsu)) if (at < found.index + found[0].length) return [found.index, found.index + found[0].length];
  return [text.length, text.length];
}

/** From `a` as far towards `b` as nothing is left out. What was not shown can't be sent. */
export function reach(diff: Diff, a: number, b: number, side: Picked["side"]): Picked {
  const { lines, folds } = diff;
  let end = b;
  for (const it of folds) {
    if (it.from > a && it.from <= end) end = it.from - 1;
    if (it.to < a && it.to >= end) end = it.to + 1;
  }
  while (lines[end] && lines[end]!.part !== lines[a]!.part) end += end > a ? -1 : 1;
  return { a, b: end, side };
}

export const isPicked = (it: Line, picked: Picked | null, column: "before" | "after" | null) =>
  !!picked && it.at >= Math.min(picked.a, picked.b) && it.at <= Math.max(picked.a, picked.b) &&
  (picked.side === null || (picked.side === column && (it.side === "both" || it.side === column)));

/** The picked lines as they are sent: the ones that the file has, or those that are gone when it has none. */
export function excerptOf(diff: Diff, picked: Picked, path: string): { excerpt: Servo.Excerpt; name: string } | null {
  if (picked.words !== undefined) {
    const [first, last] = [picked.a + 1, picked.b + 1];
    return { excerpt: { path, first, last, text: picked.words, part: true }, name: last > first ? `Lines ${first} to ${last}` : `Line ${first}` };
  }
  const isText = picked.from !== undefined;
  const { first, last, start, end } = inOrder(picked);
  const textOf = (it: Line) => {
    if (!isText) return it.text;
    const text = diff.textOf(it);
    return (text === it.text.replace(/\r$/, "") && it.at !== last ? it.text : text).slice(it.at === first ? start : 0, it.at === last ? end : undefined);
  };
  const own = diff.lines.filter((it) => isPicked(it, picked, picked.side) &&
    // Only the break before or after it is in the selection.
    !(isText && first < last && ((it.at === first && start >= diff.textOf(it).length) || (it.at === last && end === 0))));
  const now = own.filter((it) => it.side !== "before");
  const isOld = picked.side === "before" ? now.length < own.length : !now.length;
  const lines = isOld ? own : now;
  if (!lines.length) return null;
  const [from, to] = [lines[0]!, lines.at(-1)!].map((it) => (isOld ? it.old : it.n)) as [number, number];
  const text = lines.map(textOf).join("\n");
  if (isText && !text) return null;
  const isPart = isText && text !== lines.map((it, at) => (at < lines.length - 1 ? it.text : diff.textOf(it))).join("\n");
  const name = `${isOld ? "Removed line" : "Line"}${to > from ? `s ${from} to ${to}` : ` ${from}`}`;
  return {
    excerpt: { path, first: from, last: to, text, ...(isOld ? { old: true } : {}), ...(isPart ? { part: true } : {}) },
    name,
  };
}

/** The lines around `at` up to an empty one, for a double click. */
export function blockAt(diff: Diff, at: number, side: Picked["side"]): Picked {
  const { lines } = diff;
  const goes = (it: Line | undefined) => it && it.part === lines[at]!.part && it.text.trim() !== "";
  let a = at;
  let b = at;
  while (goes(lines[a - 1])) a -= 1;
  while (goes(lines[b + 1])) b += 1;
  return { a: reach(diff, at, a, side).b, b: reach(diff, at, b, side).b, side };
}

/** The language that a file's name says, for the colors. */
export function languageOf(path: string): string | null {
  const name = path.split("/").at(-1)!.toLowerCase();
  if (Object.hasOwn(WHOLE, name)) return WHOLE[name]!;
  if (/^\.env(?:\.|$)/.test(name)) return "dotenv";
  const at = name.lastIndexOf(".");
  const end = at < 0 ? "" : name.slice(at + 1);
  return LANGUAGES[end] ?? (end || null);
}
const WHOLE: Record<string, string> = {
  dockerfile: "dockerfile", makefile: "makefile", crontab: "crontab", "nginx.conf": "nginx", ".dockerignore": "gitignore", ".npmignore": "gitignore", id_rsa: "pem", id_ed25519: "pem", id_ecdsa: "pem", credentials: "credentials",
};
// Only where the highlighter does not know the ending itself.
const LANGUAGES: Record<string, string> = {
  mts: "typescript", cts: "typescript", lock: "ini", cfg: "ini", conf: "ini", svg: "xml", vue: "xml", astro: "xml", mdx: "markdown", adb: "ada", ads: "ada", cls: "apex", trigger: "apex", st: "smalltalk", bib: "bibtex", crt: "pem", cer: "pem", p8: "pem", key: "pem",
};
