import type { Code, Table } from "mdast";
import type * as Servo from "servo-protocol";
import { languageOf } from "./diff";
import type { Server } from "./server";
import { Store } from "./store";
import { isOfKeys } from "./secrets";

/** What a reply names as it speaks: files with their lines, commits, branches, and colors. */

/** A place as somebody wrote it: what may be a path, and the lines after it. */
export interface Place {
  path: string;
  lines: [first: number, last: number] | null;
}

/** `src/main.rs:42`, `src/main.rs:42-50`, `src/main.rs:42:7`, and `src/main.rs#L42-L50`. */
export function placeIn(text: string): Place {
  const [, path, first, last] = /^(.+?)(?::(\d{1,7})(?:[-–](\d{1,7})|:\d{1,5})?|#L(\d{1,7})(?:-L?(\d{1,7}))?)$/.exec(text)?.filter((it, n) => n < 2 || it !== undefined) ?? [];
  if (!path || !Number(first)) return { path: text, lines: null };
  return { path, lines: [Number(first), Math.max(Number(first), Number(last ?? first))] };
}

/** Whether it is written like a path: folders, or a name with an ending, without what only code has. */
const isPathLike = (text: string) => /^[^\s`'"<>|*?{}()[\];,=&$\\]+$/.test(text) && !/^[a-z][a-z\d+.-]*:\/\//i.test(text) && /[/\w]/.test(text);

/** What to ask Servo about for a stretch of inline code, or nothing when it can't be a name. */
export function askedFor(code: string): string | null {
  const { path } = placeIn(code);
  return path.length <= 300 && path.length > 1 && isPathLike(path) && !/^[\d.]+$/.test(path) ? path : null;
}

export type Piece = { text: string; name?: undefined } | { text: string; name: string };
/** A path has a folder and an ending here, and a commit has a digit and a letter. Less than that is a word like others. */
const WITHIN = /(?<![\w/.@#:-])(?:(?=[a-f]*\d)(?=\d*[a-f])[\da-f]{7,40}(?![\w/-]|\.\w)|(?:~|\.{1,2})?\/?(?:[\w.@-]+\/)+[\w@-][\w.@-]*\.[a-z][a-z\d]{0,9}(?::\d+(?:[-–]\d+|:\d+)?)?(?![\w/]))/g;
/** The words of a reply, apart from what may be a file or a commit in them. */
export function piecesOf(text: string): Piece[] {
  const all: Piece[] = [];
  let at = 0;
  for (const it of text.matchAll(WITHIN)) {
    if (it.index > at) all.push({ text: text.slice(at, it.index) });
    all.push({ text: it[0], name: placeIn(it[0]).path });
    at = it.index + it[0].length;
  }
  if (at < text.length) all.push({ text: text.slice(at) });
  return all;
}

/** The commit of `owner/name` that an address at GitHub leads to. */
export function commitAt(url: string): { repository: string; sha: string } | null {
  const [, repository, sha] = /^https:\/\/github\.com\/([\w-]+\/[\w.-]+)\/commit\/([\da-f]{7,40})\/?$/.exec(url) ?? [];
  return repository && sha ? { repository, sha } : null;
}

const SEP = String.raw`(?:\s*[,/]\s*|\s+)`;
const PART = String.raw`-?[\d.]+(?:deg|%)?`;
const COLOR = new RegExp(`^(?:#(?:[\\da-f]{3,4}|[\\da-f]{6}|[\\da-f]{8})|(?:rgba?|hsla?|oklch|oklab|lab|lch|hwb)\\(\\s*${PART}(?:${SEP}${PART}){2,3}\\s*\\))$`, "i");
/** The color that `code` is, as CSS has it. `#123` alone is more often a number than a color. */
export const colorOf = (code: string): string | null => (code.length < 80 && COLOR.test(code) && !/^#\d{3,4}$/.test(code) ? code : null);

/** The language of a fence, and the file that it says its code is of. */
export function fenceOf({ lang, meta }: Pick<Code, "lang" | "meta">): { language: string | null; file: string | null } {
  const said = lang ?? "";
  const named = /(?:^|\s)(?:title|file|filename|path)=(?:"([^"]+)"|'([^']+)'|(\S+))/i.exec(meta ?? "");
  const alone = meta?.trim() ?? "";
  const isFile = (it: string) => !/\s/.test(it) && /(?:^|[\w)\]-])\.\w+$|\//.test(placeIn(it).path);
  const within = /^(?:\d+:\d+:|([\w+#-]+):)(.+)$/.exec(said);
  const file = named?.slice(1).find(Boolean) ?? (isFile(alone) ? alone : within && isFile(within[2]!) ? within[2]! : isFile(said) ? said : null);
  const language = within && file === within[2] ? within[1] ?? null : file === said ? null : lang ?? null;
  const ofFile = file && languageOf(placeIn(file).path);
  // The values of a file with keys are hidden, whatever the fence calls it.
  return { language: ofFile && isOfKeys(ofFile) ? ofFile : language ?? ofFile, file };
}

/** So many lines of code show at once. */
export const LINES_MOST = 20;
/** Fewer than this are not worth a button. */
const LINES_LEAST = 5;
export const isLong = (lines: number, isOpen: boolean) => lines > LINES_MOST + (isOpen ? 0 : LINES_LEAST - 1);

// Tables

export type Sort = { column: number; isDown: boolean } | null;
/** What a press on the title of `column` does next: up, down, and as it was written. */
export const nextSort = (now: Sort, column: number): Sort =>
  now?.column !== column ? { column, isDown: false } : now.isDown ? null : { column, isDown: true };

const UNITS: Record<string, number> = {
  ns: 1e-9, µs: 1e-6, us: 1e-6, ms: 1e-3, s: 1, sec: 1, min: 60, m: 60, h: 3600,
  b: 1, kb: 1e3, mb: 1e6, gb: 1e9, tb: 1e12, kib: 1024, mib: 1024 ** 2, gib: 1024 ** 3, tib: 1024 ** 4, k: 1e3, bn: 1e9,
};
/** The number that a cell says, with its sign, currency, and unit. */
export function numberIn(text: string): number | null {
  const [, sign, digits, unit = ""] = /^[~≈<>]?\s*([-−+]?)\s*[$€£¥]?\s*(\d[\d,\u202f' ]*(?:\.\d+)?|\.\d+)\s*(%|×|x|[a-zµ]{1,3})?$/i.exec(text.trim()) ?? [];
  if (digits === undefined) return null;
  const by = unit === "M" ? 1e6 : /^[%×x]?$/i.test(unit) ? 1 : UNITS[unit.toLowerCase()];
  return by === undefined ? null : Number(digits.replace(/[,\u202f' ]/g, "")) * by * (/[-−]/.test(sign!) ? -1 : 1);
}
const words = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
/** The order of the rows by `cells`. Empty ones are last both ways, and equal ones stay as they were. */
export function orderOf(cells: string[], isDown: boolean): number[] {
  const isEmpty = (it: string) => /^[\s–—-]*$/.test(it);
  const numbers = cells.map(numberIn);
  const areNumbers = cells.every((it, n) => isEmpty(it) || numbers[n] !== null);
  return cells.map((_, n) => n).sort((a, b) => {
    const [x, y] = [cells[a]!, cells[b]!];
    if (isEmpty(x) || isEmpty(y)) return Number(isEmpty(x)) - Number(isEmpty(y));
    return (areNumbers ? numbers[a]! - numbers[b]! : words.compare(x, y)) * (isDown ? -1 : 1);
  });
}

const MARKS = { left: ":---", right: "---:", center: ":---:", none: "---" };
/** The table as Markdown, with its rows as they are `ordered`. `source` is the text that it was read from. */
export function tableSource({ children, align }: Table, ordered: number[], source: string): string {
  const own = (it: Table["children"][number]) => {
    const text = source.slice(it.position?.start.offset ?? 0, it.position?.end.offset ?? 0).trim();
    // Either of the two outer ones can be left out.
    return `${text.startsWith("|") ? "" : "| "}${text}${/(?<!\\)\|$/.test(text) && text.length > 1 ? "" : " |"}`;
  };
  const [head, ...rows] = children;
  const line = `| ${head!.children.map((_, n) => MARKS[align?.[n] ?? "none"]).join(" | ")} |`;
  return [own(head!), line, ...ordered.map((n) => own(rows[n]!))].join("\n");
}
/** Rows of text as a table in Markdown. The first one has the titles. */
export function markdownOf(rows: string[][], align: NonNullable<Table["align"]>): string {
  const own = (it: string[]) => `| ${it.map((text) => text.replace(/[\\|]/g, "\\$&").replace(/\s*\n\s*/g, " ")).join(" | ")} |`;
  return [own(rows[0]!), `| ${rows[0]!.map((_, n) => MARKS[align[n] ?? "none"]).join(" | ")} |`, ...rows.slice(1).map(own)].join("\n");
}
const quoted = (text: string) => (/[",\n\r]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text);
export const csvOf = (rows: string[][]) => rows.map((it) => it.map(quoted).join(",")).join("\r\n");

// What Servo knows of the names

/** What was nothing is asked for again after so long, in milliseconds. */
const AGAIN = 10_000;
/** What changes files does so several times in a row. */
const SETTLES = 500;
/** So many go to Servo at once. */
const MOST = 200;

interface Known {
  at: number;
  it: Servo.Named | null;
  /** It may be something else by now. It is shown until Servo says so. */
  isOld: boolean;
}

/** Which names in the replies of a session are files, commits, and branches of its project. */
export class Spoken extends Store {
  /** Goes up when what is shown should be asked for again. */
  age = 0;
  private known = new Map<string, Known>();
  private asked = new Set<string>();
  private isSoon = false;
  private settles: ReturnType<typeof setTimeout> | null = null;
  /** The top of the project that the files are in. */
  private root = "";

  constructor(private readonly server: () => Pick<Server, "ask">, private readonly folder: () => string | null) {
    super();
  }

  of = (name: string): Servo.Named | null => this.known.get(name)?.it ?? null;
  /** The whole path of a file that Servo knows. */
  whole = (path: string) => `${this.root}/${path}`;

  /** Find out what `name` is. What was nothing a while ago can be something now. */
  ask(name: string) {
    const was = this.known.get(name);
    if (this.asked.has(name) || (was && !was.isOld && (was.it || performance.now() - was.at < AGAIN))) return;
    this.asked.add(name);
    if (this.isSoon) return;
    this.isSoon = true;
    // All that is drawn at once is asked for at once.
    queueMicrotask(() => void this.read());
  }

  private async read() {
    this.isSoon = false;
    const folder = this.folder();
    const names = [...this.asked];
    this.asked.clear();
    if (folder === null) return;
    for (let at = 0; at < names.length; at += MOST) {
      const some = names.slice(at, at + MOST);
      try {
        const { root, found } = await this.server().ask("workspaces.named", { folder, names: some });
        // The session went to another folder in the meantime, where they are asked for again.
        if (folder !== this.folder()) return;
        this.root = root;
        const now = performance.now();
        const all = new Map(found.map((it) => [it.name, it]));
        for (const name of some) {
          const it = all.get(name) ?? null;
          const was = this.of(name);
          // One that is the same stays the same, with the card that is open for it.
          this.known.set(name, { at: now, it: JSON.stringify(was) === JSON.stringify(it) ? was : it, isOld: false });
        }
      } catch {
        // They stay what they are.
        continue;
      }
      this.changed();
    }
  }

  /** It is another folder now. */
  forget() {
    for (const it of this.known.values()) it.isOld = true;
    this.age += 1;
    this.changed();
  }
  /** Files came and went, or a branch moved. A commit is always the same, and a file that is gone says so when it opens. */
  touch() {
    this.settles ??= setTimeout(() => {
      this.settles = null;
      for (const it of this.known.values()) if (!it.it || it.it.thing.is === "branch") it.isOld = true;
      this.age += 1;
      this.changed();
    }, SETTLES);
  }
}
