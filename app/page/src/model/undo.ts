import type * as Servo from "servo-protocol";
import { type Shown, isOthers, readLines, shownOf } from "./changes";
import { Problem } from "./server";
import { Store } from "./store";

export type Answering = (reply: object | Problem) => void;

/** What the dialog asks the session with. */
export interface Asks {
  ask<M extends keyof Servo.SessionCalls>(method: M, params: Servo.SessionCalls[M]["params"]): Promise<Servo.SessionCalls[M]["reply"]>;
}

/** A state of the files to go back to: the one before `name` changed them. */
export interface Point {
  id: string;
  name: string;
  /** How long ago it was, as Servo says it. */
  at: string;
  /** The start of the message that it was made after. */
  message: string | null;
  row: number;
}

/** A file that going back changes. */
export interface Restored {
  path: string;
  status: Servo.ChangeStatus;
  /** What becomes of it, in Servo's words. */
  note: string;
  counts: Servo.LineCounts | null;
}

/** What going back to one point does. */
export interface Outcome {
  files: Restored[];
  /** What else there is to know, such as that work which no command made is saved first. */
  notes: string[];
}

interface Page {
  id: number;
  rows: Servo.BrowserRow[];
  close: Answering;
}

export const filesOf = (count: number) => (count === 1 ? "1 file" : `${count} files`);

const browserOf = (it: Servo.ShownContent | null | undefined) => (it?.type === "browser" ? it.browser : null);

/** Quotation marks, and what a long message ends with, are Servo's. */
const messageOf = (heading: string) => /^“(.*)”$/su.exec(heading)?.[1] ?? null;

export function pointsOf(rows: Servo.BrowserRow[]): Point[] {
  let message: string | null = null;
  return rows.flatMap((it, row): Point[] => {
    if (it.kind === "label") {
      message = messageOf(it.text);
      return [];
    }
    return it.id ? [{ id: it.id, name: it.text, at: it.cells?.[0]?.text ?? "", message, row }] : [];
  });
}

/** The point before everything that was made after `message`, or the newest one. */
export function pointBefore(points: Point[], message: string | null): Point | null {
  // The same message twice: the last one is meant, whose points come first.
  const first = message === null ? -1 : points.findIndex((it) => it.message !== null && begins(message, it.message));
  if (first < 0) return points[0] ?? null;
  const last = points.slice(first).findIndex((it) => it.message !== points[first]!.message);
  return (last < 0 ? points.at(-1) : points[first + last - 1]) ?? null;
}

const plain = (text: string) => text.trim().split(/\s+/u).join(" ").replace(/…$/u, "");
const begins = (message: string, start: string) => plain(start) !== "" && plain(message).startsWith(plain(start));

export function outcomeOf(parts: Servo.PagePart[]): Outcome {
  const files = parts.flatMap((it): Restored[] =>
    it.type === "file" ? [{ path: it.path, status: it.status, note: it.note ?? "", counts: it.counts ?? null }] : []);
  const headed = parts.findIndex((it) => it.type === "heading");
  const notes = parts.slice(headed + 1).flatMap((it) => {
    if (it.type === "note") return [it.text];
    // Without files, this says why there are none.
    return it.type === "text" && !files.length && it.text.trim() ? [it.text] : [];
  });
  return { files, notes: headed < 0 ? [] : notes };
}

/**
 * The dialog that puts files back. Servo's own `/undo` runs behind it, so that both do the same: its first
 * page lists the points, and `see` opens a second one with the lines of each file.
 */
export class Undo extends Store {
  points: Point[] | null = null;
  chosen: Point | null = null;
  /** What is shown when there is no point to go back to. */
  empty: string[] = [];
  /** What Servo said about the last try. */
  said: string | null = null;
  isRestoring = false;
  isOver = false;
  /** The file whose lines are shown. */
  open: string | null = null;

  /** Files that no command of the session changed. A restore takes them back too, since it is of the whole folder. */
  others: ReadonlySet<string> = new Set();

  private outcomes = new Map<string, Outcome | Problem>();
  private diffs = new Map<string, Shown>();
  private list: Page | null = null;
  private sheet: (Page & { of: string }) | null = null;
  /** The point whose files the second page is asked for, and the end of that act. */
  private seeing: { of: string; over: Promise<unknown> } | null = null;
  private wants = 0;

