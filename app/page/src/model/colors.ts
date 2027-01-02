import hljs from "./grammars";
import { type Kind, kindOf } from "./code-kinds";

/** A stretch of code in one color, by the variable that has it. */
export interface Colored {
  text: string;
  color: string | null;
  /** The color that its text names. */
  swatch?: string;
}

const COLORS: Record<Kind, string> = {
  keyword: "--kk", string: "--ks", function: "--kf", variable: "--kv", comment: "--kc", delimiter: "--kp", type: "--kt", constant: "--kn", special: "--kx", quiet: "--kq",
  error: "--ke",
};
/** How a stretch of code in `color` is drawn. Words of the language lean, as in the terminal. */
export const inked = (color: string | null): { color?: string; fontStyle?: "italic" } =>
  color ? { color: `var(${color})`, ...(color === "--kk" ? { fontStyle: "italic" } : {}) } : {};

const ENTITIES: Record<string, string> = {
  "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": '"', "&#x27;": "'",
};
/** Longer code would hold up the page. */
const MOST = 60_000;
/** No code has this, and some languages take seconds for it. */
const ENDLESS = /\s{500}|\w{3000}/;
const MARKDOWN = new Set(["markdown", "md", "mkdown", "mkd"]);

/** The lines of `code` in colors. The highlighter's markup is read here and never becomes HTML. */
export function colored(code: string, language: string | null | undefined): Colored[][] {
  const name = language?.toLowerCase();
  if (!name || code.length > MOST || ENDLESS.test(code) || !hljs.getLanguage(name)) return linesOf([{ text: code, color: null }]);
  // The highlighter takes the line under a file's settings for one that makes a heading of them.
  const settings = MARKDOWN.has(name) ? /^---[ \t]*\n([\s\S]*?\n)?---[ \t]*(?=\n|$)/u.exec(code)?.[0] : undefined;
  if (settings) return linesOf([...partsOf(settings, "yaml"), ...partsOf(code.slice(settings.length), name)]);
  return linesOf(partsOf(code, name));
}

