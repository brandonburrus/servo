import hljs from "highlighter";

/** A stretch of code in one color, by the variable that has it. */
export interface Colored {
  text: string;
  color: string | null;
}

const KINDS: Record<string, string> = {};
for (const [color, names] of Object.entries({
  "--kk": "keyword selector-tag tag name section meta doctag operator",
  "--ks": "string regexp addition link quote",
  "--kt": "type built_in class title.class_",
  "--kf": "title",
  "--kv": "value attr attribute variable template-variable property selector-class selector-id",
  "--kc": "comment",
  "--kn": "number literal symbol bullet",
  "": "params",
})) for (const name of names.split(" ")) KINDS[name] = color;

const ENTITIES: Record<string, string> = {
  "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": '"', "&#x27;": "'",
};
/** Longer code would hold up the page. */
const MOST = 60_000;
const MARKDOWN = new Set(["markdown", "md", "mkdown", "mkd"]);

/** The lines of `code` in colors. The highlighter's markup is read here and never becomes HTML. */
export function colored(code: string, language: string | null | undefined): Colored[][] {
  const name = language?.toLowerCase();
  if (!name || code.length > MOST || !hljs.getLanguage(name)) return linesOf([{ text: code, color: null }]);
  // The highlighter takes the line under a file's settings for one that makes a heading of them.
  const settings = MARKDOWN.has(name) ? /^---[ \t]*\n([\s\S]*?\n)?---[ \t]*(?=\n|$)/u.exec(code)?.[0] : undefined;
  if (settings) return linesOf([...partsOf(settings, "yaml"), ...partsOf(code.slice(settings.length), name)]);
  return linesOf(partsOf(code, name));
}

function partsOf(code: string, language: string): Colored[] {
  const { value } = hljs.highlight(code, { language, ignoreIllegals: true });
  const parts: Colored[] = [];
  const open: (string | null)[] = [null];
  for (const [token] of value.matchAll(/<span class="[^"]*">|<\/span>|[^<]+/g)) {
    if (token === "</span>") open.pop();
    else if (token.startsWith("<")) {
      const kinds = token.slice(13, -2).split(" ").map((it) => it.replace(/^hljs-/, ""));
      const found = KINDS[kinds.join(".")] ?? KINDS[kinds[0]!];
      open.push(found === undefined ? open.at(-1)! : found || null);
    } else {
      const text = token.replace(/&(?:amp|lt|gt|quot|#x27);/g, (it) => ENTITIES[it]!);
      parts.push({ text, color: open.at(-1)! });
    }
  }
  return parts;
}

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
