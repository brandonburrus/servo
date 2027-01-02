import type * as Servo from "servo-protocol";
import { type Ask, type Choice, askOf, hasMore } from "./ask";
import { clears } from "./browser/keeper";
import type { Desk } from "./desk";
import { spelled } from "./seen";
import { Problem } from "./server";
import type { Item } from "./sidebar";
import { CHATS } from "./sidebar";
import { Store } from "./store";
import { Transcript } from "./transcript";
import { told } from "./words";

/** A line at the bottom of the sidebar that says what was done, for a moment. */
export interface Toast {
  text: string;
  act?: { name: string; does: () => void };
}
export interface ExportSheet {
  is: "export";
  ids: string[];
  format: Servo.ExportFormat;
  thinking: boolean;
}
export interface DeleteSheet {
  is: "delete";
  ids: string[];
  /** What goes and what stays, once Servo has said it for each. */
  all: Servo.Deletion[] | null;
  /** What they cost together, when that is known. */
  cost: number | null;
  /** The browsers of projects that have no session left after it. */
  browsers: Servo.BrowserProject[];
  /** Whether those are cleared too. */
  clears: boolean;
  problem: Problem | null;
  isBusy: boolean;
}
/** What the row of a session doesn't say. */
export interface Details {
  card: Servo.SessionCard | null;
  /** The first question that waits, where the card says what it is about. */
  ask: Ask | null;
  /** The plan, when that is what waits. */
  plan?: Servo.PlanFacts | undefined;
  /** Its newest blocks, when it failed or paused. They say why. */
  blocks?: Servo.Block[];
}

const TOAST = 6000;
/** How many details are read at the same time. Each reads the log of its session. */
const AT_ONCE = 4;
/** How long a host that was told to end may take. */
const PATIENCE = 5000;
/** How long Servo may still say that a session runs which was closed before. */
const GRACE = 1500;
/** How many of the newest blocks are looked through for a question. */
const LOOKED_AT = 60;
/** After so many milliseconds each, a question that was not there is looked for again. */
const AGAIN = [100, 200, 400, 800];

/** What the owner does with sessions beside working in them. */
export class Manage extends Store {
  toast: Toast | null = null;
  sheet: ExportSheet | DeleteSheet | null = null;
  /** The session whose name is being changed, and where its field is. */
  renames: { id: string; at: "sidebar" | "all" | "title" } | null = null;
  /** The session is not to be in view any more. The window sets this. */
  leaves: (ids: string[]) => void = () => {};
  /** Show a session, because its question needs more than a button. The window sets this. */
  opens: (id: string) => void = () => {};

  private timer: ReturnType<typeof setTimeout> | undefined;
  private details = new Map<string, Details & { of: string }>();
  private reading = new Map<string, string>();
  private wanted: string[] = [];

  constructor(private readonly desk: Desk) {
    super();
  }
  private get server() {
    return this.desk.server;
  }
  private nameOf = (id: string) => this.desk.item(id)?.name ?? "New session";

