/** Something that a message names: a file or an agent after an `@`, an issue after a `#`, or a session after an `&`. */
export interface Name {
  /** Where it is in the text, without the punctuation of the sentence around it. */
  from: number;
  to: number;
  /** Where Servo is told to look: up to the next space, because a path may end in a dot. */
  end: number;
  sign: "@" | "#" | "&";
  /** Whether it is in quotes, which is the title of a session and not its ID. */
  isQuoted?: boolean;
  /** Whether it is something on the page beside the conversation. */
  isMark?: boolean;
  /** What comes after the sign, without quotes and line numbers. */
  path: string;
  lines: [first: number, last: number] | null;
}

const NAME = /(?<!\S)(?:@"([^"\n]+)"(?::(\d+)(?:-(\d+))?)?|@([^\s"]\S*)|#(\d+)(?![\p{L}\p{N}_])|&"([^"\n]*[^"\s][^"\n]*)"|&(0[0-9A-Za-z]{3,25})(?![\p{L}\p{N}_-]))/gu;
const AFTER = /[.,;:!?)\]}'"]+$/;
const LINES = /:(\d+)(?:-(\d+))?$/;

/** What `text` names, in the order that it does. A line for the shell names nothing. */
export function namesOf(text: string): Name[] {
  if (text.startsWith("!")) return [];
  return [...text.matchAll(NAME)].flatMap((found): Name[] => {
    const from = found.index;
    const end = from + found[0].length;
    const [, quoted, first, last, word, number, title, id] = found;
    if (number) return [{ from, to: end, end, sign: "#", path: number, lines: null }];
    if (title || id) return [{ from, to: end, end, sign: "&", path: title ?? id!, lines: null, ...(title ? { isQuoted: true } : {}) }];
    if (quoted) return [{ from, to: end, end, sign: "@", path: quoted, lines: linesOf(first, last) }];
    const bare = word!.replace(AFTER, "");
    if (!bare) return [];
    const cut = LINES.exec(bare);
    const path = cut ? bare.slice(0, cut.index) : bare;
    if (!path) return [];
    return [{ from, to: from + 1 + bare.length, end, sign: "@", path, lines: cut ? linesOf(cut[1], cut[2]) : null }];
  });
}

function linesOf(first?: string, last?: string): [number, number] | null {
  if (!first) return null;
  const from = Number(first);
  const to = last ? Number(last) : from;
  return from > 0 && to >= from ? [from, to] : null;
}

/** A skill that a message names with a `/`, without the punctuation of the sentence after it. */
export interface Skill { from: number; to: number; name: string }

/** What can be a skill in `text`. An address and a path are none. */
export const skillsOf = (text: string): Skill[] =>
  [...text.matchAll(/(?<!\S)\/(\p{L}[\p{L}\p{N}\-_:]*)(?=[.,;:!?)\]}'"]*(?:\s|$))/gu)].map((it) => {
    const name = it[1]!.replace(/:+$/, "");
    return { from: it.index, to: it.index + 1 + name.length, name };
  });

/** `path` as a message names it. */
export function tagOf(path: string, lines?: [number, number] | null): string {
  const isPlain = !/[\s"]/.test(path) && !AFTER.test(path) && !LINES.test(path);
  const range = lines ? `:${lines[0]}${lines[1] > lines[0] ? `-${lines[1]}` : ""}` : "";
  return `@${isPlain ? path : `"${path}"`}${range}`;
}

/** Text that the owner did not type for this message. */
export interface Mark {
  from: number;
  to: number;
  /** `pasted` names nothing. What came `back` to the field names only what is in the project. */
  is: "pasted" | "back";
}
export type How = "typed" | Mark["is"];

/** Where `marks` are once `was` has become `now`, by a change that was made in one place. */
export function moved(marks: Mark[], was: string, now: string, how: How): Mark[] {
  const most = Math.min(was.length, now.length);
  let from = 0;
  while (from < most && was[from] === now[from]) from += 1;
  let same = 0;
  while (same < most - from && was[was.length - 1 - same] === now[now.length - 1 - same]) same += 1;
  const end = was.length - same;
  const by = now.length - was.length;
  const kept = marks.flatMap((it) => [
    { ...it, to: Math.min(it.to, from) }, { ...it, from: Math.max(it.from, end) + by, to: it.to + by },
  ]);
  if (how !== "typed") kept.push({ from, to: now.length - same, is: how });
  return kept.filter((it) => it.from < it.to);
}
