import type * as Servo from "servo-protocol";
import { svgOf, widthOf } from "./canvas-look";
import { type Diagrams, canvasDiagrams } from "./diagram";
import { spelled } from "./seen";
import { Problem } from "./server";
import { Store } from "./store";
import type { Answering } from "./undo";
import { sentence } from "./words";

/** What a page says to the app, over a port of its own. A page can say any of it, also what makes no sense. */
interface Says {
  drawn?: unknown;
  failed?: unknown;
  seen?: { text?: unknown; errors?: unknown; log?: unknown };
  saves?: unknown;
  calls?: { id?: unknown; action?: unknown; input?: unknown };
  opens?: unknown;
  draws?: { id?: unknown; text?: unknown; width?: unknown };
}

/** An error of a page, and how often it came. */
export interface Failed {
  /** Its first line. */
  title: string;
  more: string;
  count: number;
}

/** So long a page has to be drawn, in milliseconds. Servo gives the command 5 seconds. */
const DRAWS = 4500;
/** So long one has to say what it shows. */
const SAYS = 2000;
/** The last time that a page saves something is kept after so long. */
const KEEPS = 300;
/** So many diagrams of a page wait at once, and so long is the text of one. */
const WAITING = 50;
const DIAGRAM = 50_000;
const ERRORS = 50;
const SAVED = 1024 * 1024;

const texts = (all: unknown, most: number) => (Array.isArray(all) ? all.slice(-most).map((it) => String(it).slice(0, 4000)) : []);

/** Who hears what a page says. */
type Hears = Pick<Canvases, "isDrawn" | "failed" | "saves" | "calls" | "links" | "isPlugin" | "draw">;

/** One page in its frame. */
export class Leaf {
  /** What the page said of itself so far. */
  errors: string[] = [];
  /** Settles once it is drawn, or has had long enough. */
  readonly drawn: Promise<void>;
  isDrawn = false;
  private port: MessagePort | null = null;
  private isDone: () => void = () => {};
  private looks: ((it: NonNullable<Says["seen"]> | null) => void)[] = [];
  /** How many of its diagrams are not drawn yet. */
  private waiting = 0;
  private saves: ReturnType<typeof setTimeout> | undefined;

  constructor(readonly id: number, readonly canvas: string, readonly page: Servo.CanvasPage, private readonly of: Hears) {
    this.drawn = new Promise((done) => (this.isDone = done));
    setTimeout(() => {
      if (!this.isDrawn && page.address) this.errors.push("The page of this canvas did not load. The server of its plugin may not answer.");
      this.isThere();
    }, DRAWS);
  }

  /** The frame is loaded, which it says once. Its page is given to it with the only way to talk to the app. */
  takes(frame: HTMLIFrameElement, theme: string) {
    if (this.port || !frame.contentWindow) return;
    const { port1, port2 } = new MessageChannel();
    this.port = port1;
    port1.onmessage = ({ data }: MessageEvent<Says>) => this.hears(data);
    const { html, styles = null, drawings = {}, saved = null, data = null, address } = this.page;
    // It has no origin that could be named. Only the document that the app put there is listening.
    frame.contentWindow.postMessage(address ? { address, theme } : { html, styles, drawings, saved, data, theme, isPlugin: this.of.isPlugin(this) }, "*", [port2]);
  }

  gives(data: unknown) {
    this.port?.postMessage({ data });
  }
  themed(theme: string) {
    this.port?.postMessage({ theme });
  }

  look(): Promise<NonNullable<Says["seen"]> | null> {
    if (!this.port) return Promise.resolve(null);
    return new Promise((done) => {
      this.looks.push(done);
      setTimeout(() => done(null), SAYS);
      this.port!.postMessage({ look: true });
    });
  }

  ends() {
    this.port?.close();
    this.port = null;
    this.isDone();
  }

  /** Its page is on another computer, which is all that there is to show. */
  isAway() {
    this.isThere();
  }

  private isThere() {
    if (this.isDrawn) return;
    this.isDrawn = true;
    this.isDone();
    this.of.isDrawn(this);
  }

