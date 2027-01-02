import type { Code as Fence, Root } from "mdast";
import type { CompileContext, Extension as FromMarkdown, Token } from "mdast-util-from-markdown";
import type { Code, Construct, Effects, Extension, State, TokenizeContext } from "micromark-util-types";

/** A formula in LaTeX, without the signs around it. */
export interface Formula {
  type: "formula";
  value: string;
  position?: Root["position"];
}
/** One that stands by itself, and not within a line. */
export interface FormulaBlock {
  type: "formulaBlock";
  value: string;
  position?: Root["position"];
}
declare module "mdast" {
  interface RootContentMap { formula: Formula; formulaBlock: FormulaBlock }
  interface PhrasingContentMap { formula: Formula; formulaBlock: FormulaBlock }
}
declare module "micromark-util-types" {
  interface TokenTypeMap { formula: "formula"; formulaBlock: "formulaBlock"; formulaLine: "formulaLine" }
}

/** Longer ones are text. What never ends would be looked for to the end of the message. */
const MOST = 8_000;
const [DOLLAR, BACKSLASH] = [36, 92];
const ENDS: Record<string, string> = { $: "$", $$: "$$", "\\(": "\\)", "\\[": "\\]" };

/**
 * Whether `value` between the signs `by` reads as a formula. Amounts of money, names of variables, and words in brackets
 * that somebody escaped stand between the same signs.
 */
export function isFormula(by: string, value: string): boolean {
  const said = value.trim();
  if (!said) return false;
  if (by === "$$") return true;
  if (by === "$") return !/^\s|\s$/.test(value) && !/^[\d.,]+[kmb]?(?:\s+[a-z]{2,}|\s*[-–/]\s*$)/i.test(said);
  if (/[\\^_=+<>|{}]/.test(said)) return true;
  return by === "\\(" && !/[a-z]{3}/i.test(said) && !/^\d+$/.test(said);
}

const isEol = (code: Code) => code !== null && code < -2;
const isSpace = (code: Code) => code === -2 || code === -1 || code === 32;
const isWord = (code: Code) => code !== null && code > 0 && /[\p{L}\p{N}_]/u.test(String.fromCharCode(code));

/** Reads what stands between two signs. In a block nothing may follow on the last line, and no line of it can be empty. */
function formula(isBlock: boolean) {
  return function tokenize(this: TokenizeContext, effects: Effects, ok: State, nok: State): State {
    const self = this;
    const { previous } = this;
    const name = isBlock ? "formulaBlock" : "formula";
    let by = "";
    let value = "";
    let isEscaped = false;
    /** Whether the line has nothing so far. */
    let isEmpty = false;
    return start;

    function start(code: Code): State | undefined {
      effects.enter(name);
      effects.enter("formulaLine");
      effects.consume(code);
      by = String.fromCharCode(code!);
      return code === DOLLAR ? second : bracket;
    }
    function second(code: Code): State | undefined {
      if (code !== DOLLAR) return isBlock || isWord(previous) || previous === DOLLAR ? nok(code) : inside(code);
      effects.consume(code);
      by = "$$";
      return inside;
    }
    function bracket(code: Code): State | undefined {
      if (code !== 91 && (code !== 40 || isBlock)) return nok(code);
      effects.consume(code);
      by += String.fromCharCode(code);
      return inside;
    }
    function inside(code: Code): State | undefined {
      if (code === null || value.length > MOST) return nok(code);
      if (isEol(code)) {
        if (isEmpty) return nok(code);
        value += "\n";
        isEmpty = true;
        isEscaped = false;
        effects.exit("formulaLine");
        effects.enter("lineEnding");
        effects.consume(code);
        effects.exit("lineEnding");
        return begins;
      }
      if (!isSpace(code)) isEmpty = false;
      const sign = isSpace(code) ? " " : String.fromCharCode(code);
      // One does not begin in another, so what never ends is not read again from each sign.
      if (isEscaped && (sign === "(" || sign === "[")) return nok(code);
      effects.consume(code);
      value += sign;
      if (isEscaped) {
        isEscaped = false;
        return by.startsWith("\\") && value.endsWith(ENDS[by]!) ? after : inside;
      }
      if (code === BACKSLASH) isEscaped = true;
      if (by === "$" && code === DOLLAR) return after;
      if (by === "$$" && code === DOLLAR && !value.endsWith("\\$") && value.endsWith("$$")) return after;
      return inside;
    }
    /** A line that is only part of a quote or a list because nothing else began is not part of a formula. */
    function begins(code: Code): State | undefined {
      if (code === null || isEol(code) || (isBlock && self.parser.lazy[self.now().line])) return nok(code);
      effects.enter("formulaLine");
      return inside(code);
    }
    function after(code: Code): State | undefined {
      if (!isFormula(by, value.slice(0, -ENDS[by]!.length))) return nok(code);
      effects.exit("formulaLine");
      effects.exit(name);
      if (isBlock) return rest(code);
      return by === "$" && (isWord(code) || code === DOLLAR) ? nok(code) : ok(code);
    }
    function rest(code: Code): State | undefined {
      if (code === null || isEol(code)) return ok(code);
      if (!isSpace(code)) return nok(code);
      effects.enter("whitespace");
      return spaces(code);
    }
    function spaces(code: Code): State | undefined {
      if (isSpace(code)) {
        effects.consume(code);
        return spaces;
      }
      effects.exit("whitespace");
      return rest(code);
    }
  };
}

