/**
 * What a piece of code is, as the terminal says it (plugins/tui/src/highlight.rs). The highlighter here knows other names for things than the one there, and
 * leaves most names of variables without any, so what it found is read anew, with the words around it. `test/code-colors/` holds both to the same answers.
 */
export type Kind = "keyword" | "string" | "function" | "variable" | "comment" | "delimiter" | "type" | "constant" | "special" | "quiet" | "error";

/** A word or a sign, where it stands, and what the highlighter calls it. */
interface Spot {
  text: string;
  found: string;
  line: string;
  from: number;
  to: number;
}
type Rule = (it: Spot) => Kind | null | undefined;

const words = (text: string) => new Set(text.split(" "));
const isWord = (text: string) => /^[\p{L}\p{N}_$]/u.test(text);
const isUpper = (text: string) => /^\p{Lu}/u.test(text);
const before = ({ line, from }: Spot) => line.slice(0, from);
const after = ({ line, to }: Spot) => line.slice(to);
const isCalled = (it: Spot) => /^\s*(?:<[\w\s,.[\]|<>]*>)?\(/.test(after(it));

const SCRIPT_TYPES = words("console document window process global globalThis JSON null undefined this");
const SCRIPT_KEYWORDS = words("keyof infer is satisfies asserts unique of");
/** In a plain script these are signs, like `===`. */
const SCRIPT_SIGNS = words("typeof instanceof delete");
/** An arrow function that a name is given to. */
const ARROW = /^\s*=\s*(?:async\s*)?(?:\([^()]*\)(?:\s*:[^=;]+)?|[\w$]+)\s*=>/;

function script(isTyped: boolean, isPage: boolean): Rule {
  const own: Kind = isTyped ? "keyword" : "type";
  return (it) => {
    const { text, found } = it;
    if (!isWord(text)) {
      if (!/[?:]/.test(text)) return undefined;
      if (text === "?" && (isTyped || isPage) && /^\s*[:),]/.test(after(it))) return "special";
      if (isTyped) return "delimiter";
      // The second half of `a ? b : c` is the one that has its first half before it.
      const isHalf = text === "?" ? !after(it).startsWith(".") : /\s\?\s[^?]*$/.test(before(it));
      return isHalf ? "keyword" : "delimiter";
    }
    if (text === "default" && !before(it).endsWith(".")) return "keyword";
    if (found === "attr" && !ARROW.test(after(it))) return "variable";
    if (text === "true" || text === "false") return isTyped ? "keyword" : "constant";
    if (text === "void") return /^\s+[\w(]/.test(after(it)) ? "keyword" : "type";
    if (text === "super") return "variable";
    if (text === "async" && ARROW.test(`=${after(it)}`)) return "keyword";
    if (!isTyped && !isPage && SCRIPT_SIGNS.has(text)) return "delimiter";
    if (text === "constructor" && isTyped) return "keyword";
    if (/\bnew\s+$/.test(before(it))) return own;
    if (!before(it).endsWith(".") && (SCRIPT_TYPES.has(text) || (text === "console" && !isTyped))) {
      return isTyped && !/^(?:document|window|process|global|globalThis|JSON)$/.test(text) ? "keyword" : "type";
    }
    if (/^[A-Z][A-Z\d_]+$/.test(text) && !isCalled(it)) return "variable";
    if (isTyped && SCRIPT_KEYWORDS.has(text) && /^\s+[\w$]/.test(after(it))) return "keyword";
    if (found === "title.class") return isCalled(it) ? "function" : /\{[^}]*$/.test(before(it)) && /^\s*(?:import|export|enum)\b/.test(it.line) ? "variable" : "type";
    return found || !ARROW.test(after(it)) ? undefined : "function";
  };
}

const python: Rule = (it) => {
  const { text, found, line } = it;
  if (!isWord(text)) return undefined;
  if (/^(?:None|self|cls|__\w+__)$/.test(text)) return "type";
  if (found === "built_in") return "type";
  if (found === "keyword" || found === "literal") return undefined;
  const isFrom = /^\s*from\s/.test(line);
  if (isFrom && !/\bimport\b/.test(before(it))) return "type";
  if (/^\s*import\s/.test(line)) return /\bas\s+$/.test(before(it)) ? "variable" : "type";
  if (/^[A-Z][A-Z\d_]*$/.test(text) && !isCalled(it)) return "variable";
  return isUpper(text) ? "type" : undefined;
};

const RUST_TYPES = words("Self Some None Ok Err");
const rust: Rule = (it) => {
  const { text, found, line } = it;
  if (found === "symbol") return text === "'_" ? "delimiter" : "keyword";
  if (found === "built_in") return "function";
  if (!isWord(text)) return undefined;
  if (RUST_TYPES.has(text)) return "type";
  if (text === "self" || before(it).endsWith("#[")) return "variable";
  if (text === "in" || text === "as" || text === "_") return "delimiter";
  if (found === "keyword") return undefined;
  return /^\s*(?:pub(?:\([^)]*\))?\s+)?use\s/.test(line) || after(it).startsWith("::") ? "type" : undefined;
};

