import type { Definition, FootnoteDefinition, Nodes, Paragraph, PhrasingContent, Root, RootContent } from "mdast";

type Position = NonNullable<Root["position"]>;

/** The HTML that GitHub lets a text have, as far as it means something here. Any other tag stays text. */
const INLINE = [
  "a", "abbr", "b", "br", "cite", "code", "del", "dfn", "em", "i", "img", "ins", "kbd", "mark", "picture", "q", "s", "samp",
  "small", "source", "span", "strike", "strong", "sub", "sup", "tt", "u", "var", "wbr",
] as const;
const BLOCK = [
  "blockquote", "caption", "center", "dd", "details", "div", "dl", "dt", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "li",
  "ol", "p", "pre", "summary", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul",
] as const;
export type TagName = (typeof INLINE)[number] | (typeof BLOCK)[number];
const inline = new Set<string>(INLINE);
const known = new Set<string>([...INLINE, ...BLOCK]);
const EMPTY = new Set(["br", "hr", "img", "source", "wbr"]);
/** What an open one of these ends, as HTML has it. */
const ENDS: Record<string, string[]> = {
  li: ["li"], p: ["p"], tr: ["tr"], td: ["td", "th"], th: ["td", "th"], dt: ["dt", "dd"], dd: ["dt", "dd"],
};
/** Spaces between the parts of these are nothing. */
const PARTS = new Set(["dl", "ol", "picture", "table", "tbody", "tfoot", "thead", "tr", "ul"]);
/** Nobody nests deeper on purpose, and drawing it takes stack. */
const DEEPEST = 40;

/** A tag, with only what the page reads of its attributes. Nothing else of them goes on. */
export interface Tag {
  type: "tag";
  name: TagName;
  href?: string;
  alt?: string;
  align?: "center" | "right";
  isOpen?: boolean;
  start?: number;
  /** Of a picture, in points or as a part of what it is in. */
  width?: string;
  height?: string;
  /** The look of the app that a picture is for. */
  look?: "dark" | "light";
  children: (RootContent | PhrasingContent)[];
  position?: Position | undefined;
}
declare module "mdast" {
  interface RootContentMap { tag: Tag }
  interface PhrasingContentMap { tag: Tag }
}
type Any = RootContent | PhrasingContent;

