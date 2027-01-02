import type * as Servo from "servo-protocol";
import type { Shot } from "../pictures";
import { Store } from "../store";

export interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Something on a page, as `inside.ts` finds it. All of it but `what` is the page's own. */
export interface Thing {
  /** Its number, for as long as the page is there. */
  id: number;
  /** What kind of thing it is, such as `Button`. */
  what: string;
  name: string;
  selector: string;
  text: string;
  html: string;
  /** From the start of the page, wherever that is scrolled to. */
  box: Box;
}

export type Tool = "element" | "area" | "draw";

/** Something that the owner marked on a page. */
export interface Mark {
  kind: Tool;
  /** What a message calls it, without the `#`. */
  tag: string;
  name: string;
  what: string;
  /** What the owner says about it. Without that it is only named in the message. */
  note: string | null;
  address: string;
  box: Box;
  thing?: Thing;
  /** What was drawn, as a path from the start of the page. */
  path?: string;
  /** What is in an area. */
  holds?: string[];
  /** Base64 of a PNG of it, for what has no element. */
  picture?: string;
  /** What finds the smallest part of the page that holds all of an area. */
  within?: string;
}

/** A page that the owner can mark things on: one in the browser, or a canvas. */
export interface Markable {
  readonly address: string;
  /** Another answer means that the page is not the same as before. */
  stamp(): Promise<string | null>;
  scrolled(): Promise<[number, number] | null>;
  dots(): Promise<{ tag: string; box: Box }[] | null>;
  thingAt(x: number, y: number): Promise<Thing | null>;
  /** What can be called something with `typed` in it, and otherwise what stands out. */
  things(typed: string, most: number): Promise<Thing[] | null>;
  within(box: Box): Promise<string[] | null>;
  /** What finds the smallest part that holds all of `box`. */
  around?(box: Box): Promise<string | null>;
  wheel(at: [number, number], deltaX: number, deltaY: number): Promise<unknown>;
  /** All of it, for a page that can't be seen under what marks it. */
  picture?(): Promise<Blob>;
  /** A part of it. Without this, an area goes with the names of what is in it alone. */
  cutOut?(box: Box): Promise<Shot>;
  readonly sized?: [number, number] | null;
}

/** What the page shows for a mark. */
export interface Pin {
  tag: string;
  n: number;
  isDone: boolean;
  kind: Tool;
  box: Box;
  id?: number;
  selector?: string;
  path?: string;
}

