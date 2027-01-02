/** The parts of JSON and YAML that open and close, found in the text as it was written. */
export interface Fold {
  /** The line that stays, from 0, and the last one that goes. */
  from: number;
  to: number;
  /** How many other parts it is in. The braces around all of JSON are 0, a name at the top of YAML is 1. */
  depth: number;
  /** What is in it, in words. */
  says: string;
  /** Whether the last line is drawn behind the first, since it closes it. */
  closes: boolean;
}
/** So many levels of names show at first. */
export const LEVELS = 3;

const many = (count: number, one: string, more: string) => `${count.toLocaleString()} ${count === 1 ? one : more}`;
const JSONS = new Set(["json", "jsonc", "json5"]);
/** Others that have braces around what belongs together, with names before them. */
const BRACES = new Set(["hcl", "terraform", "tf", "tfvars", "opentofu", "nginx", "bibtex", "bib", "biblatex"]);
const YAMLS = new Set(["yaml", "yml"]);
export const isData = (language: string | null) => JSONS.has(language?.toLowerCase() ?? "") || YAMLS.has(language?.toLowerCase() ?? "") || BRACES.has(language?.toLowerCase() ?? "");

export function foldsOf(code: string, language: string): Fold[] {
  const name = language.toLowerCase();
  return JSONS.has(name) ? ofBrackets(code) : BRACES.has(name) ? ofBraces(code, name) : ofIndents(code);
}

/** What is in braces over lines, in a language with comments after a `#`, or between the entries of BibTeX after a `%`. */
function ofBraces(code: string, language: string): Fold[] {
  const all: Fold[] = [];
  const open: number[] = [];
  let line = 0;
  const parts = /^bib/.test(language) ? /\\[^]|%|[{}]|\n/g
    : language === "nginx" ? /\\[^]|"(?:[^"\\]|\\[^])*"|'(?:[^'\\]|\\[^])*'|(?<!\S)#[^\n]*|[{}]|\n/g
    : /<<-?[ \t]*(\w+)[^]{0,4000}?\n[ \t]*\1(?!\w)|\\[^]|"(?:[^"\\\n]|\\.)*"|\/\*(?:[^]*?\*\/|[^]*$)|(?:#|\/\/)[^\n]*|[{}[\]]|\n/g;
  const ends = (to: number, closes: boolean) => {
    const from = open.pop()!;
    if (to > from) all.push({ from, to, depth: open.length + 1, closes, says: many(Math.max(1, to - from - (closes ? 1 : 0)), "line", "lines") });
  };
  for (let found = parts.exec(code); found; found = parts.exec(code)) {
    const [it] = found;
    if (it === "%") {
      const end = open.length ? -1 : code.indexOf("\n", found.index);
      if (end > 0) parts.lastIndex = end;
    } else if (it === "{" || it === "[") open.push(line);
    else if (it === "}" || it === "]") open.length && ends(line, true);
    else for (let at = it.indexOf("\n"); at >= 0; at = it.indexOf("\n", at + 1)) line += 1;
  }
  while (open.length) ends(line, false);
  const begin = new Set(all.map((it) => it.from));
  return outermost(all.flatMap((it) => (!begin.has(it.to) ? [it] : it.to - 1 > it.from ? [{ ...it, to: it.to - 1, closes: false }] : [])));
}