  tell(text: string, act?: Toast["act"]) {
    const toast: Toast = { text, ...(act ? { act } : {}) };
    this.toast = toast;
    clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      if (this.toast === toast) this.hush();
    }, TOAST);
    this.changed();
  }
  hush() {
    this.toast = null;
    this.changed();
  }
  fails(error: unknown) {
    const problem = Problem.of(error);
    this.tell(told(problem));
  }

  // What changes at once

  /** Show `change` now, and take it back when Servo refuses it. */
  private async change(id: string, change: Partial<Servo.SessionRow>, call: () => Promise<unknown>): Promise<boolean> {
    // A session that just began is not listed yet, and can be changed all the same.
    const row = this.desk.row(id);
    const before = row ? Object.fromEntries(Object.keys(change).map((key) => [key, row[key as keyof Servo.SessionRow]])) : {};
    this.desk.marks(id, change);
    try {
      await call();
      return true;
    } catch (error) {
      this.desk.marks(id, before);
      this.fails(error);
      return false;
    }
  }

  pin(id: string) {
    const pinned = !this.desk.row(id)?.pinned;
    return this.change(id, { pinned }, () => this.server.ask("sessions.pin", { id, pinned }));
  }

  rename(id: string, at: "sidebar" | "all" | "title" = "sidebar") {
    this.renames = { id, at };
    this.changed();
  }
  /** Take the new name, or leave the old one without any. */
  async renamed(id: string, name: string | null) {
    if (this.renames?.id !== id) return;
    this.renames = null;
    this.changed();
    const title = name?.trim();
    if (!title || title === this.desk.row(id)?.title) return;
    await this.change(id, { title }, async () => {
      const kept = await this.server.ask("sessions.rename", { id, name: title });
      this.desk.marks(id, { title: kept.title });
    });
  }

  read(id: string) {
    this.desk.read(id);
  }
  readAll() {
    for (const it of this.desk.items()) if (it.state === "finished") this.desk.read(it.id);
  }

  stop(ids: string[]) {
    void Promise.all(ids.map((id) => this.server.ask("sessions.stop", { id }))).catch((error) => this.fails(error));
  }

  copyId(id: string) {
    void navigator.clipboard.writeText(id);
    this.tell("Copied the session ID");
  }

  /** Whether it can be put away or deleted, which one that is at work can't. */
  canGo = (it: Item) => it.state !== "working" && it.state !== "needsYou";

  // Archiving

  async archive(ids: string[]) {
    const all = ids.map((id) => this.desk.item(id)).filter((it) => it && this.canGo(it) && !it.isArchived) as Item[];
    if (!all.length) return;
    const them = all.map((it) => it.id);
    const text = all.length === 1 ? `Archived “${all[0]!.name}”` : `Archived ${all.length} sessions`;
    const isShown = this.desk.view.archived;
    let isUndone = false;
    this.tell(text, {
      name: "Undo", does: () => {
        isUndone = true;
        this.hush();
        void this.unarchive(them);
      },
    });
    if (!isShown) this.leaves(them);
    await Promise.all(them.map((id) => this.change(id, { archived: true }, async () => {
      await this.atRest(id, async () => isUndone || this.server.ask("sessions.archive", { id, archived: true }));
      // Undone while it was on its way.
      if (isUndone) await this.server.ask("sessions.archive", { id, archived: false });
    })));
  }
  async unarchive(ids: string[]) {
    await Promise.all(ids.map((id) =>
      this.change(id, { archived: false }, () => this.server.ask("sessions.archive", { id, archived: false }))));
  }

  /** End the host of a session that has nothing to do, since one that runs can't be put away. */
  private async release(id: string): Promise<boolean> {
    const open = this.desk.openHere(id);
    if (open) await open.end();
    // Another app or terminal that shows it keeps it.
    else if (this.desk.row(id)?.running?.surfaces === 0) await this.server.ask("sessions.stop", { id }).catch(() => {});
    else return false;
    return true;
  }
  /** Do what Servo only does with a session at rest. A host needs a moment to end, and one that was just closed to say so. */
  private async atRest<T>(id: string, call: () => Promise<T>): Promise<T> {
    const began = Date.now();
    let patience = GRACE;
    for (;;) {
      if (await this.release(id)) patience = PATIENCE;
      try {
        return await call();
      } catch (error) {
        const { code } = Problem.of(error);
        if (Date.now() - began > patience || code === "gone" || code === "changed") throw error;
        await new Promise((done) => setTimeout(done, 200));
      }
    }
  }

  // Exporting

  export(ids: string[]) {
    this.sheet = { is: "export", ids, format: "markdown", thinking: false };
    this.changed();
  }
  shape(change: Partial<Pick<ExportSheet, "format" | "thinking">>) {
    if (this.sheet?.is !== "export") return;
    this.sheet = { ...this.sheet, ...change };
    this.changed();
  }
  shut() {
    this.sheet = null;
    this.changed();
  }

  private shows = (path: string) => (this.desk.host.isAway ? undefined : { name: "Show", does: () => this.desk.host.reveal(path) });

  async save() {
    const { sheet } = this;
    if (sheet?.is !== "export") return;
    this.shut();
    const { ids, format, thinking } = sheet;
    const end = format === "markdown" ? "md" : "json";
    const write = (id: string, out: string) =>
      this.server.ask("sessions.export", { id, format, out, ...(format === "markdown" ? { thinking } : {}) });
    try {
      if (ids.length === 1) {
        const out = await this.desk.host.chooseSave(`${fileOf(this.nameOf(ids[0]!))}.${end}`);
        if (!out) return;
        await write(ids[0]!, out);
        const path = await this.desk.host.saved(out);
        return this.tell(`Saved ${path.split("/").at(-1)}`, this.shows(path));
      }
      const folder = await this.desk.host.chooseFolder();
      if (!folder) return;
      const taken = new Set<string>();
      let last = "";
      for (const id of ids) {
        const name = fileOf(this.nameOf(id));
        for (let n = 1; ; n += 1) {
          const out = `${folder}/${name}${n > 1 ? ` ${n}` : ""}.${end}`;
          if (taken.has(out.toLowerCase())) continue;
          try {
            last = (await write(id, out)).path;
            taken.add(out.toLowerCase());
            break;
          } catch (error) {
            // What is there already stays.
            if (Problem.of(error).code !== "exists" || n > 99) throw error;
          }
        }
      }
      this.tell(`Saved ${ids.length} files`, this.shows(last));
    } catch (error) {
      this.fails(error);
    }
  }

  // Deleting

  /** Ask before deleting, with what goes and what stays. */
  delete(ids: string[]) {
    this.sheet = { is: "delete", ids, all: null, cost: null, browsers: [], clears: false, problem: null, isBusy: false };
    this.changed();
    void this.weigh(null);
  }
  private stands(change: Partial<DeleteSheet>) {
    if (this.sheet?.is !== "delete") return;
    this.sheet = { ...this.sheet, ...change };
    this.changed();
  }
  private async weigh(problem: Problem | null) {
    const { sheet } = this;
    if (sheet?.is !== "delete") return;
    const { ids } = sheet;
    const isIt = () => this.sheet?.is === "delete" && this.sheet.ids === ids;
    try {
      const [all, cards, browsers] = await Promise.all([
        // Servo says it only of a session that is at rest.
        Promise.all(ids.map((id) => this.atRest(id, () => this.server.ask("sessions.deletion", { id })))),
        Promise.all(ids.map((id) => this.server.ask("sessions.card", { id }).catch(() => null))),
        this.unusedBrowsers(ids),
      ]);
      if (!isIt()) return;
      const costs = cards.map((it) => it?.cost ?? null);
      const cost = costs.some((it) => it === null) ? null : costs.reduce<number>((sum, it) => sum + it!, 0);
      this.stands({ all, cost, browsers, problem, isBusy: false });
    } catch (error) {
      if (isIt()) this.stands({ problem: Problem.of(error), isBusy: false });
    }
  }

  /** What the browser holds of projects whose last sessions `ids` are. */
  private async unusedBrowsers(ids: string[]): Promise<Servo.BrowserProject[]> {
    const { desk } = this;
    const projects = [...new Set(ids.flatMap((id) => desk.item(id)?.root ?? []))].filter((it) => it !== CHATS);
    if (!desk.views || !projects.length) return [];
    const said = await this.server.ask("browser.projects", { projects, without: ids }).catch(() => null);
    return (said?.projects ?? []).filter((it) => it.is_unused && it.bytes > 0);
  }
  /** Clear the browser of the project too, or not. */
  clearsToo(clears: boolean) {
    this.stands({ clears });
  }
  /** What there is to say of it, once it is done. */
  private async clearsBrowsers(all: Servo.BrowserProject[]): Promise<string[]> {
    return Promise.all(all.map((it) => {
      const name = this.desk.nameOf(it.project);
      return clears(this.desk, it).then(() => `Cleared the browser of ${name}`, (error: unknown) => `The browser of ${name} was not cleared: ${told(Problem.of(error))}`);
    }));
  }

  async reallyDelete() {
    const { sheet } = this;
    if (sheet?.is !== "delete" || !sheet.all || sheet.isBusy) return;
    this.stands({ isBusy: true });
    const names = sheet.ids.map(this.nameOf);
    const gone: string[] = [];
    const notes: string[] = [];
    try {
      for (const agreed of sheet.all) {
        const { left, kept } = await this.atRest(agreed.id, () => this.server.ask("sessions.delete", { agreed }));
        gone.push(agreed.id);
        if (left.length) notes.push("The rest of it goes when Servo starts next");
        for (const it of kept) notes.push(`${it.place} stays: ${it.reason}`);
      }
      const { browsers, clears } = this.sheet?.is === "delete" ? this.sheet : sheet;
      this.shut();
      // Their tabs go first, which would write into the profile.
      this.drops(gone.splice(0));
      if (clears) notes.unshift(...(await this.clearsBrowsers(browsers)));
      const what = names.length === 1 ? `Deleted “${names[0]}”` : `Deleted ${names.length} sessions`;
      this.tell([what, ...new Set(notes)].join(". "));
    } catch (error) {
      const problem = Problem.of(error);
      const left = sheet.ids.filter((id) => !gone.includes(id));
      this.stands({ ids: left, all: null });
      await this.weigh(problem.code === "changed" ? new Problem("Something changed since you were asked. Look at it again.") : problem);
    }
    this.drops(gone);
  }
  private drops(gone: string[]) {
    if (gone.length) this.leaves(gone);
    for (const id of gone) this.desk.drops(id);
  }

  // What a card says beyond the row

  private keyOf(id: string): string {
    const row = this.desk.row(id);
    const now = row?.running;
    return JSON.stringify([row?.updated_at, now?.state, now?.since, now?.line, now?.event?.at, row?.ended?.at]);
  }
  known = (id: string): Details | null => this.details.get(id) ?? null;
  /** What is known by now. It is read when it isn't, or when the session has gone on since. */
  about(id: string): Details | null {
    const known = this.details.get(id) ?? null;
    if (known?.of !== this.keyOf(id) && !this.reading.has(id) && !this.wanted.includes(id)) {
      this.wanted.push(id);
      queueMicrotask(() => this.readNext());
    }
    return known;
  }
  private readNext() {
    while (this.reading.size < AT_ONCE && this.wanted.length) {
      // What was asked for last is what the owner looks at.
      const id = this.wanted.pop()!;
      const of = this.keyOf(id);
      this.reading.set(id, of);
      void this.look(id).then((it) => {
        this.reading.delete(id);
        this.details.set(id, { ...it, of });
        this.changed();
        this.readNext();
      });
    }
  }
  private async look(id: string): Promise<Details> {
    const card = this.server.ask("sessions.card", { id }).catch(() => null);
    const waits = () => this.desk.row(id)?.running?.state === "needs_you";
    const mark = this.desk.item(id)?.mark;
    if (mark === "failed" || mark === "paused") {
      const page = await this.server.ask("sessions.read", { id, limit: LOOKED_AT }).catch(() => null);
      return { card: await card, ask: null, blocks: page?.blocks ?? [] };
    }
    let found = waits() ? await this.asks(id).catch(() => null) : null;
    // The list says that a session waits a moment before its log has the question.
    for (const time of AGAIN) {
      if (found?.ask || !waits()) break;
      await new Promise((done) => setTimeout(done, time));
      found = await this.asks(id).catch(() => null);
    }
    return { card: await card, ask: null, ...found };
  }
  /** The question that waits in a session, read from its log. */
  private async asks(id: string): Promise<Pick<Details, "ask" | "plan"> | null> {
    const page = await this.server.ask("sessions.read", { id, limit: LOOKED_AT });
    const read = new Transcript(false);
    read.show(page.blocks, !!page.older, page.waiting);
    // One that the model goes on without holds nothing up.
    const first = read.waiting.find((it) => !(it.kind === "question" && it.later)) ?? read.waiting[0];
    if (!first) return null;
    const ask = askOf(first, (call) => read.lastBlock((it) => (it.kind === "command" && it.call_id === call ? it : undefined)));
    const isPlan = first.kind === "question" && !!first.page?.review;
    return { ask, ...(isPlan && page.plan ? { plan: page.plan } : {}) };
  }

  private models: Map<string, string> | null = null;
  /** What people call a model. Its ID stands there until that is known. */
  modelName(selector: string): string {
    if (!this.models) {
      this.models = new Map();
      this.server.call("models.list", {}, (it) => {
        if (it instanceof Problem) return void (this.models = null);
        for (const one of it.providers) for (const model of one.models) if (model.display_name) this.models!.set(`${one.name}/${model.id}`, model.display_name);
        this.changed();
      });
    }
    return this.models.get(selector) ?? selector.split("/").slice(1).join("/");
  }

  /** Answer the question of a session that is not in view. It says whether Servo took it. */
  answer = (id: string, choice: Pick<Choice, "answer">) => this.asksIn(id, "answer", choice.answer);
  /** Go on with the turn that failed, in a session that is not in view. It says whether Servo does. */
  retry = (id: string) => this.asksIn(id, "turn.retry", {});

  private async asksIn(id: string, ...call: ["answer", Servo.Answer] | ["turn.retry", object]): Promise<boolean> {
    const ask = (handle: string) => (call[0] === "answer" ? this.server.askIn(handle, ...call) : this.server.askIn(handle, ...call));
    try {
      const open = this.desk.openHere(id);
      if (open) await ask(open.handle!);
      else {
        // A preview is nobody being there, so what the session does when it is alone stays as it is.
        const opening = await this.server.ask("sessions.open", { id, as: "preview" });
        if (!("opened" in opening)) {
          this.opens(id);
          return false;
        }
        const { handle } = opening.opened;
        try {
          await ask(handle);
        } finally {
          this.server.call("sessions.close", { handle }, () => {});
        }
      }
      // It may have asked something else in the meantime.
      this.details.delete(id);
      this.changed();
      return true;
    } catch (error) {
      this.fails(error);
      return false;
    }
  }
}

