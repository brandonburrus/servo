import { bytesOf } from "./pictures";

/** What a notebook of Jupyter or marimo holds. Nothing in it runs: what it shows is what it last said. */
export interface Notebook {
  cells: Cell[];
  /** Such as "Python 3.13". */
  speaks: string;
  language: string;
}
export type Cell = { is: "words"; text: string; pictures: Map<string, string> } | { is: "code"; code: string; n: number | null; out: Output[] };
export type Output =
  | { is: "text"; text: string; isError: boolean }
  /** Base64, and its type. */
  | { is: "picture"; data: string; type: string }
  | { is: "drawing"; code: string }
  | { is: "words"; text: string }
  | { is: "left out"; what: string };

/** So much of one text is shown, in letters. */
const OUTPUT_MOST = 100_000;
const OUTPUTS_MOST = 200;
const SHOWN = ["image/png", "image/jpeg", "image/gif", "image/webp"] as const;

const textOf = (it: unknown): string => (Array.isArray(it) ? it.filter((one) => typeof one === "string").join("") : typeof it === "string" ? it : "");
const own = (it: unknown): Record<string, unknown> => (it && typeof it === "object" && !Array.isArray(it) ? (it as Record<string, unknown>) : {});
const listOf = (it: unknown): unknown[] => (Array.isArray(it) ? it : []);
/** What a program said, as it stood in a terminal at the end. */
const plain = (text: string) => {
  const it = text.slice(0, OUTPUT_MOST * 2).replace(/\u001b\[[\d;?]{0,40}[A-Za-z]|\u001b\][^\u0007\u001b]{0,1000}\u0007/g, "").replace(/\r\n/g, "\n").replace(/^.*\r(?!$)/gm, "");
  return it.length <= OUTPUT_MOST && text.length > OUTPUT_MOST * 2 ? it + MORE : cut(it);
};
const MORE = "\n… and more";
const cut = (text: string) => (text.length > OUTPUT_MOST ? text.slice(0, OUTPUT_MOST) + MORE : text);
/** HTML as a block of Markdown, which keeps only the tags that are known. A blank line would end it, and a space before a line make it code. */
function inMarkdown(html: string): string {
  let all = "";
  const low = html.toLowerCase();
  for (let at = 0; at < html.length;) {
    const [style, script] = [low.indexOf("<style", at), low.indexOf("<script", at)];
    const from = style < 0 ? script : script < 0 ? style : Math.min(style, script);
    all += html.slice(at, from < 0 ? undefined : from);
    const end = from < 0 ? -1 : low.indexOf(from === style ? "</style" : "</script", from);
    if (end < 0) break;
    at = low.indexOf(">", end) + 1 || html.length;
  }
  return all.split("\n").map((it) => it.trim()).filter((it) => it).join("\n");
}

function outputOf(it: Record<string, unknown>): Output | null {
  switch (it.output_type) {
    case "stream": return { is: "text", text: plain(textOf(it.text)), isError: it.name === "stderr" };
    case "error": return { is: "text", text: plain(listOf(it.traceback).map(textOf).join("\n") || `${textOf(it.ename)}: ${textOf(it.evalue)}`), isError: true };
    case "display_data": case "execute_result": case "pyout": {
      const data = own(it.data);
      for (const type of SHOWN) if (textOf(data[type])) return { is: "picture", data: textOf(data[type]).replace(/\s/g, ""), type };
      if (textOf(data["image/svg+xml"])) return { is: "drawing", code: textOf(data["image/svg+xml"]) };
      const html = textOf(data["text/html"]);
      // Only a table says more than the plain text does. Most other pages need scripts.
      if (/<table[\s>]/i.test(html) && html.length < OUTPUT_MOST) return { is: "words", text: inMarkdown(html) };
      if (textOf(data["text/markdown"])) return { is: "words", text: cut(textOf(data["text/markdown"])) };
      if (textOf(data["text/latex"])) return { is: "words", text: cut(textOf(data["text/latex"])) };
      if (textOf(data["text/plain"])) return { is: "text", text: plain(textOf(data["text/plain"])), isError: false };
      const what = Object.keys(data)[0];
      return what ? { is: "left out", what: /html/.test(what) ? "A page with scripts" : what } : null;
    }
    default: return null;
  }
}