/** What only holds other things, and says nothing of them. */
const HOLDERS = new Set(["function", "function.dispatch", "class", "params", "tag", "property"]);
/** What is one thing with all that is in it, and not read word by word. */
const WHOLE = new Set([
  "keyword", "string", "char.escape", "number", "literal", "symbol", "built_in", "type", "title", "title.function", "title.function.invoke", "title.class",
  "title.class.inherited", "attr", "attribute", "name", "variable", "variable.language", "variable.constant", "operator", "bullet", "selector-tag",
]);
/** Words, signs, and the spaces between them. Brackets of a list's type are one sign. */
const PIECE = /\s+|\$\{|[\p{L}\p{N}_$]+|\[\]|->|=>|--|\?\?|\?\.|[^\s\p{L}\p{N}_$]/gu;
/** Languages that are mostly words for people. Theirs have the color of text. */
const PROSE = new Set(["Markdown", "HTML, XML"]);
const PROSE_KINDS: Record<string, Kind> = {
  section: "type", bullet: "delimiter", code: "variable", link: "variable", string: "type", emphasis: "variable", strong: "variable", symbol: "variable",
};
/** How much of a line around a word says what it is. Some files are one long line. */
const NEAR = 200;
const DIFF: Record<string, Kind> = { addition: "variable", deletion: "error", meta: "type", comment: "quiet" };
const SCRIPTS = new Set(["JavaScript", "TypeScript", "TSX"]);

function partsOf(code: string, language: string): Colored[] {
  const { value } = hljs.highlight(code, { language, ignoreIllegals: true });
  const outer = language === "tsx" ? "TSX" : hljs.getLanguage(language)!.name;
  const parts: Colored[] = [];
  const put = (text: string, kind: Kind | null) => {
    const color = kind && COLORS[kind];
    const last = parts.at(-1);
    // A space has no color, so it goes along with what is before it.
    if (last && (last.color === color || !text.trim())) last.text += text;
    else parts.push({ text, color });
  };
  const open: string[] = [];
  let at = 0;
  // The line that is read: where it begins, and where it ends.
  let [start, next] = [0, code.indexOf("\n")];
  for (const [token] of value.matchAll(/<span class="[^"]*">|<\/span>|[^<]+/g)) {
    if (token === "</span>") open.pop();
    else if (token.startsWith("<")) open.push(token.slice(13, -2).split(" ").map((it) => it.replace(/^hljs-|_+$/g, "")).join("."));
    else {
      const text = token.replace(/&(?:amp|lt|gt|quot|#x27);/g, (it) => ENTITIES[it]!);
      read(text);
      at += text.length;
    }
  }
  return parts;

  function read(text: string) {
    const inner = open.slice(open.lastIndexOf("subst") + 1);
    // Such as the script of a page, or the tags in a script.
    const within = inner.findLast((it) => it.startsWith("language-"))?.slice(9);
    const isPage = within === "xml";
    const name = within && !isPage && outer !== "Markdown" ? hljs.getLanguage(within)?.name ?? outer : outer;
    const found = inner.findLast((it) => !HOLDERS.has(it) && !it.startsWith("language-")) ?? "";
    const isScript = SCRIPTS.has(name);
    if (name === "Diff") return put(text, DIFF[found] ?? null);
    if (inner.includes("comment")) return put(text, "comment");
    if (name === "YAML" && found === "attr" && text.endsWith(":")) {
      put(text.slice(0, -1), "variable");
      return put(":", "delimiter");
    }
    if (name === "YAML" && found === "string" && !/^["']/.test(text)) return put(text, "variable");
    if (name === "Python" && inner[0] === "meta") return put(text, "quiet");
    if (found === "regexp" && isScript) {
      const [, body, flags] = /^\/(.*)\/(\w*)$/s.exec(text) ?? [];
      if (body === undefined) return put(text, "type");
      put("/", "delimiter");
      put(body, "type");
      put("/", "delimiter");
      return flags && put(flags, name === "TypeScript" ? "keyword" : "type");
    }
    const isTag = inner.includes("tag");
    if (name === "Markdown") return put(text, PROSE_KINDS[found] ?? null);
    if (isPage || PROSE.has(name)) {
      if (!isTag && !found.startsWith("meta") && found !== "keyword" && !(isPage && /[{}]/.test(text))) return put(text, found === "symbol" ? "variable" : null);
      if (isTag && found === "name") return put(text, isPage ? "function" : "variable");
      if (isPage && isTag && !text.startsWith("{") && /^[<>/\s]+$/.test(text)) return put(text, null);
    }
    // The value of an attribute in braces is code, though the highlighter takes it for a string.
    const isString = /^(?:string|regexp|char\.escape)$/.test(found) || (inner.includes("string") && found === "variable");
    if (isString && !(isTag && text.startsWith("{"))) return put(text, "string");
    if (name === "Bash" && found === "variable") {
      put("$", "delimiter");
      return put(text.slice(1), "variable");
    }
    const isInner = open.at(-1) === "subst";
    if (isInner && text.startsWith("$") && !text.startsWith("${")) return put(text, "string");
    let from = at;
    for (const piece of WHOLE.has(found) && !isString ? [text] : text.match(PIECE) ?? []) {
      if (!piece.trim()) put(piece, null);
      else if (isInner && /^(?:\$?\{|\})$/.test(piece)) put(piece, BRACES[name] ?? "delimiter");
      else {
        const to = from + piece.length;
        while (next >= 0 && next < from) [start, next] = [next + 1, code.indexOf("\n", next + 1)];
        const [left, right] = [Math.max(start, from - NEAR), Math.min(next < 0 ? code.length : Math.max(next, to), to + NEAR)];
        put(piece, kindOf(name, { text: piece, found: isString ? "" : found, line: code.slice(left, right), from: from - left, to: to - left }));
      }
      from += piece.length;
    }
  }
}

/** The signs around code in a string. */
const BRACES: Record<string, Kind> = { JavaScript: "type", Python: "type", TypeScript: "special", TSX: "special" };

function linesOf(parts: Colored[]): Colored[][] {
  const lines: Colored[][] = [[]];
  for (const { text, color } of parts) {
    text.split("\n").forEach((part, at) => {
      if (at) lines.push([]);
      if (part) lines.at(-1)!.push({ text: part, color });
    });
  }
  return lines;
}
