import type { Code } from "mdast";
import type * as Servo from "servo-protocol";
import { isFormulaFence } from "./formula";
import { isData, spread } from "./folds";
import { isPaper } from "./latex";
import { isSecret, secretsOf } from "./secrets";

/** What a block of code is, when it is more than its lines, and what it holds then. */
export type Kind = "data" | "records" | "secret" | "cron" | "paper" | "diff" | "shell" | "trace" | "log" | "table" | "svg" | "page" | "http" | "tree";

/** A longer one is only its lines, and has no colors either. */
const MOST = 60_000;
const TREE = /^[│|\s\u00a0]*(?:[├└]|[|`+](?=-))[─-]+ ?\S/;

/** What of `code` counts while it is written: its whole lines. The last one could still become anything. */
export const wholeLines = (code: string) => code.slice(0, code.lastIndexOf("\n") + 1);

/** The kind of `code`. Without a language, only what its lines say counts. */
export function kindOf(code: string, language: string | null): Kind | null {
  const it = language?.toLowerCase() ?? "";
  // However long it is, its values stay hidden.
  if (isSecret(code, it)) return "secret";
  if (code.length > MOST) return null;
  if (isData(it)) return "data";
  if (it === "jsonl" || it === "ndjson") return "records";
  if (it === "crontab" || it === "cron") return "cron";
  if (it === "syslog") return "log";
  if (/^(?:latex|tex)$/.test(it)) return isPaper(code) ? "paper" : null;
  if (/^(?:diff|patch)$/.test(it)) return filesOf(code).length ? "diff" : null;
  if (/^(?:https?|mime|eml|email)$/.test(it)) return "http";
  if (it === "csv" || it === "tsv") return rowsOf(code, it).length > 1 ? "table" : null;
  if (it === "svg" || (/^(?:xml|html)?$/.test(it) && /^\s*(?:<\?xml[^>]*>\s*)?<svg[\s>]/.test(code))) return "svg";
  if (it === "html" || it === "htm") return "page";
  const isPlain = /^(?:|text|txt|plaintext|tree|log|logs|console|output|traceback|stacktrace|backtrace|pytb)$/.test(it);
  if ((isPlain || /^(?:bash|sh|shell)$/.test(it)) && isTree(code)) return "tree";
  if (isPlain && it !== "console" && !/^[$%] /m.test(code)) {
    if (isTrace(code)) return "trace";
    if (isLog(code, /^logs?$/.test(it))) return "log";
  }
  return /^(?:sh|bash|zsh|shell|console|shellsession|shell-session|terminal)$/.test(it) ? "shell" : null;
}

// Changes

export interface FileDiff {
  path: string;
  hunks: Servo.Hunk[];
  added: number;
  removed: number;
  /** What happened to a file of which no line changed, such as another name. */
  note?: string;
}
/** Lines of a change that say nothing that isn't said elsewhere. */
const ABOUT = /^(?:index |similarity index |dissimilarity index |new file mode |deleted file mode |copy from |Index: |=+$|\\ )/;
const pathIn = (text: string) => {
  const it = text.replace(/\t.*$/, "").trim().replace(/^"(.*)"$/, "$1");
  return it === "/dev/null" ? null : it.replace(/^[ab]\//, "");
};
/** The files in `text` and what changes in each. None when there is a line that they would not show, or only some lines with signs before them. */
export function filesOf(text: string): FileDiff[] {
  const all: FileDiff[] = [];
  let hunk: Servo.Hunk | null = null;
  let before: string | null = null;
  // A line of a change can look like a name, such as a comment of SQL that is gone.
  let [left, right] = [0, 0];
  // A file without any line has no name but that in the first one.
  let named: { path: string; note: string } | null = null;
  const endsNamed = () => {
    if (named?.note) all.push({ path: named.path, hunks: [], added: 0, removed: 0, note: named.note });
    named = null;
  };
  const begins = (path: string) => {
    all.push({ path, hunks: [], added: 0, removed: 0 });
    hunk = null;
  };
  const lines = text.split("\n");
  for (const [n, line] of lines.entries()) {
    const file = all.at(-1);
    // Models count the lines of a change wrong, so that the next file begins within it.
    if (line.startsWith("diff --git ") || (line.startsWith("--- ") && /^\+\+\+ /.test(lines[n + 1] ?? "") && /^@@ /.test(lines[n + 2] ?? "@@ "))) [left, right, hunk] = [0, 0, null];
    if (hunk && file && (left > 0 || right > 0) && /^(?:[-+ \\]|$)/.test(line)) {
      if (line.startsWith("\\")) continue;
      const side = line.startsWith("+") ? "after" : line.startsWith("-") ? "before" : "both";
      if (side !== "after") left -= 1;
      if (side !== "before") right -= 1;
      if (side === "after") file.added += 1;
      if (side === "before") file.removed += 1;
      (hunk as Servo.Hunk).lines.push({ side, text: line.slice(1) });
      continue;
    }
    const at = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/.exec(line);
    if (at && file) {
      hunk = { before: Number(at[1]), after: Number(at[3]), lines: [], ...(at[5] ? { under: at[5] } : {}) };
      [left, right] = [Number(at[2] ?? 1), Number(at[4] ?? 1)];
      file.hunks.push(hunk);
      continue;
    }
    const note = /^(?:rename from (.+)|(?:old|new) mode \d+|Binary files .* differ)$/.exec(line);
    if (line.startsWith("--- ")) before = pathIn(line.slice(4));
    else if (line.startsWith("+++ ")) {
      named = null;
      begins(pathIn(line.slice(4)) ?? before ?? "");
    } else if (line.startsWith("diff --git ")) {
      endsNamed();
      named = { path: pathIn(/ "?b\/(.*)$/.exec(line)?.[1]?.replace(/"$/, "") ?? "") ?? "", note: "" };
    } else if (named && note) named.note ||= note[1] ? `Was ${note[1]}` : line.startsWith("Binary") ? "Not text" : "Other rights";
    else if (named && /^(?:rename|copy) to /.test(line)) named = { path: line.replace(/^\w+ to /, ""), note: named.note || "Copied" };
    else if (hunk && file && /^[-+ ]/.test(line)) {
      // The model counted wrong, which changes nothing about what it wrote.
      left = right = 1;
      const side = line.startsWith("+") ? "after" : line.startsWith("-") ? "before" : "both";
      if (side !== "both") file[side === "after" ? "added" : "removed"] += 1;
      (hunk as Servo.Hunk).lines.push({ side, text: line.slice(1) });
      left = right = 0;
    } else if (line.trim() && !ABOUT.test(line)) return [];
  }
  endsNamed();
  return all.filter((it) => it.path && (it.hunks.length || it.note));
}

// Commands

export interface ShellLine {
  text: string;
  /** The sign before a command, or nothing where the block has only commands. */
  sign: string;
  isCommand: boolean;
}
const OPENERS = new Set(["for", "while", "until", "select", "if", "case", "{"]);
const CLOSERS = new Set(["done", "fi", "esac", "}"]);
/** Reads commands line by line, and knows whether the last one goes on: in a quote, in a text for a command, in a loop, or after a `|`. */
class Commands {
  private quote: string | null = null;
  private texts: { end: string; isIndented: boolean }[] = [];
  private loops = 0;
  private isJoined = false;
  /** Whether what comes next belongs to the line before, whatever it looks like. */
  get isInText() {
    return this.quote !== null || this.texts.length > 0;
  }
  get goesOn() {
    return this.isInText || this.loops > 0 || this.isJoined;
  }
  reads(line: string) {
    const [text] = this.texts;
    if (text && this.quote === null) {
      if ((text.isIndented ? line.replace(/^\t+/, "") : line) === text.end) this.texts.shift();
      return;
    }
    this.isJoined = false;
    let isFirst = true;
    for (let at = 0; at < line.length; at += 1) {
      const it = line[at]!;
      if (this.quote) {
        if (it === "\\" && this.quote !== "'") at += 1;
        else if (it === this.quote) this.quote = null;
        continue;
      }
      if (/\s/.test(it)) continue;
      if (it === "#" && (at === 0 || /\s/.test(line[at - 1]!))) return;
      if (it === "\\") {
        if (at === line.length - 1) this.isJoined = true;
        at += 1;
      } else if (it === "'" || it === '"' || it === "`") this.quote = it;
      else if (line.startsWith("<<", at) && line[at + 2] !== "<" && line[at - 1] !== "<") {
        const [whole, dash, , end] = /^<<(-?)\s*(['"]?)([\w.-]+)\2/.exec(line.slice(at, at + 200)) ?? [];
        if (whole) {
          this.texts.push({ end: end!, isIndented: !!dash });
          at += whole.length - 1;
        }
      } else if (";|&(".includes(it)) {
        this.isJoined = it === "|" || (it === "&" && line[at - 1] === "&");
        isFirst = true;
        continue;
      } else if (isFirst) {
        const word = /^(?:[\w-]+|[{}])(?![^\s;)])/.exec(line.slice(at, at + 40))?.[0] ?? "";
        if (OPENERS.has(word)) this.loops += 1;
        else if (CLOSERS.has(word)) this.loops = Math.max(0, this.loops - 1);
        isFirst = /^(?:do|then|else|elif|if|while|until|\{|!|time)$/.test(word);
        this.isJoined = false;
        at += Math.max(0, word.length - 1);
        continue;
      }
      if (it !== "\\") this.isJoined = false;
    }
  }
}

/** The lines of a block of commands. Where some have a `$` before them, the others are what those printed, or go on with the command. */
export function shellOf(code: string): ShellLine[] {
  const lines = code.split("\n");
  if (!lines.some((it) => /^[$%] /.test(it))) return lines.map((text) => ({ text, sign: "", isCommand: true }));
  const all = lines.map((line): ShellLine => {
    const sign = /^[$%] /.exec(line)?.[0] ?? "";
    return { text: line.slice(sign.length), sign, isCommand: !!sign };
  });
  for (let n = 0; n < all.length; n += 1) {
    if (!all[n]!.isCommand) continue;
    const reads = new Commands();
    reads.reads(all[n]!.text);
    let to = n + 1;
    while (reads.goesOn && to < all.length && !all[to]!.sign) reads.reads(lines[to++]!.replace(/^> ?/, ""));
    // One that never ends is a sign that is missing, and not all that comes after it.
    if (reads.goesOn) continue;
    for (n += 1; n < to; n += 1) {
      const sign = /^> ?/.exec(lines[n]!)?.[0] ?? "";
      all[n] = { text: lines[n]!.slice(sign.length), sign, isCommand: true };
    }
    n -= 1;
  }
  return all;
}
/** Only the commands, without the signs before them and what they printed. */
export const commandsIn = (code: string): string =>
  shellOf(code).filter((it) => it.isCommand).map((it) => it.text).join("\n");
/** Them as they go into a terminal, or nothing when it is a script for a file. A shell may take a line with a comment for a command. */
export function forTerminal(code: string): string | null {
  const commands = commandsIn(code);
  if (commands.startsWith("#!")) return null;
  const reads = new Commands();
  const kept = commands.split("\n").filter((line) => {
    if (!reads.isInText && /^\s*(?:#|$)/.test(line)) return false;
    reads.reads(line);
    return true;
  });
  return kept.join("\n").trim() || null;
}

// Where a program failed

const PYTHON = /^Traceback \(most recent call last\)/m;
const PYTHON_FRAME = /^\s+File "([^"]+)", line (\d+)(.*)$/;
const CALLED = /^\s+at .*[\w)\]>]/;
const GO = /^(?:panic: |fatal error: |goroutine \d+ \[)/m;
export function isTrace(code: string): boolean {
  if (PYTHON.test(code) || /^thread '.*' (?:\(\d+\) )?panicked at /m.test(code) || (GO.test(code) && /^\t\S+:\d+/m.test(code))) return true;
  return (code.match(/^[ \t]+at .*(?::\d+\)?|\((?:Native Method|Unknown Source|native|<anonymous>)\))$/gm)?.length ?? 0) > 1;
}