/** The buttons of a question that can be answered without the rest of its card: it is one short command that hides nothing. */
export function quickly(ask: Ask | null): { no: Choice; once: Choice } | null {
  if (!ask?.command || ask.question || ask.warning || ask.command.length > 160 || ask.command.includes("\n")) return null;
  // Its card marks the parts that Servo asks about, so here it has to be all of it.
  const { length } = ask.command;
  if (ask.marks.some((it) => it.from > 0 || it.to < length)) return null;
  const no = ask.choices.find((it) => it.kind === "no");
  const once = ask.choices.find((it) => it.kind === "once");
  return no && once ? { no, once } : null;
}

/** The most of a question, and of each of its choices, that has room in the sidebar. */
const BRIEF = { text: 160, choice: 24, choices: 3 };

/** What can be answered in the sidebar: a short question with a few short choices. A command isn't shown there, so it can't be approved there either. */
export interface Brief {
  choices: { name: string; answer: Servo.Answer }[];
}
export function briefly(ask: Ask | null): Brief | null {
  const it = ask?.question;
  if (!ask || !it || it.takesSeveral || it.previews.length || ask.steps || ask.page || ask.sheet || ask.lines || ask.warning || hasMore(ask) || ask.title.length > BRIEF.text || ask.title.includes("\n")) return null;
  if (it.choices.length < 2 || it.choices.length > BRIEF.choices) return null;
  const names = it.choices.map(spelled);
  if (names.some((name) => name.length > BRIEF.choice || name.includes("\n"))) return null;
  return {
    choices: names.map((name, n) => ({ name, answer: { question_id: it.id, reply: { answered_choices: { choices: [it.choices[n]!] } } } })),
  };
}

/** A name for a file, from a title that can have anything in it. */
export function fileOf(title: string): string {
  const plain = title.replace(/[\p{C}\p{Zl}\p{Zp}]+/gu, " ").replace(/[/:\\]+/g, "-").replace(/\s+/g, " ").replace(/^[.\s]+/, "").trim();
  return [...plain].slice(0, 80).join("").trim() || "Session";
}
