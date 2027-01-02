import type * as Servo from "servo-protocol";
import { type How, type Mark, type Name, type Skill, moved, namesOf, skillsOf, tagOf } from "./names";
import { isOfPage } from "./browser/marks";
import { type Said, mentionOf } from "./mention";
import { Problem, type Server } from "./server";

/** Something that goes with a message, and that its text names. */
export interface Attached {
  /** As the text names it, such as `@limit.rs:22-26`. */
  tag: string;
  name: string;
  /** From the project on, or absolute when it is elsewhere. What was copied has none. */
  path: string | null;
  is: "picture" | "pdf" | "audio" | "text" | "lines" | "folder" | "terminal" | "remark";
  /** Base64 of a file that is sent whole. A text is read by Servo when the message is sent. */
  data?: string | undefined;
  media?: string | undefined;
  bytes?: number | undefined;
  /** What goes with the message as it was seen: lines, or a whole text from outside the project. */
  excerpt?: Servo.Excerpt | undefined;
  /** What somebody wrote on GitHub, which goes beside the message and not as the owner's words. */
  remark?: Remark | undefined;
  /** What a terminal showed. */
  shown?: string | undefined;
  /** What Servo holds of a message that another surface sent and that was taken back here. */
  staged?: string | undefined;
}

/** Lines of a pull request, with what somebody said about them. */
export interface Remark {
  pull: number;
  path: string;
  first: number;
  last: number;
  code: string;
  author?: string;
  text?: string;
}
/** Where the words come from that go beside the message for them. */
export const FROM_GITHUB = "github";

/** What a message is sent with beside its text. */
export interface Load {
  files: Attached[];
  excerpts: Servo.Excerpt[];
  /** What terminals showed and what others wrote on GitHub, which are not the owner's words. */
  beside: Servo.OutsideText[];
  /** Where the text names something that Servo reads, in bytes. */
  expand: Servo.Range_of_uint[];
}

/** What came from outside: a path, or the bytes of something that has none. */
export type Given = { path: string } | { name: string; bytes: Uint8Array };

const TERMINAL = "terminal";
/** Whether `from` is how a message names what a terminal showed, such as `terminal-2`. */
export const isTerminal = (from: string) => /^terminal(-\d+)?$/.test(from);

const FILE_MOST = 32 * 1024 * 1024;
/** What Servo holds at most for one message. */
const FILES_MOST = 128 * 1024 * 1024;
const LINES_MOST = 20;
const PAST_MOST = 500;

const kindOf = (media: string): Attached["is"] =>
  media.startsWith("image/") ? "picture" : media.startsWith("audio/") ? "audio" : "pdf";
const baseOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);
const isInside = (path: string | null): path is string => path !== null && !path.startsWith("/");
const rangeOf = ({ is, excerpt, remark }: Omit<Attached, "tag">): [number, number] | null =>
  excerpt && is === "lines" ? [excerpt.first, excerpt.last] : remark ? [remark.first, remark.last] : null;
const isSame = (one: Omit<Attached, "tag">, other: Omit<Attached, "tag">) =>
  one.path === other.path && one.data === other.data && one.staged === other.staged && one.shown === other.shown && one.excerpt?.text === other.excerpt?.text &&
  JSON.stringify(one.remark) === JSON.stringify(other.remark) &&
  !!one.excerpt?.old === !!other.excerpt?.old && !!one.excerpt?.part === !!other.excerpt?.part;

const allOf = (path: string, text: string): Servo.Excerpt => ({ path, first: 1, last: text.replace(/\n$/, "").split("\n").length, text });

function textOf(bytes: Uint8Array): string | null {
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    return text.includes("\0") ? null : text;
  } catch {
    return null;
  }
}
/** A text that a browser gave, which says no path. This one can't be taken for a file of the project. */
const textFrom = (name: string, text: string): Omit<Attached, "tag"> =>
  ({ name, path: null, is: "text", excerpt: allOf(`/uploaded/${name}`, text) });

export function base64Of(bytes: Uint8Array): string {
  let text = "";
  for (let at = 0; at < bytes.length; at += 0x8000) text += String.fromCharCode(...bytes.subarray(at, at + 0x8000));
  return btoa(text);
}

/**
 * What the draft of a session has attached. The text is what counts: a file is attached while its
 * name stands in it, so taking either away takes the other, and undoing brings both back.
 */