const MOST = 20;
const TAG_MOST = 24;
/** Where the words come from that go beside the message, for a page in the browser and for a canvas. */
const FROM = ["browser", "canvas"] as const;
export const isOfPage = (from: string) => (FROM as readonly string[]).includes(from);
const CANVAS = "canvas:";
/** What stands for the address of the canvas `name`, which has none. */
export const canvasAddress = (name: string) => `${CANVAS}${name}`;
const HEAD = "Marked on the page:";
const LIST = /(?:^|\n\n)Marked on the page:\n((?:\d+\. #\S+: [^\n]*(?:\n|$))+)$/u;
const LINE = /^(\d+)\. #(\S+): (.*)$/u;
const TAGS = /(?<!\S)#(\p{L}[\p{L}\p{N}-]*)/gu;

/**
 * What a message calls `name`. It stands among the owner's words, and the page chose it, so little is left of it:
 * a few letters, which begin with one so that it is not taken for the number of an issue.
 */
export function tagFor(name: string, what: string): string {
  const slug = (text: string) => text.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-|-$/g, "");
  const own = slug(name);
  const whole = /^\p{L}/u.test(own) ? own : [slug(what) || "part", own].filter(Boolean).join("-");
  const short = whole.slice(0, TAG_MOST + 1);
  return (short.length > TAG_MOST ? short.slice(0, Math.max(short.lastIndexOf("-"), 0) || TAG_MOST) : short).replace(/-$/, "");
}

/** The page without the place in it. */
export const pageOf = (address: string) => address.replace(/#.*$/, "");

/** Where `text` names something that could be on the page. */
export function tagsIn(text: string): { tag: string; from: number; to: number }[] {
  if (text.startsWith("!")) return [];
  return [...text.matchAll(TAGS)].map((it) => ({ tag: it[1]!.replace(/-$/, ""), from: it.index, to: it.index + it[0].replace(/-$/, "").length }));
}

/** The words of a message, and what it says about what was marked. */
export function split(message: string): { text: string; notes: { n: number; tag: string; note: string }[] } {
  const found = LIST.exec(message);
  if (!found) return { text: message, notes: [] };
  const notes = found[1]!.trimEnd().split("\n").flatMap((it) => {
    const line = LINE.exec(it);
    return line ? [{ n: Number(line[1]), tag: line[2]!, note: line[3]! }] : [];
  });
  return { text: message.slice(0, found.index), notes };
}

/** `text` with what the owner says about each of `marks`. It is what they wrote, and nothing of the page but the short names. */
export function joined(text: string, marks: Mark[]): string {
  const lines = marks.flatMap((it, at) => (it.note === null ? [] : `${at + 1}. #${it.tag}: ${it.note}`));
  return lines.length ? `${text ? `${text}\n\n` : ""}${HEAD}\n${lines.join("\n")}` : text;
}

const pictureName = (it: Mark) => `${it.tag}.png`;

/** What a message is sent with for `marks`: what the page says about them, which are not the owner's words, and pictures. */
export function loadFor(marks: Mark[]): { beside: Servo.OutsideText[]; pictures: { name: string; data: string }[] } {
  if (!marks.length) return { beside: [], pictures: [] };
  // One line of JSON for each, so that nothing in a page can look like another one.
  const line = ({ tag, name, what, address, thing, holds, within, picture, ...it }: Mark, at: number) => JSON.stringify({
    n: at + 1, tag: `#${tag}`, what, name, ...(address.startsWith(CANVAS) ? { canvas: address.slice(CANVAS.length) } : { page: address }),
    ...(thing ? { selector: thing.selector, text: thing.text, html: thing.html } : {}),
    ...(within ? { within } : {}), ...(holds?.length ? { holds } : {}), ...(picture ? { picture: pictureName({ tag } as Mark) } : {}),
    ...(it.kind === "element" ? {} : { box: it.box }),
  });
  return {
    beside: FROM.flatMap((from) => {
      const lines = marks.flatMap((it, at) => (it.address.startsWith(CANVAS) === (from === "canvas") ? line(it, at) : []));
      return lines.length ? { from, text: lines.join("\n") } : [];
    }),
    pictures: marks.flatMap((it) => (it.picture ? { name: pictureName(it), data: it.picture } : [])),
  };
}

/** What such words say of each mark, or null when they are not of this kind. */
export function readBeside(text: string): { n: number; tag: string; name: string; what: string; address: string; thing?: Thing }[] | null {
  try {
    return text.split("\n").map((line) => {
      const it = JSON.parse(line);
      if (typeof it.n !== "number" || typeof it.tag !== "string" || typeof it.name !== "string") throw new Error("not a mark");
      const box = { x: 0, y: 0, width: 0, height: 0 };
      return {
        n: it.n, tag: it.tag.slice(1), name: it.name, what: String(it.what ?? ""), address: it.canvas ? canvasAddress(String(it.canvas)) : String(it.page ?? ""),
        ...(it.selector ? { thing: { id: 0, what: String(it.what ?? ""), name: it.name, selector: String(it.selector), text: String(it.text ?? ""), html: String(it.html ?? ""), box } } : {}),
      };
    });
  } catch {
    return null;
  }
}

/** What the owner marked for the next message, and what the ones before still say on the page. */
export class Marks extends Store {
  /** What was marked or named, in that order. What is only named counts while the text names it. */
  private all: Mark[] = [];
  /** What the list offered last, which the text can name. */
  private offered = new Map<string, Mark>();
  /** What went with messages that Servo has not answered, or just did. */
  sent: Mark[] = [];
  isDone = false;
  /** The names behind the tags of what was sent from here. */
  readonly names = new Map<string, string>();

  constructor(private readonly tell: () => void) {
    super();
  }

  private says() {
    this.changed();
    this.tell();
  }

  /** What goes with `text`. */
  of(text: string): Mark[] {
    if (!this.all.length) return this.all;
    const named = new Set(tagsIn(text).map((it) => it.tag));
    return this.all.filter((it) => it.note !== null || named.has(it.tag));
  }

  /** Where `text` names one, to color it. */
  named(text: string): { from: number; to: number }[] {
    if (!this.all.length) return [];
    return tagsIn(text).filter((it) => this.all.some((one) => one.tag === it.tag));
  }

  /** `text` may name something that was offered. */
  look(text: string) {
    if (!this.offered.size) return;
    for (const { tag } of tagsIn(text)) {
      const it = this.offered.get(tag);
      if (it && !this.all.some((one) => one.tag === tag)) this.all = [...this.all, it];
    }
  }

  /** Let the text name `things`, and say what each is called. */
  offer(things: Thing[], address: string): Mark[] {
    const marks = things.map((thing): Mark => {
      const known = this.all.find((it) => it.thing?.selector === thing.selector && it.address === address);
      return known ?? { kind: "element", tag: "", name: thing.name, what: thing.what, note: null, address, box: thing.box, thing };
    });
    this.offered.clear();
    for (const it of marks) {
      if (!it.tag) it.tag = this.free(it.name, it.what);
      this.offered.set(it.tag, it);
    }
    return marks;
  }

  private free(name: string, what: string): string {
    const tag = tagFor(name, what);
    const isFree = (it: string) => !this.offered.has(it) && !this.all.some((one) => one.tag === it) && !this.sent.some((one) => one.tag === it);
    if (isFree(tag)) return tag;
    for (let n = 2; ; n += 1) if (isFree(`${tag}-${n}`)) return `${tag}-${n}`;
  }

  get isFull() {
    return this.all.length >= MOST;
  }

  /** Mark something. It answers what the text can call it. */
  add(it: Omit<Mark, "tag">): Mark {
    const mark = { ...it, note: it.note === null ? null : flat(it.note), tag: this.free(it.name, it.what) };
    this.all = [...this.all, mark];
    this.says();
    return mark;
  }

  /** Say something else about it. */
  change(mark: Mark, note: string) {
    this.all = this.all.map((it) => (it === mark ? { ...it, note: flat(note) } : it));
    this.says();
  }

  drop(mark: Mark) {
    this.all = this.all.filter((it) => it !== mark);
    this.offered.delete(mark.tag);
    this.says();
  }

  /** `text` without the names of `mark`. */
  static without(text: string, { tag }: Mark): string {
    for (const it of tagsIn(text).reverse()) if (it.tag === tag) text = text.slice(0, it.from) + text.slice(it.to).replace(/^ /, "");
    return text;
  }

  /** They go with `text`, and the next message begins with none. */
  take(text: string): Mark[] {
    const marks = this.of(text);
    this.all = [];
    this.offered.clear();
    if (!marks.length) return marks;
    if (this.isDone) this.sent = [];
    this.isDone = false;
    this.sent = [...this.sent, ...marks];
    for (const it of marks) this.names.set(it.tag, it.name);
    this.says();
    return marks;
  }

  /** The message that they went with came back. */
  back(marks: Mark[]) {
    if (!marks.length) return;
    this.sent = this.sent.filter((it) => !marks.includes(it));
    this.all = [...marks, ...this.all];
    this.says();
  }

  /** Take over what came with a message that another surface sent. It says whether it was of this kind. */
  took(beside: Servo.OutsideText[], notes: { n: number; note: string }[]): boolean {
    const marks = beside.flatMap((it) => (isOfPage(it.from) ? (readBeside(it.text) ?? []) : [])).sort((a, b) => a.n - b.n).map(({ n, ...it }): Mark => ({
      ...it, kind: "element", note: notes.find((one) => one.n === n)?.note ?? null, box: { x: 0, y: 0, width: 0, height: 0 },
    }));
    this.back(marks);
    return marks.length > 0;
  }

  /** The turn that read them is over. */
  ended(isDone: boolean) {
    if (!this.sent.length || this.isDone) return;
    if (isDone) this.isDone = true;
    else this.sent = [];
    this.says();
  }

  /** Those that went with a message and are on the canvas `name`, or in the browser. */
  sentOn = (name: string | null) => this.sent.filter((it) => (name === null ? !it.address.startsWith(CANVAS) : it.address === canvasAddress(name)));
  clear(these: Mark[]) {
    this.sent = this.sent.filter((it) => !these.includes(it));
    this.isDone &&= this.sent.length > 0;
    this.says();
  }

  /** What on `page` can be called something with `typed` in it, while the message says `text`. */
  async on(page: Markable, typed: string, text: string): Promise<Mark[]> {
    const { address } = page;
    const marked = typed ? [] : this.of(text).filter((it) => it.kind === "element" && it.address === address);
    const things = (await page.things(typed, 8)) ?? [];
    return this.offer([...marked.flatMap((it) => it.thing ?? []), ...things.filter((it) => !marked.some((one) => one.thing?.selector === it.selector))], address);
  }

  /** What the page at `address` shows, while the message says `text`. */
  pins(address: string, text: string): Pin[] {
    const page = pageOf(address);
    const pins = (marks: Mark[], isDone: boolean) => marks.flatMap((it, at): Pin[] => {
      if (pageOf(it.address) !== page || !it.box.width) return [];
      const { thing, path } = it;
      return [{ tag: it.tag, n: at + 1, isDone, kind: it.kind, box: it.box, ...(thing ? { id: thing.id, selector: thing.selector } : {}), ...(path ? { path } : {}) }];
    });
    return [...pins(this.sent, this.isDone), ...pins(this.of(text), false)];
  }
}

const flat = (text: string) => text.replace(/\s+/g, " ").trim();