  private hears(it: Says) {
    if (typeof it !== "object" || it === null) return;
    if ("drawn" in it) {
      this.errors = texts(it.drawn, ERRORS);
      this.isThere();
    } else if ("failed" in it) {
      if (this.errors.length >= ERRORS) this.errors.shift();
      this.errors.push(String(it.failed).slice(0, 4000));
      this.of.failed(this);
    } else if (it.seen) {
      for (const done of this.looks.splice(0)) done(it.seen);
    } else if ("saves" in it) {
      const { saves } = it;
      clearTimeout(this.saves);
      this.saves = setTimeout(() => this.of.saves(this, saves), KEEPS);
    } else if (it.calls) {
      const { id, action, input } = it.calls;
      void this.of.calls(this, String(action), input).then(
        (result) => this.port?.postMessage({ answer: { id, result } }),
        (error: unknown) => this.port?.postMessage({ answer: { id, problem: Problem.of(error).message } }),
      );
    } else if (it.draws) {
      const { id, text, width } = it.draws;
      const answers = (drawn: object) => this.port?.postMessage({ drawn: { id, ...drawn } });
      if (typeof text !== "string" || text.length > DIAGRAM || this.waiting >= WAITING) return answers({ problem: "It is too long, or there are too many at once." });
      this.waiting += 1;
      void this.of.draw(this, text, widthOf(width)).then(answers).finally(() => (this.waiting -= 1));
    } else if (typeof it.opens === "string") {
      this.of.links(it.opens);
    }
  }
}

interface Opening {
  isOpen: Promise<void>;
  ends(): void;
}

export interface Around {
  /** Ask the session, while it is open. */
  ask<M extends keyof Servo.SessionCalls>(method: M, params: Servo.SessionCalls[M]["params"]): Promise<Servo.SessionCalls[M]["reply"]>;
  /** Whether the owner has this session in view. */
  isInView(): boolean;
  /** Something was shown that they have not seen. The first one of a session opens the panel. */
  shows(name: string, isFirst: boolean): void;
  isFront(name: string): boolean;
  /** Go to the tab of one that the owner opened. */
  goes(name: string): void;
  /** The frame that a page is put into, or `null` where there is none. */
  has(): boolean;
  fails(problem: Problem): void;
  /** Let a frame go to a page that Servo passes on from the server of a plugin. */
  reaches?(address: string): Promise<void>;
}

/** The canvases of one session. The model writes their pages, or a plugin has them. */
export class Canvases extends Store {
  all: Servo.CanvasFacts[] = [];
  /** The pages in frames: the one that is shown, and the one that takes its place once it is drawn. */
  private leaves = new Map<string, Leaf[]>();
  private last = 0;
  /** Counts the diagrams, whose names must not meet on one page. Those that were kept have names from another time. */
  private drawn = Date.now();
  /** Counts how often the frames went, since a page that was asked for before is for none of them. */
  private round = 0;
  private reading = new Map<string, Promise<Leaf | null>>();
  /** Those that the owner has not looked at since they came or changed. */
  private news = new Set<string>();
  private isListed = false;
  /** Those that the owner opens, until Servo says that they are open. */
  private opening = new Map<string, Opening>();
  /** Those that they close, until Servo has. */
  private closing = new Set<string>();
  /** An address that a page wants to open, until the owner says. */
  link: string | null = null;

  constructor(private readonly around: Around, private readonly diagrams: Diagrams = canvasDiagrams) {
    super();
  }

  get open() {
    return this.all.filter((it) => it.is_open);
  }
  /** What the owner can open: those that were closed, and what plugins have. */
  get closed() {
    return this.all.filter((it) => !it.is_open);
  }
  of = (name: string) => this.open.find((it) => it.name === name) ?? null;
  titleOf = (it: Servo.CanvasFacts) => sentence(spelled(it.title || it.name));
  leavesOf = (name: string): Leaf[] => this.leaves.get(name) ?? [];
  hasNews = (name: string) => this.news.has(name);
  errorsOf(name: string): Failed[] {
    const all = new Map<string, Failed>();
    for (const text of this.shown(name)?.errors ?? []) {
      const [title = "", ...more] = text.split("\n");
      const was = all.get(text);
      if (was) was.count += 1;
      else all.set(text, { title, more: more.join("\n"), count: 1 });
    }
    return [...all.values()];
  }
  private shown = (name: string) => this.leavesOf(name).findLast((it) => it.isDrawn) ?? null;

  /** The session is open. Say that this app shows them, and ask which there are. */
  begins() {
    if (!this.around.has()) return;
    this.around.ask("canvas.offer", {}).catch(() => {});
    this.around.ask("canvas.list", {}).then((it) => this.changes(it), () => {});
  }
  /** The session is not open any more, and comes back with what it kept. */
  ends() {
    this.hides();
    this.news.clear();
    this.all = [];
    this.isListed = false;
    this.link = null;
    this.changed();
  }

  /** The owner has the session in view, with a place for the frames. */
  comes() {
    for (const it of this.open) void this.reads(it.name);
  }
  /** The frames are gone, and a page starts again with what it kept. */
  hides() {
    for (const leaves of this.leaves.values()) for (const it of leaves) it.ends();
    this.leaves.clear();
    this.reading.clear();
    this.round += 1;
  }