export class Attachments {
  /** By how the text names it. What was named once stays until the message is sent. */
  private held = new Map<string, Attached>();
  /** The names that were looked up and are none. */
  private none = new Set<string>();
  /** What goes along without a name in the text: words of others, which were picked in another app. */
  quotes: Servo.OutsideText[] = [];
  private asking = new Map<string, Promise<void>>();
  private marks: Mark[] = [];
  /** The marks that a text had, for when undoing brings it back. */
  private past = new Map<string, Mark[]>();
  private adding: Promise<unknown> = Promise.resolve();
  private toAdd = 0;
  private pasted = 0;

  constructor(
    private readonly server: () => Server, private readonly folder: () => string,
    private readonly changed: () => void,
  ) {}

  /** The text went from `was` to `now`. */
  edited(was: string, now: string, how: How | "undone") {
    if (this.marks.length) this.keep(was);
    this.marks = how === "undone" ? (this.past.get(now) ?? []) : moved(this.marks, was, now, how);
  }

  private keep(text: string) {
    this.past.set(text, this.marks);
    if (this.past.size > PAST_MOST) this.past.delete(this.past.keys().next().value!);
  }

  private markOf(it: Name): Mark["is"] | null {
    return this.marks.find((mark) => mark.from <= it.from && mark.to > it.from)?.is ?? null;
  }

  private at(text: string, it: Name): Attached | undefined {
    const own = this.held.get(text.slice(it.from, it.end)) ?? this.held.get(text.slice(it.from, it.to));
    // Servo is told to read a text only where the owner named it.
    return (own?.is === "text" || own?.is === "folder") && this.markOf(it) === "pasted" ? undefined : own;
  }

  /** The skills that `text` names, of those that there are. One in what was pasted is text. */
  skillsIn(text: string, isSkill: (name: string) => boolean): Skill[] {
    return skillsOf(text).filter((it) => isSkill(it.name) && !this.marks.some((mark) => mark.is === "pasted" && mark.from < it.to && mark.to > it.from));
  }

  /** The agents that `text` names, of those that there are. A path is always a file's. */
  agentsIn(text: string, isAgent: (name: string) => boolean): Name[] {
    return namesOf(text).filter((it) => it.sign === "@" && !it.lines && text[it.from + 1] !== '"' && isAgent(it.path) && !this.at(text, it) && this.markOf(it) !== "pasted");
  }

  /** What `text` has attached, in the order that it names it. */
  of(text: string): Attached[] {
    if (!this.held.size) return [];
    return [...new Set(namesOf(text).flatMap((it) => this.at(text, it) ?? []))];
  }

  /** The names in `text` that stand for something, to draw them. */
  named(text: string): Said[] {
    return namesOf(text).flatMap((it): Said[] => {
      const own = this.at(text, it);
      return own ? [{ ...it, mention: mentionOf(own) }] : it.sign !== "@" && this.markOf(it) !== "pasted" ? [it] : [];
    });
  }

  /** Look up the files that `text` names and that are not known yet. */
  look(text: string): Promise<unknown> {
    const names = namesOf(text).filter((it) => it.sign === "@" && !this.at(text, it));
    return Promise.all(names.map((it) => {
      const tag = text.slice(it.from, it.to);
      const mark = this.markOf(it);
      if (mark === "pasted" || this.none.has(tag)) return undefined;
      // Outside of the project only what was typed for this message counts.
      if (mark === "back" && /^(\/|~\/|(.*\/)?\.\.(\/|$))/.test(it.path)) return undefined;
      const known = this.asking.get(tag);
      if (known) return known;
      const asked = this.read(it.path).then(
        (found) => {
          const own = it.lines ? this.linesOf(found, it.lines) : this.fileOf(found);
          // A text from outside the project is only given, by dropping it or the like.
          const one = own?.excerpt && !isInside(own.path) ? null : own;
          if (one) this.held.set(tag, { ...one, tag });
          else this.none.add(tag);
          this.changed();
        },
        (error: unknown) => {
          const { code } = Problem.of(error);
          // A folder has nothing to attach. Its name goes as it was typed.
          if (code === "invalid" && /[^/.]\/$/.test(it.path) && isInside(it.path)) {
            this.held.set(tag, { tag, name: baseOf(it.path.slice(0, -1)), path: it.path, is: "folder" });
            return this.changed();
          }
          // Servo says why when the message is sent, and a link that broke says nothing of the file.
          if (code !== "gone") this.none.add(tag);
        },
      ).finally(() => this.asking.delete(tag));
      this.asking.set(tag, asked);
      return asked;
    }));
  }