  /** `over` gets what Servo printed at the end. `isDone` says whether files were put back. */
  constructor(
    private readonly asks: Asks, private readonly message: string | null,
    private readonly over: (said: Problem | string | null, isDone: boolean) => void,
  ) {
    super();
  }

  async run() {
    if (this.isOver) return;
    this.hasBegun = true;
    const printed: string[] = [];
    void this.findOthers();
    this.print = (text) => printed.push(text);
    try {
      const { done } = await this.asks.ask("slash.run", { name: "undo" });
      this.finish(printed.join("\n") || null, done === true);
    } catch (error) {
      this.finish(Problem.of(error), false);
    }
  }

  private async findOthers() {
    try {
      const { files } = await this.asks.ask("changes", { view: { kind: "session" } });
      this.others = new Set(files.filter(isOthers).map((it) => it.path));
      this.changed();
    } catch {
      // The dialog says what becomes of each file without it.
    }
  }

  private hasBegun = false;
  private print: (text: string) => void = () => {};

  private finish(said: Problem | string | null, isDone: boolean) {
    if (this.isOver) return;
    this.isOver = true;
    // Servo waits for an answer to each page, also after it closed one itself.
    this.sheet?.close({});
    this.list?.close({});
    this.changed();
    this.over(said, isDone);
  }

  /** What was done, in a line, and what Servo said beside the list of files. */
  report(said: string): Problem {
    const [first, ...others] = said.split(/\n\s*\n/u);
    const count = this.outcome instanceof Problem ? 0 : (this.outcome?.files.length ?? 0);
    const rest = others.filter((it) => !it.startsWith("- ")).join(" ");
    const line = first!.startsWith("Restored") && count
      ? `Put ${filesOf(count)} back to before “${this.chosen!.name}”` : first!;
    return new Problem(line, rest || undefined, "done");
  }

  // What Servo shows and asks

  asked(method: string, params: unknown, answer: Answering): boolean {
    if (!this.hasBegun) return false;
    if (this.isOver) {
      // The command has not heard yet that the owner left.
      if (!method.startsWith("ui.page")) return false;
      answer({});
      return true;
    }
    if (method === "ui.page") {
      const it = params as Servo.ShowPage;
      const browser = browserOf(it.content);
      if (!browser) return false;
      const page = { id: it.page_id, rows: browser.rows, close: answer };
      if (!this.list) {
        this.list = page;
        this.empty = (browser.empty ?? []).flatMap((one) => ("text" in one && one.text ? [one.text] : []));
        this.show(pointBefore(pointsOf(page.rows), this.message));
      } else {
        this.sheet = { ...page, of: this.seeing?.of ?? "" };
        void this.readLines();
      }
      return true;
    }
    if (method === "ui.page.ask") {
      // The dialog showed what becomes of each file, and the owner pressed `Restore` there.
      const { question } = params as Servo.AskOnPage;
      const yes = (question.choices ?? []).findIndex((it) => it.id === "restore");
      if (this.isRestoring && yes < 0) {
        this.said = "This Servo asks something that the app can't answer. Use `/undo` in a terminal.";
        this.isRestoring = false;
        this.changed();
      }
      answer(this.isRestoring ? { answer: { chosen: yes } } : {});
      return true;
    }
    return false;
  }

  told(method: string, params: unknown): boolean {
    if (!this.hasBegun) return false;
    if (this.isOver) return method.startsWith("ui.page") || method === "ui.print";
    switch (method) {
      case "ui.page.say":
        this.said = (params as Servo.SayOnPage).text;
        this.changed();
        return true;
      case "ui.page.show": {
        const it = params as Servo.ChangePage;
        if (it.page_id === this.sheet?.id) this.sheet = null;
        if (it.page_id !== this.list?.id) return true;
        const browser = browserOf(it.content);
        if (!browser) return true;
        // The files are others now, so nothing that was read holds.
        this.outcomes.clear();
        this.diffs.clear();
        this.list.rows = browser.rows;
        const points = pointsOf(browser.rows);
        this.isRestoring = false;
        this.show(points.find((one) => one.id === this.chosen?.id) ?? points[0] ?? null);
        return true;
      }
      case "ui.print":
        this.print((params as Servo.Print).text);
        return true;
      default: return false;
    }
  }

