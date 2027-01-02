import type { Colored } from "./colors";

const STYLES = new Set(["css", "scss", "less", "sass", "stylus", "styl", "postcss"]);
const PART = /#(?:[\da-f]{8}|[\da-f]{6}|[\da-f]{3,4})\b(?![\w-])|\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch)\(\s*[-\d.%a-z\s,/]{5,70}\)|(?<![\w$@.#-])[a-z]{3,20}(?![\w(-])/gi;
/** What can have a color by its name. */
const TAKES = /(?:color|background|border|outline|fill|stroke|shadow|caret|accent|decoration|^\s*(?:--|\$|@)[\w-]+)[\w-]*\s*:/i;
const NAMES = new Set(
  ("aqua aquamarine azure beige bisque black blue brown chartreuse chocolate coral cornflowerblue cornsilk crimson cyan darkblue darkcyan darkgray darkgreen darkgrey darkorange darkred firebrick forestgreen fuchsia gainsboro ghostwhite gold "
    + "goldenrod gray green greenyellow grey hotpink indianred indigo ivory khaki lavender lightblue lightcoral lightcyan lightgray lightgreen lightgrey lightpink lightyellow lime limegreen linen magenta maroon midnightblue mintcream navy olive "
    + "olivedrab orange orangered orchid peru pink plum powderblue purple rebeccapurple red rosybrown royalblue salmon sandybrown seagreen sienna silver skyblue slateblue slategray slategrey snow springgreen steelblue tan teal thistle tomato turquoise "
    + "violet wheat white whitesmoke yellow yellowgreen").split(" "),
);

/** Lines of a style sheet in which each color has what it looks like before it. */
export function withSwatches(lines: Colored[][], language: string | null): Colored[][] {
  return language && STYLES.has(language.toLowerCase()) ? lines.map(swatched) : lines;
}
/** For each place in a line, whether it is in the value of a property, and not in a name before braces. */
function valuesIn(text: string): boolean[] {
  const all: boolean[] = [];
  let is = false;
  for (const it of text) {
    for (let n = 0; n < it.length; n += 1) all.push(is);
    is = it === ":" || (is && !/[;{}]/.test(it));
  }
  for (let at = text.length - 1, isName = false; at >= 0; at -= 1) {
    isName = text[at] === "{" || (isName && !/[;}]/.test(text[at]!));
    if (isName) all[at] = false;
  }
  return all;
}
function swatched(line: Colored[]): Colored[] {
  const text = line.map((it) => it.text).join("");
  const takes = text.length < 2000 ? TAKES.exec(text) : null;
  // `#add` before the braces is a name, and behind a property it is a color.
  const found = new Map<number, string>();
  const values = text.length < 2000 ? valuesIn(text) : [];
  if (text.length < 2000) for (const it of text.matchAll(PART)) {
    if (values[it.index] && (/^#|\(/.test(it[0]) || (takes && it.index >= takes.index + takes[0].length && NAMES.has(it[0].toLowerCase())))) found.set(it.index, it[0]);
  }
  if (!found.size) return line;
  const all: Colored[] = [];
  let at = 0;
  for (const it of line) {
    let from = 0;
    for (const [place, color] of found) {
      if (place < at || place >= at + it.text.length) continue;
      if (place - at > from) all.push({ ...it, text: it.text.slice(from, place - at) });
      from = place - at;
      all.push({ ...it, text: "", swatch: color });
    }
    const rest = it.text.slice(from);
    const last = all.at(-1);
    if (last && last.swatch && !last.text) last.text = rest;
    else if (rest) all.push({ ...it, text: rest });
    at += it.text.length;
  }
  return all;
}