  changes({ canvases }: Servo.Canvases) {
    const was = new Map(this.open.map((it) => [it.name, it]));
    for (const it of canvases) if (it.is_open) this.opening.get(it.name)?.ends();
    // What the owner just opened or closed is, also when this was said before Servo heard of it.
    this.all = canvases.map((it) => (this.opening.has(it.name) ? { ...it, is_open: true } : this.closing.has(it.name) ? { ...it, is_open: false } : it));
    for (const name of [...this.leaves.keys()]) if (!this.of(name)) this.drops(name);
    for (const it of this.open) {
      const before = was.get(it.name);
      if (before?.version === it.version) continue;
      // What was there when the session was opened is nothing new.
      if (this.isListed) {
        if (!this.around.isFront(it.name)) this.news.add(it.name);
        if (!before) this.around.shows(it.name, was.size === 0);
      }
      if (this.around.isInView()) void this.reads(it.name);
    }
    this.isListed = true;
    this.changed();
  }
  private drops(name: string) {
    for (const it of this.leavesOf(name)) it.ends();
    this.leaves.delete(name);
    this.news.delete(name);
  }

  /** The owner looks at one. */
  sees(name: string) {
    void this.reads(name);
    if (this.news.delete(name)) this.changed();
  }

  /** Put the newest version of `name` into a frame, unless it is in one. */
  reads(name: string): Promise<Leaf | null> {
    const facts = this.of(name);
    if (!facts) return Promise.resolve(null);
    const there = this.leavesOf(name).at(-1);
    if (there && there.page.version >= facts.version) return Promise.resolve(there);
    const key = `${name} ${facts.version}`;
    const reading = this.reading.get(key);
    if (reading) return reading;
    const { round } = this;
    const read = (this.opening.get(name)?.isOpen ?? Promise.resolve()).then(() => (this.of(name) ? this.around.ask("canvas.get", { name }) : null)).then(async (page) => {
      if (page?.address) await this.around.reaches?.(page.address);
      if (round !== this.round || !page) return null;
      // It can be closed again, or a newer one came first.
      const all = this.leavesOf(name);
      const last = all.at(-1);
      if (!this.of(name) || (last && last.page.version >= page.version)) return last ?? null;
      const leaf = new Leaf((this.last += 1), name, page, this);
      // One that was not drawn yet never will be, and the one that is shown stays until then.
      for (const it of all) if (!it.isDrawn) it.ends();
      this.leaves.set(name, [...all.filter((it) => it.isDrawn), leaf]);
      this.changed();
      return leaf;
    }, (error: unknown) => {
      this.around.fails(Problem.of(error));
      return null;
    }).finally(() => round === this.round && this.reading.delete(key));
    this.reading.set(key, read);
    return read;
  }
  isDrawn(leaf: Leaf) {
    const all = this.leavesOf(leaf.canvas);
    if (!all.includes(leaf)) return;
    const at = all.indexOf(leaf);
    for (const it of all.slice(0, at)) it.ends();
    this.leaves.set(leaf.canvas, all.slice(at));
    this.changed();
  }
  failed(leaf: Leaf) {
    if (this.leavesOf(leaf.canvas).includes(leaf)) this.changed();
  }

  /** The page that the model wrote for one that is closed, to show it small. It keeps nothing, opens nothing, and has nothing done. Null when there is none. */
  async previews(name: string): Promise<Leaf | null> {
    try {
      const page = await this.around.ask("canvas.get", { name });
      const nothing = () => {};
      return new Leaf((this.last += 1), name, page, {
        isDrawn: nothing, failed: nothing, saves: nothing, links: nothing, isPlugin: () => false, calls: () => new Promise(nothing),
        draw: (_, text, width) => this.drawing(text, width),
      });
    } catch {
      return null;
    }
  }

  // What Servo asks

  asked(method: string, params: unknown, answer: Answering): boolean {
    switch (method) {
      case "canvas.draw": {
        void this.draws(params as Servo.DrawCanvas).then(answer);
        return true;
      }
      case "canvas.look": {
        void this.looks((params as Servo.LookAtCanvas).name).then(answer);
        return true;
      }
      default: return false;
    }
  }
  private async draws({ name }: Servo.DrawCanvas): Promise<Servo.CanvasDrawn> {
    if (!this.around.isInView()) return { is_shown: false };
    const leaf = await this.reads(name);
    if (!leaf) return { is_shown: false };
    await leaf.drawn;
    return { is_shown: this.leavesOf(name).includes(leaf), errors: leaf.errors };
  }
  private async looks(name: string): Promise<Servo.CanvasSeen> {
    const leaf = this.around.isInView() ? this.shown(name) : null;
    const seen = await leaf?.look();
    if (!seen) return {};
    return { text: String(seen.text ?? "").slice(0, 200_000), errors: texts(seen.errors, ERRORS), log: texts(seen.log, 100) };
  }
  gives({ name, data }: Servo.CanvasData) {
    for (const it of this.leavesOf(name)) {
      it.page.data = data;
      it.gives(data);
    }
  }

