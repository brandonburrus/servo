import type * as Servo from "servo-protocol";
import type { Nodes } from "mdast";
import { isShown, typedIn } from "./rows";
import { wordsIn } from "./blocks";
import { parse, plain } from "./rich";
import { output, spelled } from "./seen";
import { fenceOf } from "./spoken";

/** Between two parts of a text that stand apart on the page, so that nothing is found across them. */
export const APART = "\0";

/** What a command printed, as far as its block has it. The missing middle is between the two. */
export function printed(it: Servo.CommandBlock): { start: string; end: string } {
  if (!it.output) return { start: "", end: "" };
  if (it.output.binary) return { start: "", end: "It printed data that is not text" };
  const trim = (text: string) => output(text).replace(/^\n+|\n+$/g, "");
  return { start: trim(it.output.start ?? ""), end: trim(it.output.end) };
}

const NOTE = /^\[sandbox denied: (.+)\.\](?:\n|$)/;

/** What Servo put before the output about refusals of the sandbox: `says` in a few words, `note` as the model reads it. `rest` is the output. */
export function sandboxed(text: string): { says: string | null; note: string; rest: string } {
  const notes: string[] = [];
  let rest = text;
  let last = "";
  let times = 0;
  for (let found = NOTE.exec(rest); found; found = NOTE.exec(rest)) {
    notes.push(found[0].trimEnd());
    last = found[1]!;
    const more = /, and (\d+) more\. /.exec(last);
    times += (last.match(/(?:^|, )[a-z]+(?:-[a-z*]+)+ /g)?.length ?? 0) + Number(more?.[1] ?? 0);
    rest = rest.slice(found[0].length);
  }
  if (!notes.length) return { says: null, note: "", rest };
  const often = times < 1 ? "" : times === 1 ? " once" : ` ${times.toLocaleString("en-US")} times`;
  const says = last.endsWith("a second time with no sandbox") ? `Ran again without the sandbox, which refused it${often}`
    : /running the whole command (?:again|a second time)/.test(last) ? `Ran again with more access, after the sandbox refused it${often}`
    : `The sandbox refused it${often}`;
  return { says, note: notes.join("\n"), rest: rest.replace(/^\n+/, "") };
}

/** How it ended, when that was not well. */
export function endedAs(it: Servo.CommandBlock): string {
  return [it.problem?.message, it.exit_code ? `Exit code ${it.exit_code}` : ""].filter(Boolean).join("\n");
}

const INLINE = ["text", "strong", "emphasis", "delete", "inlineCode", "link", "linkReference", "break"];
const PHRASES = ["a", "abbr", "b", "cite", "code", "del", "dfn", "em", "i", "ins", "kbd", "mark", "q", "s", "samp", "small", "span", "strike", "strong", "sub", "sup", "tt", "u", "var"];

/** The words of `markdown` as they are drawn, without its signs. */
export function wordsOf(markdown: string): string {
  let out = "";
  const add = (it: Nodes) => {
    if (it.type === "break") out += "\n";
    // What draws a formula has no words in it.
    else if (it.type === "definition" || it.type === "formula" || it.type === "formulaBlock") return;
    else if (it.type === "code") out += APART + wordsIn(it, fenceOf(it).language, APART) + APART;
    // It shows as a block of code.
    else if (it.type === "tag" && it.name === "pre") out += APART + wordsIn({ lang: null, value: plain(it as Nodes).replace(/^\n/, "") }, null, APART) + APART;
    else if (it.type === "image" || it.type === "imageReference") out += it.alt ?? "";
    else {
      const isInline = INLINE.includes(it.type) || (it.type === "tag" && PHRASES.includes(it.name));
      if (!isInline) out += APART;
      if ("value" in it) out += it.value;
      else if ("children" in it) it.children.forEach(add);
      if (!isInline) out += APART;
    }
  };
  add(parse(markdown));
  return spelled(out).replace(/\\u\{0\}/g, APART);
}

/** Everything that can be found in a block, in the order in which it is drawn when it is open. */
export function saidIn(block: Servo.Block): string {
  if (!isShown(block)) return "";
  const parts = ((): (string | null | undefined)[] => {
    switch (block.kind) {
      case "user": return [spelled(typedIn(block.message))];
      case "reply": return [wordsOf(block.markdown)];
      case "thought": return block.markdown.trim().split(/\n\s*\n/).map((it) => spelled(it.replace(/^\*\*(.+)\*\*$/, "$1")));
      case "agent": return [spelled(block.text), wordsOf(block.markdown)];
      case "outside": return [spelled(block.text), wordsOf(block.message)];
      case "hook": return [spelled(block.text), spelled(output(block.message))];
      case "command":
      case "shell": {
        const { start, end } = printed(block);
        return [block.kind === "command" && block.description, block.command, start, end, endedAs(block)].map((it) => it && spelled(it)).filter((it) => it !== false);
      }
      case "turn_end": return [];
      case "warning":
      case "failure": return [spelled(block.text), block.hint && spelled(block.hint)];
      default: return [spelled(block.text)];
    }
  })();
  return parts.filter(Boolean).join(APART);
}

/** What finds `text`, in any case and with any space between its words. */
export function finderOf(text: string): RegExp | null {
  const words = text.trim().split(/\s+/).filter(Boolean).map((it) => it.replace(/[\\^$.*+?()[\]{}|/-]/g, "\\$&"));
  return words.length ? new RegExp(words.join("\\s+"), "giu") : null;
}

/**
 * What to look for in one conversation after `typed` found it among all of them. There the words can stand
 * anywhere in a message, so it is the longest of them, or of the parts in quotes.
 */
export function termOf(typed: string): string {
  const terms = [...typed.matchAll(/"([^"]+)"?|[^\s"]+/g)].map((it) => (it[1] ?? it[0]).trim());
  return terms.reduce((one, it) => (it.length > one.length ? it : one), "");
}