  private show(chosen: Point | null) {
    this.points = pointsOf(this.list!.rows);
    if (chosen) this.choose(chosen);
    else this.changed();
  }

  // What the owner does

  get outcome(): Outcome | Problem | null {
    return (this.chosen && this.outcomes.get(this.chosen.id)) ?? null;
  }
  diffOf(path: string): Shown | null {
    return this.diffs.get(`${this.chosen?.id} ${path}`) ?? null;
  }

  choose(point: Point) {
    if (this.isRestoring) return;
    const { list } = this;
    this.chosen = point;
    this.open = null;
    this.said = null;
    this.changed();
    if (!list || this.outcomes.has(point.id)) return;
    this.asks.ask("page.detail", { page_id: list.id, row: point.row }).then(
      (it) => this.outcomes.set(point.id, outcomeOf(it.parts ?? [])),
      (error: unknown) => this.outcomes.set(point.id, Problem.of(error)),
    ).finally(() => this.changed());
  }

  toggle(path: string) {
    this.open = this.open === path ? null : path;
    this.changed();
    if (this.open) void this.see();
  }

  /** Have the page with the lines of the chosen point up. Servo shows one point at a time. */
  private async see() {
    const { chosen, list } = this;
    if (!chosen || !list) return;
    const mine = (this.wants += 1);
    if (this.seeing?.of === chosen.id) return void this.readLines();
    await this.unsee();
    if (mine !== this.wants || this.isOver || this.isRestoring || this.chosen !== chosen) return;
    const over = this.asks.ask("page.act", { page_id: list.id, action: "see", rows: [chosen.id] }).catch(() => {});
    const seeing = { of: chosen.id, over };
    this.seeing = seeing;
    void over.then(() => {
      if (this.seeing === seeing) this.seeing = null;
    });
  }

  /** Close the second page, and wait until the first one takes an act again. */
  private async unsee() {
    const { seeing } = this;
    if (!seeing) return;
    // It may still be on its way.
    while (!this.sheet && this.seeing === seeing && !this.isOver)
      await Promise.race([seeing.over, new Promise((done) => setTimeout(done, 10))]);
    this.sheet?.close({});
    this.sheet = null;
    await seeing.over;
  }

  private async readLines() {
    const { sheet, chosen, open } = this;
    if (!sheet || !chosen || sheet.of !== chosen.id || !open) return;
    const key = `${chosen.id} ${open}`;
    const row = sheet.rows.findIndex((it) => it.text === open);
    if (row < 0 || this.diffs.has(key)) return;
    try {
      const { parts } = await this.asks.ask("page.detail", { page_id: sheet.id, row });
      const diff = parts?.find((it) => it.type === "diff");
      const why = parts?.find((it) => it.type === "text");
      if (!diff) this.diffs.set(key, { is: "words", text: why?.text || "There is nothing to show." });
      else {
        const shown = diff.file ? await readLines(this.asks, { view: { kind: "session" }, about: "", files: [] }, diff.file) : null;
        const { status } = (this.outcomes.get(chosen.id) as Outcome).files.find((it) => it.path === open)!;
        // Servo's page has the lines near each change, also when it can't give the others.
        this.diffs.set(key, shown?.is === "lines" ? shown : shownOf(diff.diff, { path: open, status }));
      }
    } catch (error) {
      if (this.sheet === sheet) this.diffs.set(key, { is: "failed", problem: Problem.of(error) });
    }
    this.changed();
  }

  async restore() {
    const { chosen, list } = this;
    if (!chosen || !list || this.isRestoring) return;
    this.isRestoring = true;
    this.said = null;
    this.changed();
    await this.unsee();
    // It is answered when the page is closed after a restore, and when nothing was restored.
    await this.asks.ask("page.act", { page_id: list.id, action: "restore", rows: [chosen.id] }).catch(() => {});
    if (this.isOver) return;
    this.isRestoring = false;
    this.changed();
  }

  /** Leave the files as they are. */
  keep() {
    if (this.isRestoring) return;
    const isLooking = !this.list;
    this.finish(null, false);
    if (isLooking) void this.asks.ask("slash.cancel", {}).catch(() => {});
  }
}
