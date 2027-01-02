import type * as Servo from "servo-protocol";
import { type Attached, isTerminal } from "./attach";
import type { Content } from "./files";
import { type Name, namesOf } from "./names";
import { titled } from "./words";
import { type Pictures, urlOf } from "./pictures";
import type { Ref } from "./refs";
import { spelled } from "./seen";

/** A file or a folder that a message names, which is shown by its icon and its name. */
export interface Mention {
  isFolder: boolean;
  /** Whether it is what a terminal showed. */
  isTerminal?: boolean;
  /** From the folder of the session on, or absolute. What was copied has none. */
  path: string | null;
  lines: [first: number, last: number] | null;
  /** Its name, for the icon. */
  name: string;
  /** Where it is, which the text does not show. */
  tip: string;
  /** The pull request, the issue, or the session that it is. */
  ref?: Ref;
  /** What the message has of something without a path. */
  held?: { id: object | string; read: () => Promise<Content> };
  /** It is a skill or an agent and no file. */
  called?: Called;
}

/** A skill or an agent, by a name that can be read and the one that it has. */
export interface Called {
  is: "skill" | "agent";
  name: string;
  of: string;
}

export interface Said extends Pick<Name, "from" | "to" | "path" | "isMark" | "isQuoted"> {
  sign?: Name["sign"];
  /** Up to the next space, where the text is still typed. */
  end?: number;
  mention?: Mention | undefined;
  called?: Called;
}

const baseOf = (path: string) => path.slice(path.replace(/\/$/, "").lastIndexOf("/") + 1).replace(/\/$/, "");

/** The file at `path` and its lines in words. */
export function placed(path: string, lines: [number, number] | null, isPart = false): string {
  if (!lines) return path;
  const [first, last] = lines;
  return `${path}, ${isPart ? "part of " : ""}${last > first ? `lines ${first} to ${last}` : `line ${first}`}`;
}

/** What `it` is in the text, which has attached it. */
export function mentionOf(it: Attached): Mention {
  const { path, name, excerpt, remark } = it;
  const lines: Mention["lines"] = excerpt && it.is === "lines" ? [excerpt.first, excerpt.last] : remark ? [remark.first, remark.last] : null;
  const own = { isFolder: it.is === "folder", path, lines, name, tip: placed(path ?? name, lines, !!excerpt?.part) + (remark ? `, from #${remark.pull}${remark.author ? `. ${spelled(remark.author)}: ${spelled(remark.text ?? "")}` : ""}` : "") };
  if (path !== null) return own;
  if (it.shown !== undefined) return shownBy(it.tag.slice(1), it, it.shown);
  const read = async (): Promise<Content> => {
    const url = urlOf(it);
    return url ? { is: "picture", url, isLent: true } : { is: "words", text: "This file has no lines to show." };
  };
  return { ...own, held: { id: it, read } };
}

const shownBy = (name: string, id: object | string, text: string): Mention =>
  ({ isFolder: false, isTerminal: true, path: null, lines: null, name, tip: "From a terminal", held: { id, read: async () => ({ is: "words", text }) } });

/** A skill or an agent that is called `name`, where the message field names it. */
export function calledAs(is: "skill" | "agent", { from, to, end }: { from: number; to: number; end?: number }, of: string): Said {
  // Without the Agent Plugin that it is from.
  const name = titled(of.split(":").at(-1)!);
  const called = { is, name, of };
  return { from, to, path: `${is} ${of}`, ...(end === undefined ? {} : { end }), called, mention: { isFolder: false, path: null, lines: null, name, tip: "", called } };
}

/** What Servo keeps of a message. */
type Kept = Pick<Servo.UserBlock, "agents" | "files" | "attachments"> & {
  /** What went with it, by where it came from. */
  beside?: ReadonlyMap<string, string>;
};

/** The same for `name` in a message that was sent. */
function sentMention(name: Name, block: Kept, pictures: Pictures | undefined, used: Set<Servo.AttachedFile>): Mention | undefined {
  if (name.sign !== "@") return undefined;
  const shown = isTerminal(name.path) && block.beside?.get(name.path);
  if (typeof shown === "string") return shownBy(name.path, `${name.path} ${shown}`, shown);
  const is = (path: string) => path === name.path || path.endsWith(`/${name.path}`);
  const file = block.files?.find((it) => (!it.kind || it.kind === "file") && is(it.path));
  if (file) return { isFolder: false, path: file.path, lines: name.lines, name: baseOf(file.path), tip: placed(file.path, name.lines) };
  // Servo keeps the name without its folders, and the files in the order of the text.
  const fitting = (block.attachments ?? []).filter((it) => it.name && (is(it.name) || baseOf(it.name) === baseOf(name.path)));
  const stored = fitting.find((it) => !used.has(it)) ?? fitting[0];
  if (stored) {
    used.add(stored);
    const read = async (): Promise<Content> => {
      const url = stored.media_type.startsWith("image/") ? await pictures?.of(stored.blob, stored.media_type) : null;
      return url ? { is: "picture", url, isLent: true } : { is: "words", text: "This file has no lines to show." };
    };
    return { isFolder: false, path: null, lines: null, name: baseOf(stored.name!), tip: name.path, held: { id: stored.blob, read } };
  }
  // Servo sends the name of a folder as it was typed.
  return name.path.endsWith("/") && baseOf(name.path) ? { isFolder: true, path: name.path, lines: null, name: baseOf(name.path), tip: name.path } : undefined;
}

/** What `text` names of the `files` that go with it, or of what Servo keeps of it once it was sent. */
export function saidIn(text: string, files: Attached[], kept?: Kept, pictures?: Pictures): Said[] {
  const used = new Set<Servo.AttachedFile>();
  return namesOf(text).flatMap((it) => {
    const own = files.find((one) => one.tag === text.slice(it.from, it.end) || one.tag === text.slice(it.from, it.to));
    const mention = own ? mentionOf(own) : kept && sentMention(it, kept, pictures, used);
    const isKnown = it.sign === "#" ? kept?.files?.some((one) => one.path === `#${it.path}`) : it.sign === "@" && kept?.agents?.includes(it.path);
    return mention || isKnown ? [{ ...it, mention, ...(!mention && it.sign === "@" ? { called: { is: "agent", name: titled(it.path), of: it.path } as const } : {}) }] : [];
  });
}

/** `text` of a mention that is called `label`: what is not seen before it and after it, or all of it where the text does not have the label. */
export function aroundLabel(text: string, label: string): [before: string, after: string] | null {
  const at = text.indexOf(label);
  return at < 0 ? null : [text.slice(0, at), text.slice(at + label.length)];
}

/** `text` of a mention in parts. The sign, the folders, and quotes stay in it and are not seen. */
export function piecesOf(text: string, { path }: Pick<Name, "path">): { text: string; isHidden: boolean }[] {
  const at = text.indexOf(path, 1);
  const base = baseOf(path);
  const from = at + path.replace(/\/$/, "").length - base.length;
  const rest = text.slice(from + base.length);
  const lines = /:\d+(-\d+)?$/.exec(rest)?.[0] ?? "";
  return [
    { text: text.slice(0, from), isHidden: true }, { text: base, isHidden: false },
    { text: rest.slice(0, rest.length - lines.length), isHidden: true }, { text: lines, isHidden: false },
  ].filter((it) => it.text);
}