const within: Construct = { name: "formula", tokenize: formula(false) };
const alone: Construct = { name: "formulaBlock", tokenize: formula(true), concrete: true };
/** Finds `$x$`, `$$x$$`, `\(x\)`, and `\[x\]`. */
export const formulas: Extension = {
  text: { [DOLLAR]: within, [BACKSLASH]: within },
  flow: { [DOLLAR]: alone, [BACKSLASH]: alone },
};

function enter(this: CompileContext, token: Token) {
  this.enter({ type: token.type as "formula", value: "" }, token);
}
function exit(this: CompileContext, token: Token) {
  const text = this.sliceSerialize(token);
  const size = text.startsWith("$") && !text.startsWith("$$") ? 1 : 2;
  (this.stack.at(-1) as Formula).value = text.slice(size, -size).trim();
  this.exit(token);
}
export const formulasFromMarkdown: FromMarkdown = { enter: { formula: enter, formulaBlock: enter }, exit: { formula: exit, formulaBlock: exit } };

/** Whether a fence holds a formula, and not a whole document in LaTeX. */
export const isFormulaFence = ({ lang, value }: Pick<Fence, "lang" | "value">) =>
  /^(?:math|latex|tex|katex)$/i.test(lang ?? "") && !/\\documentclass|\\usepackage|\\section|\\begin\{document\}/.test(value) && value.length <= MOST;

/** `markdown` without a formula that is still written at its end, which would show as text until it is whole. */
export function withoutUnended(markdown: string): string {
  // It has no empty line in it.
  const from = markdown.lastIndexOf("\n\n") + 1;
  const last = markdown.slice(from);
  if (!/\$|\\[([]/.test(last) || last.length > MOST) return markdown;
  // Code has signs like these too.
  let fence: string | null = null;
  for (const [, it] of markdown.matchAll(/^[ >]*(`{3,}|~{3,})/gm)) fence = fence === null ? it! : it!.startsWith(fence) ? null : fence;
  if (fence !== null) return markdown;
  const signs = /`+|\\[^]|\$\$?/g;
  let open: { by: string; at: number } | null = null;
  for (const { 0: it, index: at } of last.matchAll(signs)) {
    if (!open) {
      if (it.startsWith("`") || it === "\\(" || it === "\\[" || it === "$$") open = { by: it, at };
    } else if (open.by.startsWith("`") ? it === open.by : it === ENDS[open.by]) open = null;
  }
  if (open && !open.by.startsWith("`")) {
    const rest = last.slice(open.at);
    // One that goes on for long, or over the next item of a list, is none.
    return rest.length > 400 || /\n\s*(?:[-*+]|\d+[.)]) /.test(rest) ? markdown : markdown.slice(0, from + open.at);
  }
  // `$x` is a name in a shell as often, which is text once a space comes.
  return open ? markdown : markdown.replace(/(?<![\w$\\`])\$(?:\\[^\n$`]{0,200}|[a-z]?[_^=][^\n$`]{0,200}|[^\s$`\d]?)$/i, "");
}