function ofBrackets(code: string): Fold[] {
  const all: Fold[] = [];
  const open: { line: number; isList: boolean; count: number; isEmpty: boolean }[] = [];
  let line = 0;
  const ends = (to: number, closes: boolean) => {
    const it = open.pop()!;
    if (open.length) open.at(-1)!.isEmpty = false;
    const count = it.count + (it.isEmpty ? 0 : 1);
    // Two that begin on one line are one to open.
    if (to > it.line) all.push({ from: it.line, to, depth: open.length, closes, says: it.isList ? many(count, "item", "items") : many(count, "key", "keys") });
  };
  for (const [it] of code.matchAll(/"(?:[^"\\\n]|\\.)*"?|\/\/[^\n]*|\/\*[\s\S]*?(?:\*\/|$)|[^\s]|\n/g)) {
    if (it === "\n") line += 1;
    else if (it.startsWith("//")) continue;
    else if (it.startsWith("/*")) line += it.split("\n").length - 1;
    else if (it === "{" || it === "[") open.push({ line, isList: it === "[", count: 0, isEmpty: true });
    else if (it === "}" || it === "]") open.length && ends(line, true);
    else if (open.length) {
      const now = open.at(-1)!;
      if (it === ",") {
        now.count += 1;
        now.isEmpty = true;
      } else now.isEmpty = false;
    }
  }
  // It is still written.
  while (open.length) ends(line, false);
  // A line such as `}, {` stays, since it begins another one.
  const begin = new Set(all.map((it) => it.from));
  return outermost(all.flatMap((it) => (!begin.has(it.to) ? [it] : it.to - 1 > it.from ? [{ ...it, to: it.to - 1, closes: false }] : [])));
}

function ofIndents(code: string): Fold[] {
  const all: Fold[] = [];
  const lines = code.split("\n").map((text) => ({
    isBlank: /^\s*(?:#.*)?$/.test(text), at: /^ */.exec(text)![0].length, isItem: /^ *-(?: |$)/.test(text), isRule: /^(?:---|\.\.\.)/.test(text), isText: /[|>][+-]?\d?\s*(?:#.*)?$/.test(text),
  }));
  const open: { line: number; at: number; isItem: boolean; last: number; least: number; direct: number; first: number }[] = [];
  const ends = () => {
    const it = open.pop()!;
    if (it.last <= it.line) return;
    const count = it.direct + (it.isItem ? 1 : 0);
    const says = lines[it.line]!.isText ? many(it.last - it.line, "line", "lines") : lines[it.first]!.isItem ? many(it.direct, "item", "items") : many(count, "key", "keys");
    all.push({ from: it.line, to: it.last, depth: open.length + 1, closes: false, says });
  };
  lines.forEach((now, n) => {
    if (now.isBlank) return;
    // The items of a list can stand right under its name.
    while (open.length && (now.isRule || now.at < open.at(-1)!.at || (now.at === open.at(-1)!.at && !(now.isItem && !open.at(-1)!.isItem)))) ends();
    for (const it of open) {
      it.last = n;
      if (now.at < it.least) [it.least, it.direct, it.first] = [now.at, 0, n];
      if (now.at === it.least) it.direct += 1;
    }
    if (!now.isRule) open.push({ line: n, at: now.at, isItem: now.isItem, last: n, least: Infinity, direct: 0, first: n });
  });
  while (open.length) ends();
  return outermost(all);
}

function outermost(all: Fold[]): Fold[] {
  const by = new Map<number, Fold>();
  for (const it of all) {
    const was = by.get(it.from);
    if (!was || it.depth < was.depth) by.set(it.from, it);
  }
  return [...by.values()].sort((a, b) => a.from - b.from);
}

const isDeeper = (it: unknown, than: number): boolean => typeof it === "object" && it !== null && (than === 0 || Object.values(it).some((one) => isDeeper(one, than - 1)));

/** JSON in one long line, with a line for each name. Anything else stays as it is. */
export function spread(code: string, language: string): string {
  return language.toLowerCase() !== "json" || code.trim().includes("\n") || code.length < 80 ? code : apartIn(code) ?? code;
}
/** JSON with a line for each name. Nothing when it is none, or would become something else by that. */
export function apartIn(code: string): string | null {
  try {
    // Numbers that JavaScript can't hold would come out as others.
    const it = JSON.parse(code);
    // Each level adds to the indent of all that is in it.
    if (typeof it !== "object" || it === null || isDeeper(it, 40)) return null;
    return JSON.stringify(it) === code.replace(/"(?:[^"\\]|\\.)*"|\s+/g, (one) => (one.startsWith('"') ? one : "")) ? JSON.stringify(it, null, 2) : null;
  } catch {
    return null;
  }
}
