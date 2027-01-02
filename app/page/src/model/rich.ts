import type { Blockquote, Nodes, Paragraph, PhrasingContent, Root } from "mdast";
import { fromMarkdown } from "mdast-util-from-markdown";
import { gfmFromMarkdown } from "mdast-util-gfm";
import { gfm } from "micromark-extension-gfm";
import { formulas, formulasFromMarkdown, withoutUnended } from "./formula";
import { nest } from "./html";

/** Deeper than this, a reader could not follow it, and reading it would take too much stack. */
export const MOST_NESTING = 200;

/** `&amp;` and the like, which only the parser knows all of. */
const decode = (text: string) =>
  text.replace(/&(?:#\d{1,7}|#x[\da-f]{1,6}|[a-z][a-z\d]{1,31});/gi, (it) => plain(fromMarkdown(it)));

/** What `markdown` says, as a tree that the page draws itself. No HTML of it ever reaches the page. */
export function parse(markdown: string): Root {
  if (nesting(markdown) > MOST_NESTING) {
    const text = { type: "text", value: markdown } as const;
    return { type: "root", children: [{ type: "paragraph", children: [text] }] };
  }
  return nest(fromMarkdown(markdown, { extensions: [gfm(), formulas], mdastExtensions: [gfmFromMarkdown(), formulasFromMarkdown] }), decode);
}

/**
 * About how deep `markdown` nests: quotes and lists by what a line begins with, links and emphasis by
 * what is open in a paragraph.
 */
export function nesting(markdown: string): number {
  let most = 0;
  let lists = 0;
  let open = 0;
  let isStart = true;
  let isEmpty = true;
  let before = "\n";
  for (let at = 0; at < markdown.length; at += 1) {
    const it = markdown[at]!;
    if (it === "\n") {
      if (isEmpty) open = 0;
      lists = 0;
      isStart = isEmpty = true;
      before = it;
      continue;
    }
    if (it !== " ") isEmpty = false;
    const isLast = at + 1 === markdown.length || markdown[at + 1] === " ";
    if (isStart) {
      // More of `-` in a row are a rule. `*` begins an item or emphasis.
      if (it === ">" || it === "*" || ("-+.)".includes(it) && isLast)) lists += 1;
      else if (!/[-+.)\s\d]/.test(it)) isStart = false;
      most = Math.max(most, lists);
    }
    if (it === "[") open += 1;
    else if (it === "]") open = Math.max(open - 1, 0);
    else if ("*_~".includes(it)) {
      if (" \n(".includes(before) && !isLast) open += 1;
      else if (before !== it) open = Math.max(open - 1, 0);
    }
    most = Math.max(most, open);
    before = it;
  }
  return most;
}

/**
 * `markdown` without what is still written at its end: a tag or a formula, which would show as text until it is whole, and
 * an address at GitHub, which would name another pull request with each digit.
 */
export const settled = (markdown: string): string =>
  withoutUnended(markdown).replace(/https:\/\/github\.com\/[^\s()<>]*$/, "").replace(/<\/?(?:[a-z][a-z\d]*(?:\s+[a-z]+=(?:"[^"]*"?)?)*\s*)?$/i, "");

/** Whether it is a line that is only bold, as models often write a title. */
export function isTitle(it: Paragraph): boolean {
  const rest = it.children.at(-1);
  const isColon = rest?.type === "text" && rest.value.trim() === ":";
  const said = isColon ? it.children.slice(0, -1) : it.children;
  return said.length > 0 && said.every((one) => one.type === "strong");
}

export const ALERTS = ["note", "tip", "important", "warning", "caution"] as const;
export type Alert = (typeof ALERTS)[number];

/** What a quote is for, as in `> [!NOTE]`, and what it says after that. */
export function alertOf(quote: Blockquote): { alert: Alert; children: Blockquote["children"] } | null {
  const [first, ...others] = quote.children;
  const [text, ...rest] = first?.type === "paragraph" ? first.children : [];
  if (first?.type !== "paragraph" || text?.type !== "text") return null;
  // It stands alone on its line.
  const found = /^\[!(\w+)\][ \t]*(?:\n|$)/.exec(text.value);
  const alert = ALERTS.find((it) => it === found?.[1]?.toLowerCase());
  if (!found || !alert) return null;
  const left = text.value.slice(found[0].length);
  const said: PhrasingContent[] = left ? [{ type: "text", value: left }, ...rest] : rest;
  return { alert, children: said.length ? [{ ...first, children: said }, ...others] : others };
}

export const plain = (it: Nodes): string =>
  "value" in it ? it.value : "children" in it ? it.children.map(plain).join("") : "";

/** What a click may open. The model wrote it, so other schemes stay text. */
export function destination(link: string): string | null {
  try {
    const url = new URL(link);
    return ["http:", "https:", "mailto:"].includes(url.protocol) ? url.href : null;
  } catch {
    return null;
  }
}