/** A place in a file, or other words of a line. */
export interface Part {
  text: string;
  isPlace?: boolean;
}
export interface TraceLine {
  parts: Part[];
  /** What went wrong, and not where. */
  isError: boolean;
  /** Code that is not of the project. */
  isOutside: boolean;
  /** Whether it goes on with the call of the line before. */
  isMore: boolean;
}
const LIBRARY = new RegExp([
  "node_modules/", "\\bnode:", "\\(?internal/", "site-packages/", "dist-packages/", "/lib/python\\d", "<frozen ", "/rustc/", "\\.cargo/registry/", "\\.rustup/",
  "/usr/(?:local/)?(?:lib|go)/", "/go/pkg/mod/", "/Cellar/", "\\.framework/", "^\\s+at (?:java|javax|jdk|sun|kotlin|scala|org\\.junit|org\\.springframework|org\\.apache|java\\.base/)[./]",
  "^\\s*\\d+: (?:\\S+ - )?<?(?:std|core|alloc|tokio|test|rust_\\w+|__\\w+|_\\w+)(?:::|$|\\s)",
].join("|"));
/** So much of a line is searched for a place. */
const SEARCHED = 1_000;
const PLACE = /((?:file:\/\/)?(?:[A-Za-z]:)?[\w./@~+-]*[\w@-]\.[A-Za-z]\w{0,9}):(\d+)(?::\d+)?/;