  /** A file may be there by now. */
  lookAgain() {
    this.none.clear();
  }

  private read(path: string): Promise<Servo.FileToAttach> {
    return this.server().ask("files.attach", { folder: this.folder(), path });
  }

  private fileOf({ name, path, content }: Servo.FileToAttach): Omit<Attached, "tag"> | null {
    const { media_type: media, data_b64: data, bytes } = content;
    if (media && data) return { name, path, is: kindOf(media), data, media, bytes };
    const { text } = content;
    if (text == null) return null;
    const own = { name, path, is: "text" } as const;
    if (isInside(path)) return own;
    // Servo reads no text from there for a message, so what is in it goes along.
    return { ...own, excerpt: allOf(path, text) };
  }

  private linesOf({ name, path, content }: Servo.FileToAttach, [first, last]: [number, number]): Omit<Attached, "tag"> | null {
    const all = content.text?.replace(/\n$/, "").split("\n");
    if (!all || last > all.length) return null;
    const text = all.slice(first - 1, last).join("\n");
    return { name, path, is: "lines", excerpt: { path, first, last, text } };
  }

  /** How the text names `it`: by its name, with as many of its folders as tell it from the others. */
  private freeTag(it: Omit<Attached, "tag">): string {
    const lines = rangeOf(it);
    const isFree = (tag: string) => {
      const other = this.held.get(tag);
      return !other || isSame(other, it);
    };
    const parts = (it.path ?? it.name).split("/").filter(Boolean);
    for (let from = parts.length - 1; from >= 0; from -= 1) {
      const tag = tagOf(parts.slice(from).join("/"), lines);
      if (isFree(tag)) return tag;
    }
    // A number would name another file of the project, and this is still the path of this one.
    if (isInside(it.path)) {
      for (let path = `./${it.path}`; ; path = `./${path}`) {
        const tag = tagOf(path, lines);
        if (isFree(tag)) return tag;
      }
    }
    const [, stem, end] = /^(.*?)(\.[^.]*)?$/s.exec(it.name)!;
    for (let n = 2; ; n += 1) {
      const tag = tagOf(`${stem}-${n}${end ?? ""}`, lines);
      if (isFree(tag)) return tag;
    }
  }

  /**
   * Attach files, which are named by what `put` is given. It is called once, with nothing when there
   * is a problem with one of them, because a message without it would say something else.
   */
  add(given: Given[], text: () => string, put: (tags: string) => void): Promise<void> {
    this.toAdd += 1;
    const adding = this.adding.then(async () => {
      const found: (Omit<Attached, "tag"> | string)[] = [];
      for (const it of given) found.push("path" in it ? await this.readWhole(it.path) : this.bytesOf(it));
      const all = [...this.of(text()), ...found.filter((it) => typeof it !== "string")];
      const over = overOf(all);
      if (over) throw new Problem(`${over.name} would put this message over 128 MiB of files`, "Send what is attached first.");
      const tags = found.map((it) => {
        if (typeof it === "string") return it;
        // Servo and the model know what is in the project by its path there.
        const tag = isInside(it.path) ? tagOf(it.path) : this.freeTag(it);
        return this.holds(tag, it);
      });
      put(`${tags.join(" ")} `);
    }).finally(() => {
      this.toAdd -= 1;
      this.changed();
    });
    this.adding = adding.catch(() => {});
    return adding;
  }

  /** The file at `path`, or its path as words when no message can carry it, such as an archive. */
  private async readWhole(path: string) {
    const words = `\`${path}\``;
    try {
      return this.fileOf(await this.read(path)) ?? words;
    } catch (error) {
      if (Problem.of(error).code === "invalid") return words;
      throw error;
    }
  }

