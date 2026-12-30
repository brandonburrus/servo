/** Text that a person agrees to, with everything in it made visible. */

export interface Range {
  from: number;
  to: number;
}

const HIDDEN: [number, number][] = [
  [0xad, 0xad], [0x34f, 0x34f], [0x600, 0x605], [0x61c, 0x61c], [0x6dd, 0x6dd], [0x70f, 0x70f],
  [0x890, 0x891], [0x8e2, 0x8e2], [0x115f, 0x1160], [0x17b4, 0x17b5], [0x180b, 0x180f],
  [0x200b, 0x200f], [0x2028, 0x202e], [0x2060, 0x206f], [0x2800, 0x2800], [0x3164, 0x3164],
  [0xfe00, 0xfe0f], [0xfeff, 0xfeff], [0xffa0, 0xffa0], [0xfff0, 0xfffb], [0x110bd, 0x110bd],
  [0x110cd, 0x110cd], [0x13430, 0x1343f], [0x1bca0, 0x1bca3], [0x1d173, 0x1d17a],
  [0xe0000, 0xe0fff],
];

/** Whether a reader could not see `character`. The same characters as Servo's own `is_hidden`. */
export function isHidden(character: string): boolean {
  if (character === " ") return false;
  if (/[\p{White_Space}\p{Cc}]/u.test(character)) return true;
  const code = character.codePointAt(0)!;
  return HIDDEN.some(([from, to]) => code >= from && code <= to);
}

/** Finds what {@link isHidden} says of, but for the end of a line and a tab. */
export const HIDDEN_ONES = new RegExp(`(?![ \\t\\n])[\\p{White_Space}\\p{Cc}${HIDDEN.map(([from, to]) => `\\u{${from.toString(16)}}-\\u{${to.toString(16)}}`).join("")}]`, "gu");

export const hasHidden = (text: string) => [...text].some(isHidden);

const nameOf = (character: string) =>
  character === "\t" ? "\\t"
  : character === "\r" ? "\\r"
  : `\\u{${character.codePointAt(0)!.toString(16)}}`;

const widthOf = (code: number) => (code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4);

/** `text` with each hidden character spelled out. A line break stays one. */
export const spelled = (text: string) => spelledWith(text, []).text;

/**
 * The same, with `marks` moved along with the text. They come in UTF-8 bytes of `text`, as Servo
 * counts, and go out in UTF-16 units of the result, as a page does.
 */
export function spelledWith(text: string, marks: Range[]): { text: string; marks: Range[] } {
  let out = "";
  let read = 0;
  const ends: [bytes: number, units: number][] = [[0, 0]];
  for (const character of text) {
    out += character !== "\n" && isHidden(character) ? nameOf(character) : character;
    read += widthOf(character.codePointAt(0)!);
    ends.push([read, out.length]);
  }
  const at = (bytes: number) => ends.findLast(([end]) => end <= bytes)![1];
  return {
    text: out,
    marks: marks.map((it) => ({ from: at(it.from), to: Math.max(at(it.to), at(it.from)) })),
  };
}

/** What a command printed, without what only steers a terminal. */
export function output(text: string): string {
  if (!/[\x00-\x08\x0b-\x1f]/.test(text)) return text;
  const plain = text
    .replace(/\x1b\[[^@-~]*[@-~]?/g, "")
    // A title or a link, up to a bell or `ESC \`.
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\?)?/g, "")
    .replace(/\x1b[^[\]]?/g, "")
    .replace(/\r\n/g, "\n");
  return plain
    .split("\n")
    .map((line) => {
      // A progress bar writes over its own line.
      let shown = "";
      for (const character of line) {
        if (character === "\r") shown = "";
        else if (character === "\b") shown = shown.slice(0, -1);
        else if (character >= " " || character === "\t") shown += character;
      }
      return shown;
    })
    .join("\n");
}

let home = "";
export const setHome = (path: string) => {
  home = path;
};

export const homeFolder = () => home;

/** `path` with `~` for the home folder. */
export const short = (path: string) =>
  home && path === home ? "~" : home && path.startsWith(`${home}/`) ? `~${path.slice(home.length)}` : path;