/** The lines of a trace, with the files that they name. */
export function traceOf(code: string): TraceLine[] {
  const isPython = PYTHON.test(code);
  const isGo = !isPython && GO.test(code);
  const lines = code.split("\n");
  let isIn = false;
  const all = lines.map((text, n): TraceLine => {
    const frame = PYTHON_FRAME.exec(text);
    if (frame) {
      isIn = true;
      const [, path, line, rest] = frame;
      return { parts: [{ text: /^\s+/.exec(text)![0] }, { text: `${path}:${line}`, isPlace: true }, { text: rest! }], isError: false, isOutside: LIBRARY.test(path!), isMore: false };
    }
    const isIndented = /^\s/.test(text);
    const isNext = (next: RegExp) => next.test(lines[n + 1] ?? "");
    const isMore = isIndented && (isPython ? isIn : isGo ? /^\t/.test(text) && /\)$/.test(lines[n - 1] ?? "") : /^\s+at /.test(text) && /^\s*\d+: /.test(lines[n - 1] ?? ""));
    const isCall = isMore || CALLED.test(text) || /^\s*\d+: /.test(text) || (isGo && isNext(/^\t\S+:\d+/));
    if (!isIndented) isIn = false;
    const isError = !isCall && !!text.trim() && (isPython
      ? !isIndented && /^[\w.]+(?::|$)/.test(text) && !/^(?:Traceback|During|The above)/.test(text)
      : isGo ? /^(?:panic|fatal error): /.test(text)
      : /panicked at /.test(text) || /(?:Error|Exception|Throwable)\b/.test(text));
    const place = isPython ? null : PLACE.exec(text.slice(0, SEARCHED));
    const parts = place
      ? [{ text: text.slice(0, place.index) }, { text: place[0].replace(/^file:\/\//, ""), isPlace: true }, { text: text.slice(place.index + place[0].length) }]
      : [{ text }];
    return { parts, isError, isOutside: isCall && LIBRARY.test(text), isMore };
  });
  // A call and where it is stand on two lines, and belong together.
  for (let n = 1, first = 0; n < all.length; n += 1) {
    if (!all[n]!.isMore) {
      first = n;
      continue;
    }
    const isOutside = all[first]!.isOutside || (!isPython && all[n]!.isOutside);
    all[first]!.isOutside = all[n]!.isOutside = isOutside;
  }
  return all;
}

/** Calls in libraries one after another, from a line to before another. One alone is not worth a fold. */
export function libraryRuns(lines: TraceLine[]): { from: number; to: number; count: number }[] {
  const all: { from: number; to: number; count: number }[] = [];
  for (let from = 0; from < lines.length; from += 1) {
    let to = from;
    while (lines[to]?.isOutside) to += 1;
    const count = lines.slice(from, to).filter((it) => !it.isMore).length;
    if (count > 1) all.push({ from, to, count });
    from = Math.max(from, to);
  }
  return all;
}

export type Level = "error" | "warning" | "info" | "debug";
const LEVEL = /\b(?:FATAL|CRITICAL|PANIC|ERROR|ERR|WARNING|WARN|INFO|NOTICE|DEBUG|TRACE)\b|(?<=\[)(?:fatal|critical|error|warning|warn|info|notice|debug|trace)(?=\])|(?<=\blevel=)"?(?:fatal|error|warning|warn|info|debug|trace)\b/;
/** The log of a system has no levels, and says it in words. */
const SAYS = /\b(?:errors?|fail(?:ed|ure|s)?|fatal|panic|denied|refused|segfault|critical|warn(?:ing)?)\b/i;
const LEVELS: [RegExp, Level][] = [[/^(?:fatal|critical|panic|err|fail|denied|refused|segfault)/i, "error"], [/^warn/i, "warning"], [/^(?:info|notice)/i, "info"], [/./, "debug"]];
/** How bad a line of a log says that it is, and where it says so. */
export function levelIn(line: string, isSystem = false): { level: Level; from: number; to: number } | null {
  const it = LEVEL.exec(line.slice(0, 120)) ?? (isSystem ? SAYS.exec(line.slice(0, 400)) : null);
  if (!it) return null;
  const word = it[0].replace(/^"/, "");
  return { level: LEVELS.find(([is]) => is.test(word))![1], from: it.index + it[0].length - word.length, to: it.index + it[0].length };
}
/** Whether two lines or more begin with a level, or with a time or a name before it. Words in a sentence can look like one. */
function isLog(code: string, isNamed: boolean): boolean {
  let count = 0;
  for (const line of code.split("\n")) {
    const from = levelIn(line)?.from ?? 99;
    if (from < 48 && (isNamed || /^[^A-Za-z]*$|\d|[|\]:]\s*$/.test(line.slice(0, from)))) count += 1;
  }
  return count > 1;
}

// Values in a table

/** A larger table is slow to draw. */
const CELLS = 10_000;
/** The rows of values with a sign between them, each as long as the first. None when there are too many. */
export function rowsOf(code: string, language = "csv"): string[][] {
  const first = code.split("\n", 1)[0]!;
  const by = language.toLowerCase() === "tsv" || first.includes("\t") ? "\t" : first.includes(";") && !first.includes(",") ? ";" : ",";
  const all: string[][] = [];
  let row: string[] = [];
  let cell = "";
  let isQuoted = false;
  const text = code.replace(/\r\n?/g, "\n");
  const ends = () => {
    row.push(cell);
    if (row.length > 1 || row[0]!.trim()) all.push(row);
    [row, cell] = [[], ""];
  };
  for (let at = 0; at < text.length; at += 1) {
    const it = text[at]!;
    if (isQuoted) {
      if (it !== '"') cell += it;
      else if (text[at + 1] === '"') cell += text[(at += 1)];
      else isQuoted = false;
    } else if (it === '"' && !cell.trim()) [isQuoted, cell] = [true, ""];
    else if (it === by) {
      row.push(cell);
      cell = "";
    } else if (it === "\n") ends();
    else cell += it;
  }
  ends();
  const size = all[0]?.length ?? 0;
  // Each row gets as many cells as the first, which can be far more than were written.
  if (size < 2 || size * all.length > CELLS) return [];
  return all.map((it) => Array.from({ length: Math.max(size, it.length) }, (_, n) => (it[n] ?? "").trim()));
}

// Calls over HTTP

export interface Message {
  /** What is asked for, or how it went. */
  asks: { method: string; to: string; version: string } | null;
  answers: { status: string; says: string; version: string } | null;
  headers: { name: string; value: string }[];
  body: string;
  isData: boolean;
}
const ASKS = /^(GET|HEAD|POST|PUT|PATCH|DELETE|OPTIONS|CONNECT|TRACE|QUERY) (\S+)(?: (HTTP\/[\d.]+))?\s*$/;
const ANSWERS = /^(HTTP\/[\d.]+) (\d{3})(?: (.*))?$/;
/** The parts of a mail, each with headers of its own. */
function mailOf(code: string): Message[] {
  const marks = new Set([...code.matchAll(/\bboundary=(?:"([^"\n]+)"|([^\s;]+))/gi)].map((it) => `--${it[1] ?? it[2]}`));
  const parts: string[][] = [[]];
  for (const line of code.replace(/\r/g, "").split("\n")) {
    if (marks.has(line.trimEnd().replace(/--$/, "")) || marks.has(line.trimEnd())) parts.push([]);
    else parts.at(-1)!.push(line);
  }
  return parts.flatMap((lines, n) => {
    const first = lines.findIndex((it) => it.trim());
    if (first < 0) return [];
    const end = lines.findIndex((it, n) => n > first && !it.trim());
    // An empty line right after a boundary says that there are no headers. A mailbox has a line of its own before them.
    const isHead = (n === 0 || first === 0) && /^[\w-]+:|^From \S[^\n]*\n[\w-]+:/.test(lines.slice(first, first + 2).join("\n"));
    const head = isHead ? lines.slice(first, end < 0 ? lines.length : end) : [];
    return [{
      asks: null, answers: null, isData: false, body: (isHead ? (end < 0 ? [] : lines.slice(end + 1)) : lines.slice(first)).join("\n").trimEnd(),
      headers: head.map((line) => {
        const [, name, value] = /^([\w-]+:)(.*)$/.exec(line) ?? [];
        return name ? { name, value: value! } : { name: "", value: line };
      }),
    }];
  });
}

/** The requests and answers in `code`, in their order, or the parts of a mail. */
export function messagesOf(code: string, language = "http"): Message[] {
  if (!/^https?$/i.test(language)) return mailOf(code);
  const all: Message[] = [];
  let part: "headers" | "body" = "body";
  for (const line of code.replace(/\r/g, "").split("\n")) {
    const [asks, answers] = [ASKS.exec(line), ANSWERS.exec(line)];
    const now = all.at(-1);
    if (asks || answers) {
      all.push({
        asks: asks && { method: asks[1]!, to: asks[2]!, version: asks[3] ?? "" }, answers: answers && { status: answers[2]!, says: answers[3] ?? "", version: answers[1]! },
        headers: [], body: "", isData: false,
      });
      part = "headers";
    } else if (!now) {
      if (line.trim()) all.push({ asks: null, answers: null, headers: [], body: line, isData: false });
    } else if (part === "headers" && !line.trim()) part = "body";
    else if (part === "headers") {
      const [, name, value] = /^([\w-]+:)(.*)$/.exec(line) ?? [];
      now.headers.push(name ? { name, value: value! } : { name: "", value: line });
    } else now.body += `${now.body && "\n"}${line}`;
  }
  return all.map((it) => {
    const body = it.body.replace(/^\n+/, "").trimEnd();
    const isData = /^[[{]/.test(body);
    return { ...it, body: isData ? spread(body, "json") : body, isData };
  });
}

// Folders

export interface Leaf {
  name: string;
  /** The names from the top to this one, without that of the top. */
  path: string;
  note: string;
  depth: number;
  isFolder: boolean;
}
export interface Folders {
  /** What the top is called, where it has a line. */
  top: string | null;
  leaves: Leaf[];
}
const isEnd = (line: string) => !line.trim() || /^\d+ director(?:y|ies)(?:, \d+ files?)?$/.test(line.trim());
function isTree(code: string): boolean {
  const lines = code.split("\n").filter((it) => !isEnd(it));
  const rest = lines.slice(TREE.test(lines[0] ?? "") ? 0 : 1);
  return rest.length > 1 && rest.every((it) => TREE.test(it) || /^[│|\s\u00a0]+$/.test(it));
}
export function foldersOf(code: string): Folders {
  const lines = code.split("\n").filter((it) => !isEnd(it) && !/^[│|├└─`+\s\u00a0-]+$/.test(it));
  const top = lines.length && !TREE.test(lines[0]!) ? lines[0]! : null;
  const names: string[] = [];
  const own = (text: string) => {
    const [, name = "", marked, apart] = /^(.*?)(?:\s+(?:#|\/\/|←|<-+|—|–)\s*(.*)|\s{2,}(\S.*))?$/s.exec(text.trim()) ?? [];
    return { name, note: marked ?? apart ?? "" };
  };
  const leaves = lines.map((line, n): Leaf => {
    const isTop = n === 0 && top !== null;
    const lead = isTop ? "" : /^[│|├└─`+\s\u00a0-]*/.exec(line)![0];
    const depth = isTop ? 0 : Math.max(1, Math.round(lead.length / 4));
    const { name, note } = own(line.slice(lead.length));
    names.length = depth;
    names[depth] = name.replace(/\/$/, "");
    return { name: names[depth]!, path: names.slice(1).filter(Boolean).join("/"), note, depth: top === null ? depth - 1 : depth, isFolder: isTop || name.endsWith("/") };
  });
  return {
    top: top === null ? null : leaves[0]!.name,
    leaves: leaves.map((it, n) => ({ ...it, isFolder: it.isFolder || (leaves[n + 1]?.depth ?? 0) > it.depth })),
  };
}

// What is read as a page or a picture

/** Whether a page is worth a look before its code: a whole one, and one that does nothing by itself. */
export const isCalmPage = (code: string): boolean =>
  /<!doctype html|<html[\s>]|<style[\s>]/i.test(code) && !/<script|\son\w+\s*=|javascript:|<iframe|<object|<embed|http-equiv/i.test(code);

/** The words of a block as it is drawn, in their order, for the search. Without its kind it is only its lines. */
export function wordsIn({ lang, value }: Pick<Code, "lang" | "value">, language: string | null, apart: string): string {
  if (isFormulaFence({ lang, value })) return "";
  switch (kindOf(value, language)) {
    case "data": return spread(value, language!);
    case "diff": return filesOf(value).map((it) => [it.path, it.note ?? "", ...it.hunks.flatMap((hunk) => [hunk.under ?? "", ...hunk.lines.map((line) => line.text)])].join(apart)).join(apart);
    case "shell": return shellOf(value).map((it) => it.text).join("\n");
    case "trace": return traceOf(value).map((it) => it.parts.map((part) => part.text).join("")).join("\n");
    case "table": return rowsOf(value, language!).flat().join(apart);
    case "secret": return secretsOf(value, language?.toLowerCase() ?? "").map((it) => it.filter((one) => !one.isHidden).map((one) => one.text).join("")).join("\n");
    case "http": return messagesOf(value, language!).map((it) => [
      it.asks ? [it.asks.method, it.asks.to, it.asks.version].filter(Boolean).join(" ") : "",
      it.answers ? [it.answers.status, it.answers.says, it.answers.version].filter(Boolean).join(" ") : "",
      ...it.headers.map((one) => one.name + one.value), it.body,
    ].join(apart)).join(apart);
    case "tree": return foldersOf(value).leaves.map((it) => `${it.name}${apart}${it.note}`).join(apart);
    default: return value;
  }
}