  private bytesOf({ name: given, bytes }: { name: string; bytes: Uint8Array }): Omit<Attached, "tag"> {
    // The text of the message has to be able to say it.
    const name = given.replace(/["<>\p{Cc}]/gu, "_");
    if (bytes.length > FILE_MOST) {
      const size = Math.ceil(bytes.length / 1024 / 1024);
      throw new Problem(`${name} is ${size} MiB, over the 32 MiB limit for one attachment`, "Attach a smaller file.");
    }
    const media = mediaOf(bytes);
    if (!media) {
      const text = name && textOf(bytes);
      if (text) return textFrom(name, text);
      throw new Problem(`${name || "What you copied"} can't be attached`, "Pictures, PDFs and text can. For another file, write its path.");
    }
    // A picture that was copied has no name, or one that says nothing.
    const isNamed = name && !/^image\.\w+$/.test(name);
    if (!isNamed) this.pasted += 1;
    const own = isNamed ? name : `pasted-${this.pasted}.${media.split("/")[1]!.replace("jpeg", "jpg")}`;
    return { name: own, path: null, is: kindOf(media), data: base64Of(bytes), media, bytes: bytes.length };
  }

  /** What was read for a message that is gone goes with this one. */
  addAgain(it: Attached) {
    this.held.set(it.tag, it);
  }

  /** Name lines that the owner selected, as the text does then. */
  addLines(excerpt: Servo.Excerpt): string {
    const own = { name: baseOf(excerpt.path), path: excerpt.path, is: "lines", excerpt } as const;
    return this.holds(this.freeTag(own), own);
  }

  /** The same for something on GitHub. */
  addRemark(remark: Remark): string {
    const own = { name: baseOf(remark.path), path: remark.path, is: "remark", remark } as const;
    return this.holds(this.freeTag(own), own);
  }

  /** Name what a terminal showed. */
  addText(shown: string): string {
    const own = { name: TERMINAL, path: null, is: "terminal", shown } as const;
    return this.holds(this.freeTag(own), own);
  }

  private holds(tag: string, it: Omit<Attached, "tag">): string {
    this.held.set(tag, { ...it, tag });
    return tag;
  }

  /** `text` without the name of `it`. */
  without(text: string, it: Attached): string {
    for (const name of namesOf(text).reverse()) {
      if (this.at(text, name) !== it) continue;
      const rest = text.slice(name.to);
      text = text.slice(0, name.from) + (/(^|\s)$/.test(text.slice(0, name.from)) ? rest.replace(/^ /, "") : rest);
    }
    return text;
  }

  get isReading() {
    return this.toAdd > 0;
  }
  settled(): Promise<unknown> {
    return this.adding;
  }

  /** What goes with `text` when it is sent. */
  loadOf(text: string, skills: Skill[] = []): Load {
    const names = namesOf(text);
    const all = this.of(text);
    const lines = all.flatMap((it) => it.excerpt ?? []);
    if (lines.length > LINES_MOST) throw new Problem(`A message takes the lines of ${LINES_MOST} places at most`, "Send some of them first.");
    const bytes = new TextEncoder();
    const at = (end: number) => bytes.encode(text.slice(0, end)).length;
    const expand = names
      .filter((it) => {
        const own = this.at(text, it);
        return own ? own.is === "text" && !own.excerpt : this.markOf(it) !== "pasted";
      })
      .map((it) => ({ from: it.from, to: it.end }))
      // What looks like a skill in the name of a file is part of that.
      .concat(skills.filter((it) => !names.some((name) => name.from < it.to && name.end > it.from)))
      .sort((one, other) => one.from - other.from)
      .map((it) => ({ start: at(it.from), end: at(it.to) }));
    // Two files with the same bytes both go, because the text says the names of both.
    // One line of JSON for each, so that nothing in a comment can look like another one.
    const said = all.flatMap(({ tag, remark }) => (remark ? JSON.stringify({ tag, ...remark }) : []));
    const beside = all.flatMap((it) => (it.shown === undefined ? [] : { from: it.tag.slice(1), text: it.shown }));
    beside.push(...this.quotes);
    if (said.length) beside.push({ from: FROM_GITHUB, text: said.join("\n") });
    return { files: all.filter((it) => it.data || it.staged), excerpts: lines, expand, beside };
  }

  /**
   * Put a message that comes back before the draft `now`, and say what the field holds then. `own` is
   * what it had attached, and its names are changed where the draft uses them for something else.
   */
  before(now: string, text: string, own: Attachments): string {
    let { marks } = own;
    for (const name of namesOf(text).reverse()) {
      const it = own.at(text, name);
      if (!it) continue;
      const other = this.held.get(it.tag);
      if (!other || isSame(other, it)) {
        this.held.set(it.tag, it);
        continue;
      }
      const tag = this.holds(this.freeTag(it), it);
      const next = text.slice(0, name.from) + tag + text.slice(name.from + it.tag.length);
      marks = moved(marks, text, next, "typed");
      text = next;
    }
    // The field has no other place for these, and names in them are not the owner's.
    for (const { from, text: words } of own.quotes) {
      const was = text;
      text = `${text}\n\nFrom ${from}:\n\n${words.trim().replace(/^/gm, "> ")}`;
      marks = moved(marks, was, text, "pasted");
    }
    const start = now && text ? `${text}\n\n` : text;
    this.keep(now);
    this.marks = [...marks, ...this.marks.map((it) => ({ ...it, from: it.from + start.length, to: it.to + start.length }))];
    return start + now;
  }

  /** The same for `text`, which is what a command made of its `words`. Only those were typed. */
  asArguments(text: string, words: string): Attachments {
    const it = new Attachments(this.server, this.folder, this.changed);
    it.held = this.held;
    const typed = words && text.endsWith(words) ? text.length - words.length : text.length;
    if (typed) it.marks = [{ from: 0, to: typed, is: "pasted" }];
    return it;
  }

  /** What Servo gave back of a message that waited. It answers its text, which names all of it. */
  took({ text, attachments = [], excerpts = [], expand = [], beside = [] }: Servo.Taken): string {
    const names = namesOf(text);
    const coder = new TextEncoder();
    const typed = new Set(expand.map((it) => it.start));
    const isTyped = (it: Name) => typed.has(coder.encode(text.slice(0, it.from)).length);
    const lost: string[] = [];
    for (const { attachment_id: staged, name, kind = "", bytes } of attachments) {
      const own = { name: baseOf(name), path: null, is: kindOf(kind), media: kind, bytes, staged };
      const at = names.find((it) => !isTyped(it) && it.sign === "@" && !it.lines && (it.path === name || it.path === own.name));
      if (at) this.holds(text.slice(at.from, at.to), own);
      else lost.push(this.holds(this.freeTag(own), own));
    }
    for (const excerpt of excerpts) {
      const own = { name: baseOf(excerpt.path), path: excerpt.path, is: "lines", excerpt } as const;
      const at = names.find((it) =>
        !this.at(text, it) && it.lines?.[0] === excerpt.first && it.lines[1] === excerpt.last && `/${excerpt.path}`.endsWith(`/${it.path}`));
      if (at) this.holds(text.slice(at.from, at.to), own);
      else lost.push(this.holds(this.freeTag(own), own));
    }
    for (const it of beside) {
      if (isTerminal(it.from)) this.holds(`@${it.from}`, { name: TERMINAL, path: null, is: "terminal", shown: it.text });
      else if (it.from !== FROM_GITHUB && !isOfPage(it.from)) this.quotes.push(it);
    }
    this.marks = names.filter((it) => !isTyped(it) && !this.at(text, it)).map((it) => ({ from: it.from, to: it.end, is: "pasted" }));
    return [text, ...lost].filter(Boolean).join(" ");
  }

  /** The folder is another one, where the same names are other files. */
  moves() {
    this.none.clear();
    for (const [tag, it] of this.held) if (!it.data && !it.staged && !it.remark && it.shown === undefined && !(it.is === "text" && it.excerpt)) this.held.delete(tag);
  }

  /** `text` as it is kept on the disk: a file that only this window has could not be found again. */
  forDisk(text: string): string {
    const isFound = (it: Attached) => !it.remark && isInside(it.path) && tagOf(it.path, rangeOf(it)) === it.tag;
    return this.of(text).filter((it) => !isFound(it)).reduce((now, it) => this.without(now, it), text);
  }
}

/** The first file that has no room any more. */
function overOf(all: Omit<Attached, "tag">[]) {
  let total = 0;
  return all.find((it) => {
    if (!it.data) return false;
    total += it.bytes ?? 0;
    return total > FILES_MOST;
  });
}

/** What the first bytes say that a file is, of what a message can carry. */
export function mediaOf(bytes: Uint8Array): string | null {
  const text = String.fromCharCode(...bytes.subarray(0, 12));
  if (text.startsWith("\x89PNG\r\n\x1a\n")) return "image/png";
  if (text.startsWith("\xff\xd8\xff")) return "image/jpeg";
  if (/^GIF8[79]a/.test(text)) return "image/gif";
  if (/^RIFF[\s\S]{4}WEBP/.test(text)) return "image/webp";
  if (text.startsWith("%PDF-")) return "application/pdf";
  return null;
}