/** Null when it is no notebook. */
export function notebookOf(text: string): Notebook | null {
  let all: Record<string, unknown>;
  try {
    all = own(JSON.parse(text));
  } catch {
    return null;
  }
  // The format before 4 had its cells on sheets.
  const from = Array.isArray(all.cells) ? all.cells : listOf(own(listOf(all.worksheets)[0]).cells);
  if (!Array.isArray(all.cells) && !from.length) return null;
  const about = own(all.metadata);
  const language = textOf(own(about.language_info).name) || textOf(own(about.kernelspec).language) || "python";
  const version = textOf(own(about.language_info).version).split(".").slice(0, 2).join(".");
  const cells = from.map((one): Cell => {
    const it = own(one);
    const code = cut(textOf(it.source ?? it.input));
    if (it.cell_type !== "code") {
      const pictures = new Map<string, string>();
      for (const [name, kinds] of Object.entries(own(it.attachments))) {
        const type = SHOWN.find((one) => textOf(own(kinds)[one]));
        if (type) pictures.set(name, `${type};${textOf(own(kinds)[type])}`);
      }
      return { is: "words", text: it.cell_type === "raw" ? `\`\`\`\n${code}\n\`\`\`` : it.cell_type === "heading" ? `# ${code}` : code, pictures };
    }
    const n = it.execution_count ?? it.prompt_number;
    const out: Output[] = [];
    for (const one of listOf(it.outputs)) {
      if (out.length >= OUTPUTS_MOST) {
        out.push({ is: "left out", what: "More that it printed" });
        break;
      }
      const last = out.at(-1);
      const isFull = last?.is === "text" && last.text.length > OUTPUT_MOST;
      // What comes after a text that is cut already would only be thrown away.
      if (isFull && own(one).output_type === "stream" && (own(one).name === "stderr") === last.isError) continue;
      const next = outputOf(own(one));
      if (!next) continue;
      // A program that says a lot does so in many pieces.
      if (next.is === "text" && last?.is === "text" && next.isError === last.isError) last.text = cut(last.text + next.text);
      else out.push(next);
    }
    return { is: "code", code, n: typeof n === "number" ? n : null, out };
  });
  return { cells, language, speaks: `${language[0]!.toUpperCase()}${language.slice(1)}${version ? ` ${version}` : ""}` };
}

/** A picture that a cell shows, for the page. */
export const pictureIn = ({ data, type }: { data: string; type: string }): Blob | null => {
  try {
    return new Blob([bytesOf(data)], { type });
  } catch {
    return null;
  }
};

/** Whether a Python file is a notebook of marimo. */
export const isMarimo = (path: string, text: string) => /\.py$/i.test(path) && /^import marimo\b/m.test(text) && /^app = marimo\.App\(/m.test(text);
/** A cell ends with what it gives to the others. */
function withoutReturn(body: string): string {
  const at = `\n${body}`.lastIndexOf("\nreturn");
  return at >= 0 && /^return\b(?:[^\n(]*|\s*\([^)]*\))\s*$/.test(body.slice(at)) ? body.slice(0, Math.max(0, at - 1)) : body;
}
/** The text of a cell that is only words. */
function saidIn(code: string): string | null {
  const [lead, sign] = /^mo\.md\(\s*(?:r|f|rf|fr)?("""|''')/.exec(code) ?? [];
  const end = sign ? code.lastIndexOf(sign) : -1;
  return lead && end >= lead.length && /^\s*(?:,[^()]*)?\)$/.test(code.slice(end + 3).trim()) ? code.slice(lead.length, end) : null;
}
/** Its cells: each is a function, and what stands in it is the code. */
export function marimoOf(text: string): Notebook {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const cells: Cell[] = [];
  for (let at = 0; at < lines.length; at += 1) {
    const isSetup = /^with app\.setup\b/.test(lines[at]!);
    if (!isSetup && !/^@app\.(?:cell|function|class_definition)\b/.test(lines[at]!)) continue;
    const isCell = /^@app\.cell/.test(lines[at]!);
    // The signature can take several lines.
    while (!isSetup && at < lines.length && !/^(?:async )?(?:def|class) /.test(lines[at]!)) at += 1;
    const from = at;
    if (isCell) while (at < lines.length && !/:\s*(?:#.*)?$/.test(lines[at]!)) at += 1;
    let to = at + 1;
    while (to < lines.length && !/^\S/.test(lines[to]!) ) to += 1;
    // A text of several lines can begin at the edge, and only what marimo writes ends a cell.
    while (to < lines.length && !/^(?:@app\.|if __name__|with app\.|app = )/.test(lines[to]!)) to += 1;
    const body = (isCell || isSetup ? lines.slice(at + 1, to).map((it) => it.replace(/^ {4}/, "")) : lines.slice(from, to)).join("\n").trim();
    const code = cut((isCell ? withoutReturn(body) : body).trim());
    at = to - 1;
    const words = saidIn(code);
    if (words !== null) cells.push({ is: "words", text: words.split("\n").map((it) => it.replace(/^ {4}/, "")).join("\n").trim(), pictures: new Map() });
    else if (code && code !== "pass") cells.push({ is: "code", code, n: null, out: [] });
  }
  return { cells, language: "python", speaks: "Python, marimo" };
}
