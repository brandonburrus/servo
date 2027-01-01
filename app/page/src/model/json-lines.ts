import type { Colored } from "./colors";

/** A longer string of a line would hold up the page. */
const LONG = 20_000;
const TOKEN = /"[^"\\]*(?:\\.[^"\\]*)*"|[{}[\],:]|[^\s"{}[\],:]+/gs;

/**
 * JSON over lines, in colors, and each value that follows another on a line of its own. Only its spaces are made here: every number and string stays as it was
 * sent, which reading it and writing it anew would not promise.
 */
export function jsonLines(json: string): Colored[][] {
  const lines: Colored[][] = [[]];
  const put = (text: string, color: string | null = "--kp") => lines.at(-1)!.push({ text, color });
  let depth = 0;
  const line = () => lines.push(depth ? [{ text: "  ".repeat(depth), color: null }] : []);
  const tokens = json.match(TOKEN) ?? [];
  for (let at = 0; at < tokens.length; at += 1) {
    const it = tokens[at]!;
    const next = tokens[at + 1];
    if (!depth && at) line();
    if (it === "{" || it === "[") {
      if (next === (it === "{" ? "}" : "]")) {
        put(it + next);
        at += 1;
        continue;
      }
      put(it);
      depth += 1;
      line();
    } else if (it === "}" || it === "]") {
      depth = Math.max(0, depth - 1);
      line();
      put(it);
    } else if (it === ",") {
      put(it);
      line();
    } else if (it === ":") put(": ");
    else if (it.startsWith('"')) {
      put(it.length > LONG ? it.slice(0, LONG) : it, next === ":" ? "--kv" : "--ks");
      if (it.length > LONG) put(` … ${(it.length - LONG).toLocaleString("en")} more characters, which Copy takes too`, "--dim");
    } else put(it, it === "null" ? "--kt" : "--kn");
  }
  return lines;
}
