/** Text that a person agrees to, with everything in it made visible. */

import { HIDDEN_CHARACTERS } from "servo-protocol";

export interface Range {
  from: number;
  to: number;
}

/** Whether a reader could not see `character`. */
export function isHidden(character: string): boolean {
  const code = character.codePointAt(0)!;
  return HIDDEN_CHARACTERS.some(([from, to]) => code >= from && code <= to);
}

/** Finds what {@link isHidden} says of, but for the end of a line and a tab. */
export const HIDDEN_ONES = new RegExp(`(?![\\t\\n])[${HIDDEN_CHARACTERS.map(([from, to]) => `\\u{${from.toString(16)}}-\\u{${to.toString(16)}}`).join("")}]`, "gu");

export const hasHidden = (text: string) => [...text].some(isHidden);

const nameOf = (character: string) =>
  character === "\t" ? "\\t"
  : character === "\r" ? "\\r"
  : `\\u{${character.codePointAt(0)!.toString(16)}}`;

const widthOf = (code: number) => (code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4);

/** `text` with each hidden character spelled out. A line break stays one. */
export const spelled = (text: string) => spelledWith(text, []).text;
/** The same for code, where a tab is the room before a line and nothing hidden. */
export const spelledCode = (text: string) => text.split("\t").map(spelled).join("\t");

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