const TOKEN =
  /<!--[\s\S]*?(?:-->|$)|<(\/?)([a-z][a-z0-9]*)((?:\s+[^\s"'<>=/]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s"'=<>`]+))?)*)\s*\/?>/gi;
const ATTRIBUTE = /([^\s"'<>=/]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;

const PHRASES = new Set([
  "break", "delete", "emphasis", "footnoteReference", "formula", "image", "imageReference", "inlineCode", "link", "linkReference",
  "strong", "text",
]);
export const isPhrase = (it: Any): it is PhrasingContent =>
  it.type === "tag" ? inline.has(it.name) : PHRASES.has(it.type);

/** `children` with each run of plain words in a paragraph of its own. */
export function paragraphs(children: Any[]): RootContent[] {
  const all: RootContent[] = [];
  let run: Paragraph | null = null;
  for (const it of children) {
    if (!isPhrase(it)) {
      run = null;
      all.push(it as RootContent);
    } else if (run) {
      run.children.push(it);
      if (run.position && it.position) run.position = { start: run.position.start, end: it.position.end };
    } else if (it.type !== "text" || it.value.trim()) {
      run = { type: "paragraph", children: [it], position: it.position };
      all.push(run);
    }
  }
  return all;
}

/** Turn the HTML in `root` into tags that hold what stands between them. `decode` reads `&amp;`. */
export function nest(root: Root, decode: (text: string) => string): Root {
  return { ...root, children: paragraphs(nested(root.children, decode)) };
}

function nested(children: Any[], decode: (text: string) => string): Any[] {
  const out: Any[] = [];
  const open: Tag[] = [];
  const put = (it: Any) => {
    const top = open.at(-1);
    if (top && PARTS.has(top.name) && it.type === "text" && !it.value.trim()) return;
    (top?.children ?? out).push(it);
  };
  const close = (from: number, end: Position | undefined) => {
    for (const it of open.splice(from)) if (it.position && end) it.position = { start: it.position.start, end: end.end };
  };
  for (const child of children) {
    if (child.type !== "html") {
      if ("children" in child) (child as { children: Any[] }).children = nested(child.children, decode);
      put(child);
      continue;
    }
    const { value, position } = child;
    const say = (text: string) => {
      // A new line between two tags is only how they were written.
      const isBetween = text.includes("\n") && !text.trim() && open.at(-1)?.name !== "pre";
      const before = (open.at(-1)?.children ?? out).at(-1);
      // It keeps two pictures or links apart, though.
      if (isBetween && before && isPhrase(before) && !(before.type === "tag" && before.name === "br")) put({ type: "text", value: " ", position });
      if (text && !isBetween) put({ type: "text", value: decode(text), position });
    };
    let read = 0;
    for (const found of value.matchAll(TOKEN)) {
      say(value.slice(read, found.index));
      read = found.index + found[0].length;
      const name = found[2]?.toLowerCase();
      if (!name) continue;
      if (!known.has(name)) say(found[0]);
      else if (found[1]) {
        const at = open.findLastIndex((it) => it.name === name);
        if (at >= 0) close(at, position);
      } else {
        const last = open.at(-1);
        if (last && ENDS[name]?.includes(last.name)) close(open.length - 1, position);
        const tag: Tag = { type: "tag", name: name as TagName, ...attributes(found[3] ?? "", decode), children: [], position };
        if (open.length >= DEEPEST && !EMPTY.has(name)) continue;
        put(tag);
        if (!EMPTY.has(name)) open.push(tag);
      }
    }
    say(value.slice(read));
  }
  close(0, children.at(-1)?.position);
  return out;
}

function attributes(text: string, decode: (text: string) => string): Partial<Tag> {
  const out: Partial<Tag> = {};
  for (const [, name, ...values] of text.matchAll(ATTRIBUTE)) {
    const value = decode(values.find((it) => it !== undefined) ?? "");
    switch (name!.toLowerCase()) {
      case "href":
      case "src": out.href = value; break;
      case "alt": out.alt = value; break;
      case "align": if (value === "center" || value === "right") out.align = value; break;
      case "open": out.isOpen = true; break;
      case "start": if (/^\d{1,9}$/.test(value)) out.start = Number(value); break;
      // The first is what the picture is by itself, and the others are for other screens.
      case "srcset": out.href ??= value.trim().split(/[\s,]/)[0]!; break;
      case "media": {
        const look = /^\(\s*prefers-color-scheme\s*:\s*(dark|light)\s*\)$/i.exec(value.trim())?.[1]?.toLowerCase();
        if (look) out.look = look as "dark" | "light";
        break;
      }
      case "width":
      case "height": {
        const size = /^(\d{1,4})(px|%)?$/.exec(value.trim());
        if (size) out[name!.toLowerCase() as "width" | "height"] = `${size[1]}${size[2] ?? "px"}`;
        break;
      }
      default:
    }
  }
  return out;
}

/** What a text says once and names elsewhere. */
export interface Named {
  links: Map<string, Definition>;
  /** The footnotes that something refers to, in the order in which it does. */
  notes: FootnoteDefinition[];
}

export function namedIn(root: Root): Named {
  const links = new Map<string, Definition>();
  const known = new Map<string, FootnoteDefinition>();
  const asked = new Set<string>();
  const walk = (it: Nodes) => {
    if (it.type === "definition" && !links.has(it.identifier)) links.set(it.identifier, it);
    if (it.type === "footnoteDefinition" && !known.has(it.identifier)) known.set(it.identifier, it);
    if (it.type === "footnoteReference") asked.add(it.identifier);
    if ("children" in it) it.children.forEach((one) => walk(one));
  };
  walk(root);
  return { links, notes: [...asked].flatMap((id) => known.get(id) ?? []) };
}
