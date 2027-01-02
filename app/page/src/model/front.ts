/** What stands between two lines of `---` at the top of a Markdown file, which says something of the file itself. */

export type Value =
  | { is: "text"; text: string }
  | { is: "list"; items: string[] }
  /** One with parts of its own, as it was written. */
  | { is: "source"; text: string };

export interface Front {
  /** Nothing when it has a line that is no property. It is then shown as it was written. */
  rows: { name: string; value: Value }[] | null;
  source: string;
  /** How many lines of the file it takes, with those around it. */
  lines: number;
}

/** More than anybody writes there. Anything longer is no front matter. */
const LINES_MOST = 400;
const NAME = /^("(?:[^"\\]|\\.)*"|'(?:[^']|'')*'|[^\s#\-[\]{},&*!|>'"%@`:][^:]*|-[^\s:][^:]*):(?:[ \t]+(.*))?$/;
/** What a value begins with when more than one line or plain word is in it. */
const PARTS = /^(?:[{&*!]|\[[^[\]{}]*[[\]{}].*\]$)/;

/** The front matter of `text`, and nothing where it only begins with a rule. */
export function frontOf(text: string): Front | null {
  if (!/^\uFEFF?---[ \t]*\r?\n/.test(text)) return null;
  const lines = text.split(/\r?\n/, LINES_MOST + 2);
  const end = lines.findIndex((it, n) => n > 0 && /^(?:---|\.\.\.)[ \t]*$/.test(it));
  // Words after an empty line stand between two rules.
  if (end < 0 || !lines[1]!.trim()) return null;
  const inner = lines.slice(1, end);
  const rows = rowsOf(inner);
  // Two rules with words between them are not meant as this.
  if (rows ? !rows.length : !inner.some((it) => NAME.test(it))) return null;
  return { rows, source: inner.join("\n"), lines: end + 1 };
}

/** `text` without its front matter. Every line and letter after that stays where it was. */
export const withoutFront = (text: string, front: Front | null): string => {
  if (!front) return text;
  let at = 0;
  for (let n = 0; n < front.lines && at >= 0; n += 1) at = text.indexOf("\n", at) + 1 || text.length;
  return text.slice(0, at).replace(/[^\n]/g, " ") + text.slice(at);
};

const isNothing = (line: string) => /^\s*(?:#.*)?$/.test(line);

function rowsOf(lines: string[]): Front["rows"] {
  const rows: { name: string; value: Value }[] = [];
  let at = 0;
  while (at < lines.length) {
    const line = lines[at]!;
    at += 1;
    if (isNothing(line)) continue;
    const found = NAME.exec(line);
    if (!found) return null;
    const from = at;
    // The items of a list may stand right under its name.
    while (at < lines.length && (/^(?:\s|-(?:\s|$))/.test(lines[at]!) || !lines[at])) at += 1;
    rows.push({ name: bare(found[1]!.trim()), value: valueOf(found[2]?.trim() ?? "", lines.slice(from, at)) });
  }
  return rows;
}

function valueOf(first: string, rest: string[]): Value {
  const block = /^([|>])[+-]?\d?[+-]?(?:\s+#.*)?$/.exec(first);
  if (block) {
    const own = level(rest).join("\n").trim();
    return { is: "text", text: block[1] === "|" ? own : own.replace(/([^\n])\n(?=[^\s])/g, "$1 ") };
  }
  const more = rest.filter((it) => !isNothing(it));
  const head = first.startsWith("#") ? "" : first;
  if (!head) {
    if (!more.length) return { is: "text", text: "" };
    const items = more.map((it) => /^\s*-(?:\s+(.*))?$/.exec(it)?.[1]?.trim() ?? null);
    const isFlat = items.every((it) => it !== null && !PARTS.test(it) && !/^[-|>[]/.test(it) && !NAME.test(it));
    if (isFlat) return { is: "list", items: items.map((it) => bare(it!)) };
    if (more.every((it) => !/^\s*-(?:\s|$)/.test(it) && !NAME.test(it.trim()))) return { is: "text", text: bare(more.map((it) => it.trim()).join(" ")) };
    return { is: "source", text: level(rest).join("\n").trimEnd() };
  }
  const whole = [head, ...more.map((it) => it.trim())].join(" ");
  const list = /^\[(.*)\]\s*(?:#.*)?$/.exec(whole);
  if (list && !PARTS.test(whole)) return { is: "list", items: (list[1]!.match(/"(?:[^"\\]|\\.)*"|'(?:[^']|'')*'|[^\s,][^,]*/g) ?? []).map((it) => bare(it.trim())).filter(Boolean) };
  if (PARTS.test(head) || head.startsWith("[")) return { is: "source", text: [head, ...level(rest)].join("\n").trimEnd() };
  return { is: "text", text: bare(whole) };
}

/** Lines without the indent that all of them have. */
function level(lines: string[]): string[] {
  const least = Math.min(...lines.filter((it) => it.trim()).map((it) => /^\s*/.exec(it)![0].length));
  return lines.map((it) => it.slice(Number.isFinite(least) ? least : 0));
}

/** A word without its quotes, or without the comment after it. */
function bare(text: string): string {
  const quoted = /^(?:"((?:[^"\\]|\\.)*)"|'((?:[^']|'')*)')\s*(?:#.*)?$/.exec(text);
  if (quoted?.[1] !== undefined) return quoted[1].replace(/\\(["\\/])/g, "$1").replace(/\\[nt]/g, " ");
  if (quoted) return quoted[2]!.replaceAll("''", "'");
  return text.replace(/\s#.*$/, "").trimEnd();
}