  // What a page asks

  saves(leaf: Leaf, saved: unknown) {
    if (JSON.stringify(saved ?? null).length > SAVED) {
      leaf.errors.push("servo.save: this is more than 1 MB, so it is not kept");
      return this.changed();
    }
    leaf.page.saved = saved as never;
    this.around.ask("canvas.keep", { name: leaf.canvas, saved: saved as never }).catch(() => {});
  }
  /** A diagram of a page, which is kept with it, so that a later version of this app draws it no other way. */
  async draw(leaf: Leaf, text: string, width: number): Promise<{ svg: string } | { problem: string }> {
    const it = await this.drawing(text, width);
    if ("svg" in it) {
      leaf.page.drawings = { ...leaf.page.drawings, [text]: it.svg };
      this.around.ask("canvas.keep_drawing", { name: leaf.canvas, text, svg: it.svg }).catch(() => {});
    }
    return it;
  }
  private async drawing(text: string, width: number): Promise<{ svg: string } | { problem: string }> {
    const drawing = await this.diagrams.draw(text, false, width);
    if (!drawing) return { problem: this.diagrams.problemOf(text, false, width) ?? "It can't be drawn." };
    return { svg: svgOf(drawing, `d${(this.drawn += 1)}-`) };
  }
  isPlugin = (leaf: Leaf) => this.of(leaf.canvas)?.kind === "plugin";
  async calls(leaf: Leaf, action: string, input: unknown): Promise<unknown> {
    if (!this.isPlugin(leaf)) throw new Error("This page has no plugin that could do something.");
    return (await this.around.ask("canvas.call", { name: leaf.canvas, action, input: (input ?? {}) as never })).result;
  }
  links(address: string) {
    // A page can press its own links, so one at a time, and never over a question.
    if (this.link !== null || !/^https?:\/\//.test(address) || address.length > 4000) return;
    this.link = address;
    this.changed();
  }
  answered() {
    this.link = null;
    this.changed();
  }

  // What the owner does

  opens(name: string) {
    if (this.of(name)) return this.around.goes(name);
    if (!this.all.some((it) => it.name === name)) return this.around.fails(new Problem("This canvas is not there any more."));
    // Its tab is there at once, and its page comes when Servo has opened it.
    this.sets(name, true);
    this.closing.delete(name);
    const opening = this.begun(name);
    this.around.ask("canvas.open", { name }).catch((error: unknown) => {
      if (this.opening.get(name) === opening) this.sets(name, false);
      this.around.fails(Problem.of(error));
    }).finally(() => opening.ends());
    this.changed();
    this.around.goes(name);
  }
  /** The owner gives one another icon, or none of their own. It is there at once. */
  setIcon(name: string, icon: string | null) {
    const was = this.all;
    this.all = was.map((it) => (it.name === name ? { ...it, icon, has_own_icon: icon !== null } : it));
    this.changed();
    this.around.ask("canvas.set_icon", { name, ...(icon ? { icon } : {}) }).catch((error: unknown) => {
      this.all = was;
      this.changed();
      this.around.fails(Problem.of(error));
    });
  }
  /** Servo answers once the page is drawn, and the page is read as soon as Servo has it open. */
  private begun(name: string): Opening {
    let done = () => {};
    const isOpen = new Promise<void>((it) => (done = it));
    const opening = {
      isOpen,
      ends: () => {
        if (this.opening.get(name) === opening) this.opening.delete(name);
        done();
      },
    };
    this.opening.set(name, opening);
    return opening;
  }
  private sets(name: string, is_open: boolean) {
    this.all = this.all.map((it) => (it.name === name ? { ...it, is_open } : it));
  }
  closes(name: string) {
    // It is gone at once, and Servo hears of it.
    this.sets(name, false);
    this.drops(name);
    this.opening.get(name)?.ends();
    this.closing.add(name);
    this.changed();
    this.around.ask("canvas.close", { name }).catch((error: unknown) => this.around.fails(Problem.of(error))).finally(() => this.closing.delete(name));
  }
  themed(theme: string) {
    for (const leaves of this.leaves.values()) for (const it of leaves) it.themed(theme);
  }
}