const java: Rule = (it) => {
  const { text, found, line } = it;
  if (text === "->" || ((text === "&" || text === "|") && (after(it).startsWith(text) || before(it).endsWith(text)))) return "keyword";
  if (text === "[]") return "keyword";
  if (!isWord(text)) return undefined;
  if (text === "this" || text === "super" || before(it).endsWith("@")) return "variable";
  if (found === "type") return isUpper(text) ? "type" : "keyword";
  if (/^[A-Z][A-Z\d_]+$/.test(text) && !/^\s*(?:import|package|enum)\s/.test(line)) return "constant";
  return found !== "keyword" && /^\s*(?:import|package)\s/.test(line) ? "type" : undefined;
};

const c: Rule = (it) => {
  if (it.found.startsWith("meta") && it.text.startsWith("#")) return "keyword";
  if (/^\s*#\s*define\s+$/.test(before(it))) return "type";
  if (it.text === "sizeof") return "delimiter";
  return it.found === "type" ? (it.text.endsWith("_t") ? "type" : "keyword") : undefined;
};

const csharp: Rule = (it) => {
  const { text, found } = it;
  if (text === "=>") return "keyword";
  if (!isWord(text)) return undefined;
  if (found === "built_in" || text === "var") return "type";
  if (text === "new") return "delimiter";
  if (text === "this") return "variable";
  if (/\bnew\s+$/.test(before(it))) return "type";
  if (found === "keyword" || /^\s*(?:using|namespace)\s/.test(it.line)) return undefined;
  return after(it).startsWith(".") || /^\s*\{\s*(?:get|set|init)\b/.test(after(it)) || (before(it).endsWith(".") && !isCalled(it)) ? "variable" : undefined;
};

const go: Rule = (it) => {
  const { text, found } = it;
  if (!isWord(text) || isCalled(it)) return undefined;
  if (found === "type") return "keyword";
  if (found || !isUpper(text)) return undefined;
  if (/^\s*type\s+$/.test(before(it))) return "type";
  return /[*\]]$/.test(before(it)) ? "keyword" : "variable";
};

const SHELL_KEYWORDS = words("local export declare readonly typeset");
const shell: Rule = (it) => {
  const { text, found } = it;
  if (found === "meta") return "comment";
  if (/^[|&;]$/.test(text)) return "keyword";
  if (text === "$") return "delimiter";
  if (found === "number") return undefined;
  if (SHELL_KEYWORDS.has(text)) return "keyword";
  if (!isWord(text) || found === "keyword") return undefined;
  if (/^\d+$/.test(text)) return null;
  if (/^(?:=|\+=)/.test(after(it)) || /[-$/.\w]$/.test(before(it))) return "variable";
  return /(?:^|[|;&]|(?<!\()\(|\b(?:then|do|else|if|while|until)\s)\s*$/.test(before(it)) ? "function" : "variable";
};

const json: Rule = ({ text, found }) =>
  found === "attr" ? "variable" : text === "null" ? "type" : /^(?:true|false)$/.test(text) ? "constant" : undefined;

const css: Rule = (it) => {
  const { text, found } = it;
  if (found === "attribute") return "type";
  if (found === "number") return "constant";
  if (found === "meta") return "keyword";
  if (found === "built_in") return "function";
  if (found === "keyword") return "keyword";
  if (!isWord(text)) return /^--/.test(text) ? "type" : "delimiter";
  return /--[\w-]*$/.test(before(it)) ? "type" : "variable";
};

const page: Rule = ({ text, found }) => (!isWord(text) ? undefined : found === "meta" ? "keyword" : found === "keyword" ? "constant" : undefined);

const sql: Rule = (it) => {
  const { text, found } = it;
  if (isWord(text) && !found && (/\w\.$/.test(before(it)) || /^\.\w/.test(after(it)))) return "constant";
  if (found === "type") return "keyword";
  if (/^limit$/i.test(text)) return "keyword";
  return /\bcreate\s+\w+\s+$/i.test(before(it)) ? "function" : undefined;
};

/** A call that only takes a block. */
const block: Rule = (it) => (before(it).endsWith(".") && /^\s*\{/.test(after(it)) ? "function" : undefined);

const ruby: Rule = (it) => {
  const { text, found } = it;
  if (found === "symbol") return "constant";
  if (/^(?:attr_\w+|require|require_relative|include|extend|raise|private|protected|public|loop|lambda|proc)$/.test(text)) return "keyword";
  if (/^(?:puts|print|p|printf|format|gets)$/.test(text)) return "function";
  return text === "new" && before(it).endsWith(".") ? "keyword" : block(it);
};

const php: Rule = (it) => {
  const { text, found } = it;
  if (/^(?:int|string|bool|float|array|void|mixed|object|callable|iterable)$/.test(text) && !isCalled(it)) return "keyword";
  if (found === "variable" || found === "variable.language") return "variable";
  if (found === "meta") return "delimiter";
  if (text === "echo") return "function";
  return isWord(text) && !found && /->$/.test(before(it)) && !isCalled(it) ? "variable" : undefined;
};

/** By the name that the highlighter has for a language. */
/** Files that are mostly words for people, or names of other things: only what the highlighter found has a color. */
const plain: Rule = ({ found }) => (found ? undefined : null);
const latex: Rule = (it) => {
  if (/\\(?:begin|end)\{$/.test(before(it))) return "type";
  if (it.text === "$") return "constant";
  return it.found === "keyword" || it.found === "comment" ? undefined : /^[{}[\]&^_\\]$/.test(it.text) ? "delimiter" : null;
};

const RULES: Record<string, Rule> = {
  JavaScript: script(false, false), TypeScript: script(true, false), TSX: script(false, true), Python: python, Rust: rust, Java: java, C: c, "C++": c, "C#": csharp,
  Go: go, Bash: shell, "Shell Session": shell, JSON: json, CSS: css, SCSS: css, Less: css, SQL: sql, Ruby: ruby, PHP: php, php, Kotlin: block, "HTML, XML": page,
  LaTeX: latex, Crontab: plain, "Git ignore": plain, Syslog: plain, BibTeX: plain, MIME: plain, reStructuredText: plain, AsciiDoc: plain, PEM: plain, Environment: plain,
};

const KINDS: Record<string, Kind> = {};
for (const [kind, names] of Object.entries({
  keyword: "keyword doctag selector-tag",
  string: "string regexp addition char.escape",
  function: "title title.function title.function.invoke",
  variable: "attr attribute variable template-variable property name section selector-class selector-id selector-attr selector-pseudo",
  comment: "comment",
  type: "type built_in title.class title.class.inherited variable.constant",
  constant: "number literal symbol",
  delimiter: "punctuation operator bullet",
} satisfies Partial<Record<Kind, string>>)) for (const name of names.split(" ")) KINDS[name] = kind as Kind;

/** What a word or a sign of code is. Nothing when it has the color of text. */
export function kindOf(language: string, it: Spot): Kind | null {
  const { text, found } = it;
  const own = RULES[language]?.(it);
  if (own !== undefined) return own;
  const known = KINDS[found];
  if (/^\d/.test(text)) return "constant";
  if (!isWord(text)) return found === "section" ? "delimiter" : known ?? "delimiter";
  if (found === "title" && !isCalled(it)) return "type";
  if (found === "built_in" && isCalled(it)) return "function";
  if (found === "literal" && before(it).endsWith(".")) return "variable";
  if (known) return known;
  if (isCalled(it)) return isUpper(text) && RULES[language] === undefined ? "type" : "function";
  return isUpper(text) ? "type" : "variable";
}
