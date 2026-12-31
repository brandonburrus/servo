import type * as Servo from "servo-protocol";
import type { Conversation } from "./conversation";
import { Problem, type Server } from "./server";
import { Store } from "./store";

/** The forms that a step can be read in, in the order they stand in. */
export const FORMS = ["details", "request", "request_body", "review", "records"] as const;
export type Form = (typeof FORMS)[number];

/** A step, with what the list says of it. */
export interface Step {
  /** Its place in all of them, by which Servo knows it. */
  at: number;
  row: Servo.BrowserRow;
  text: string;
  /** The command itself, in the list that says who allowed it. */
  command: string | null;
  /** What went wrong. */
  flag: Servo.BrowserCell | null;
  by: Servo.BrowserCell | null;
  /** How much a compaction saved, in place of a time. */
  size: string;
  took: string;
  cost: string;
  sent: string;
  got: string;
  isAgent: boolean;
  isCompaction: boolean;
}

export type Sorting = "Time" | "Cost";

/** How many forms of steps are kept once they were read. A raw request can be large. */
const KEPT = 12;
const TYPING = 120;

/** What each row is called, which stays the same when the session is read again. */
export function keysOf(rows: Servo.BrowserRow[]): string[] {
  const seen = new Map<string, number>();
  const keys: string[] = [];
  const keyOf = (at: number): string => {
    if (keys[at] !== undefined) return keys[at];
    const row = rows[at]!;
    // What an agent did can stand before the row that opens it.
    const name = `${row.within == null ? "" : keyOf(row.within)}/${row.text}`;
    const count = (seen.get(name) ?? 0) + 1;
    seen.set(name, count);
    return (keys[at] = `${name}#${count}`);
  };
  rows.forEach((_, at) => keyOf(at));
  return keys;
}

/** What a session did, step by step, as it was when it was read. */
export class Inspector extends Store {
  browser: Servo.Browser | null = null;
  problem: Problem | null = null;
  isAgain = false;
  view = 0;
  typed = "";
  sorted: Sorting | null = null;
  /** The agent whose steps are shown, by its row. */
  within: number | null = null;
  picked = 0;
  /** Whether the window has no room for the list and the step beside each other. */
  isNarrow = false;
  /** In a narrow window, whether the step stands in the place of the list. */
  isOpen = false;
  /** Where the list was scrolled to. */
  top = 0;
  /** Changes when the list should get the keyboard and have the step in view. */
  calls = 0;

  private handle: string | null = null;
  private form_: Form = "details";
  private found = new Set<number>();
  private keys: string[] = [];
  /** The step that was chosen where an agent was entered. */
  private before = new Map<number | null, { picked: number; view: number; top: number }>();
  private parts = new Map<string, Servo.PagePart[] | Problem>();
  private asking = new Set<string>();
  /** What stands there until what was chosen is read. */
  private last: { at: number; form: Form } | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private opening: Promise<void> | null = null;
  private findings = 0;
  /** The newest thing that had ended in the conversation when it was read. */
  private newest: number | null = null;
  private wants: string | null;
  private wantsCost = false;
  private wantsCall: string | null = null;

  constructor(readonly of: Conversation, private readonly server: Server, agent: string | null = null) {
    super();
    this.wants = agent;
  }

  /** Read the session, or read it again. What was chosen stays chosen. */
  read(): Promise<void> {
    return (this.opening ??= this.open().finally(() => {
      this.opening = null;
      this.isAgain = false;
      this.changed();
    }));
  }
  private async open() {
    const id = this.of.session;
    if (!id) return;
    this.isAgain = !!this.browser;
    this.problem = null;
    this.changed();
    const { handle: old } = this;
    const newest = newestOf(this.of);
    try {
      const { inspect, browser } = await this.server.ask("inspect.open", { id });
      this.handle = inspect;
      this.takes(browser);
      this.newest = newest ?? newestOf(this.of);
      if (old) this.lets(old);
    } catch (error) {
      this.problem = Problem.of(error);
    }
  }
  private takes(browser: Servo.Browser) {
    const { rows } = browser;
    const keys = keysOf(rows);
    const same = (at: number | null) => {
      const found = at === null ? -1 : keys.indexOf(this.keys[at] ?? "");
      return found < 0 ? null : found;
    };
    const isFirst = !this.browser;
    const [picked, within] = [same(this.picked), same(this.within)];
    const before = [...this.before].flatMap(([at, it]): [number | null, typeof it][] => {
      const [level, chosen] = [same(at), same(it.picked)];
      return chosen === null || (at !== null && level === null) ? [] : [[level, { ...it, picked: chosen }]];
    });
    this.before = new Map(before);
    this.browser = browser;
    this.reads += 1;
    this.openers = new Set(rows.flatMap((it) => it.within ?? []));
    this.keys = keys;
    this.parts.clear();
    this.last = null;
    this.within = within;
    this.picked = picked ?? this.firstOf(within);
    if (isFirst) {
      this.picked = browser.start ?? 0;
      const agent = this.wants === null ? -1 : rows.findIndex((it, at) => it.text === `Agent ${this.wants}` && this.opens(at));
      this.wants = null;
      if (agent >= 0) this.goInto(agent);
      else if (!this.has(this.picked)) this.picked = this.firstOf(null);
      if (this.wantsCost) this.lookAtCost();
      if (this.wantsCall !== null) this.leadTo(this.wantsCall);
      this.calls += 1;
    }
    if (this.typed) this.find();
    this.load();
  }
  private firstOf = (within: number | null) => Math.max(0, this.browser!.rows.findIndex((it) => (it.within ?? null) === within));

  /** Nobody looks at it any more. Servo keeps only so many open. */
  close() {
    clearTimeout(this.timer);
    if (this.handle) this.lets(this.handle);
    this.handle = null;
  }
  private lets(inspect: string) {
    // Servo has forgotten it already when it was started anew.
    this.server.ask("inspect.close", { inspect }).catch(() => {});
  }

  /** How many steps ended since the session was read. */
  get fresh(): number {
    if (!this.browser || !this.of.isLoaded) return 0;
    // A session that was opened for this may be read before its conversation is there.
    const newest = (this.newest ??= newestOf(this.of)!);
    return this.of.transcript.loaded.filter((it) => it.order > newest && isStep(it.block)).length;
  }

  // The list

  private columnOf = (name: string) => this.browser?.columns?.findIndex((it) => it.name === name) ?? -1;
  private cell = (row: Servo.BrowserRow, name: string) => row.cells?.[this.columnOf(name)];
  /** The rows that others are within. */
  private openers = new Set<number>();
  private opens = (at: number) => this.openers.has(at);

  /** Counts how often it was read, so that what was made of its rows is made once for each time. */
  private reads = 0;
  private made = new Map<string, { of: string; it: unknown }>();
  private once<T>(name: string, of: unknown[], make: () => T): T {
    const key = JSON.stringify([this.reads, this.within, ...of]);
    const was = this.made.get(name);
    if (was?.of === key) return was.it as T;
    const it = make();
    this.made.set(name, { of: key, it });
    return it;
  }

  get views(): { name: string; count: number }[] {
    return this.once("views", [], () => (this.browser?.views ?? []).map((it, at) => ({ name: it.name.replace("&", "and"), count: this.rowsOf(at).length })));
  }
  /** Where the view with who allowed each command is, and the one with what each step took. */
  get isPermissions() {
    return !!this.browser?.views[this.view]?.other;
  }
  get isTable() {
    return !!this.browser?.views[this.view]?.headings;
  }
  /** Whether the list is all that happened, in the order it did. */
  get isWhole() {
    return this.view === 0 && !this.typed.trim();
  }

  private isBelow(at: number, level: number | null): boolean {
    for (let up = this.browser!.rows[at]!.within ?? null; ; up = this.browser!.rows[up]!.within ?? null) {
      if (up === level) return true;
      if (up === null) return false;
    }
  }
  private rowsOf(view: number): number[] {
    const { browser, within } = this;
    const { within: hasInner, headings: isTable } = browser?.views[view] ?? {};
    return (browser?.rows ?? []).flatMap((row, at) =>
      // What stands for others would count them twice in a table of figures.
      row.kind !== "label" && !(isTable && (row.kind === "whole" || row.kind === "head")) && row.views.includes(view) && (hasInner ? this.isBelow(at, within) : (row.within ?? null) === within) ? [at] : []);
  }

  /** The steps of the list, as it is drawn. */
  get steps(): Step[] {
    return this.once("steps", [this.view, this.typed, this.sorted, this.findings, this.found.size], () => this.listed());
  }
  private listed(): Step[] {
    const { browser, sorted } = this;
    if (!browser) return [];
    const typed = this.typed.trim().toLowerCase();
    let rows = this.rowsOf(this.view);
    if (typed)
      rows = rows.filter((at) => this.found.has(at) || `${browser.rows[at]!.text} ${browser.rows[at]!.other ?? ""}`.toLowerCase().includes(typed));
    if (sorted && this.isTable) {
      const value = (at: number) => this.cell(browser.rows[at]!, sorted)?.value ?? -1;
      rows.sort((a, b) => value(b) - value(a));
    }
    return rows.map((at) => this.stepOf(at));
  }

  stepOf(at: number): Step {
    const row = this.browser!.rows[at]!;
    const isAgent = this.opens(at);
    const result = this.cell(row, "Result");
    const isTold = result?.tone === "alert" || result?.tone === "warn";
    const cost = this.cell(row, "Cost")?.text ?? "";
    const size = /^~(\S+) → (\S+) tokens$/.exec(result?.text ?? "");
    return {
      at, row, isAgent, isCompaction: row.mark.text === "▰",
      text: isAgent ? row.text.replace(/^Agent /, "") : row.text,
      command: this.isPermissions ? (row.other ?? null) : null,
      flag: isTold ? result! : null,
      by: this.isPermissions ? (this.cell(row, "Allowed") ?? null) : null,
      size: size ? `${size[1]} to ${size[2]}` : "",
      took: this.cell(row, "Time")?.text || this.cell(row, "Took")?.text || "",
      // A model without a price has none in any row, and saying so in each helps nobody.
      cost: cost === "Unknown" ? "" : cost,
      sent: this.cell(row, "In")?.text ?? "", got: this.cell(row, "Out")?.text ?? "",
    };
  }

  /** What stands at the right of the bar: the time and cost of all that is listed. */
  get sum(): { took: string; cost: string } {
    const at = this.browser?.rows.findIndex((it) => it.kind === "whole" && (it.within ?? null) === this.within) ?? -1;
    return at < 0 ? { took: "", cost: "" } : this.stepOf(at);
  }
  private has = (at: number) => this.rowsOf(this.view).includes(at);

  look(view: number) {
    this.view = view;
    this.sorted = null;
    this.top = 0;
    if (!this.has(this.picked)) this.picked = this.rowsOf(view)[0] ?? this.picked;
    this.load();
  }
  /** Show what the session cost, whatever was looked at before. */
  lookAtCost() {
    this.wantsCost = !this.browser;
    const at = this.browser?.views.findIndex((it) => it.headings) ?? -1;
    if (at < 0) return;
    this.typed = "";
    this.look(at);
  }
  sort(by: Sorting) {
    this.sorted = this.sorted === by ? null : by;
    this.top = 0;
    this.changed();
  }
  type(text: string) {
    this.typed = text;
    this.top = 0;
    this.found.clear();
    this.find();
    this.changed();
  }
  private find() {
    clearTimeout(this.timer);
    const mine = (this.findings += 1);
    const text = this.typed.trim();
    if (!text) return;
    this.timer = setTimeout(async () => {
      const { handle } = this;
      if (!handle) return;
      try {
        const { rows } = await this.server.ask("inspect.find", { inspect: handle, text });
        if (mine !== this.findings || handle !== this.handle) return;
        this.found = new Set(rows);
        this.changed();
      } catch (error) {
        if (mine === this.findings && isGone(error)) void this.read();
      }
    }, TYPING);
  }

  // The step

  pick(at: number, isOpen = true) {
    this.picked = at;
    this.isOpen = isOpen || this.isOpen;
    this.load();
  }
  /** Go to a step that something leads to, whatever is listed now. */
  lead(at: number, form: Form | null = null) {
    const row = this.browser?.rows[at];
    if (!row) return;
    const level = row.within ?? null;
    if (level !== this.within) {
      this.leaves();
      this.within = level;
    }
    this.typed = "";
    if (!this.has(at)) this.view = 0;
    if (form) this.form_ = form;
    this.calls += 1;
    this.pick(at);
  }
  /** Go to the command that ran as `call`, once the session is read. One that is not there leaves the newest step. */
  leadTo(call: string) {
    this.wantsCall = this.browser ? null : call;
    // A model can begin to number its calls anew, and the last one is meant.
    const at = this.browser?.rows.findLastIndex((it) => it.id?.replace(/^\d+:/, "") === call) ?? -1;
    if (at >= 0) this.lead(at, "details");
  }
  /** The step `by` places away in the list. */
  move(by: number) {
    const steps = this.steps.map((it) => it.at);
    if (!steps.length) return;
    const now = steps.indexOf(this.picked);
    this.pick(steps[Math.max(0, Math.min(steps.length - 1, now < 0 ? 0 : now + by))]!, false);
  }
  fits(isNarrow: boolean) {
    if (isNarrow === this.isNarrow) return;
    this.isNarrow = isNarrow;
    this.changed();
  }
  showList() {
    this.isOpen = false;
    this.calls += 1;
    this.changed();
  }

  /** The agents that were entered, the outermost first. */
  get way(): { at: number; name: string }[] {
    const way: { at: number; name: string }[] = [];
    for (let at = this.within; at !== null; at = this.browser?.rows[at]?.within ?? null) way.unshift({ at, name: this.stepOf(at).text });
    return way;
  }
  /** What the level is called in the history of the window. */
  get level(): string {
    return this.within === null ? "" : (this.keys[this.within] ?? "");
  }
  /** Show the steps of the agent `key`, or of the session. */
  enter(key: string) {
    const at = key ? this.keys.indexOf(key) : -1;
    const level = at < 0 ? null : at;
    if (level === this.within || !this.browser) return;
    const isDeeper = level !== null && !this.way.some((it) => it.at === level);
    this.leaves();
    if (isDeeper) this.goInto(level);
    else {
      const was = this.before.get(level);
      this.within = level;
      this.view = was?.view ?? 0;
      this.top = was?.top ?? 0;
      this.picked = was?.picked ?? this.firstOf(level);
    }
    this.isOpen = false;
    this.typed = "";
    this.sorted = null;
    this.calls += 1;
    this.load();
  }
  /** Where Escape goes from an agent: to the one that started it, or to the session. */
  get outer(): string | null {
    if (this.within === null) return null;
    const up = this.browser?.rows[this.within]?.within ?? null;
    return up === null ? "" : this.keyOf(up);
  }
  keyOf = (at: number) => this.keys[at] ?? "";
  private leaves() {
    this.before.set(this.within, { picked: this.picked, view: this.view, top: this.top });
  }
  private goInto(at: number) {
    this.within = at;
    this.view = 0;
    this.top = 0;
    this.form_ = "details";
    this.picked = this.firstOf(at);
  }

  get forms(): Form[] {
    const sheets = this.browser?.rows[this.picked]?.sheets ?? [];
    return FORMS.filter((it) => sheets.includes(it));
  }
  /** The form that was chosen, or the first one where a step has no such form. */
  get form(): Form {
    return this.forms.includes(this.form_) ? this.form_ : "details";
  }
  show(form: Form) {
    this.form_ = form;
    this.load();
  }
  /** What is drawn: the step that was chosen, or the one before it until that is read. */
  get shown(): { at: number; form: Form } | null {
    return this.isRead(this.picked, this.form) ? { at: this.picked, form: this.form } : this.last;
  }
  sheet = (at: number, sheet: Servo.Sheet) => this.parts.get(`${at} ${sheet}`);
  private isRead = (at: number, form: Form) => sheetsOf(this.browser?.rows[at], form).every((it) => this.parts.has(`${at} ${it}`));

  private load() {
    const { picked, form } = this;
    const sheets = sheetsOf(this.browser?.rows[picked], form);
    if (this.isRead(picked, form)) this.last = { at: picked, form };
    else for (const it of sheets) void this.readSheet(picked, it);
    this.changed();
  }
  private async readSheet(row: number, sheet: Servo.Sheet) {
    const name = `${row} ${sheet}`;
    const { handle } = this;
    if (this.parts.has(name) || this.asking.has(name) || !handle) return;
    this.asking.add(name);
    let said: Servo.PagePart[] | Problem;
    try {
      said = (await this.server.ask("inspect.read", { inspect: handle, row, sheet })).parts ?? [];
    } catch (error) {
      said = Problem.of(error);
    }
    this.asking.delete(name);
    // It was read again meanwhile, and its rows can be others.
    if (handle !== this.handle) return this.browser && this.load();
    if (said instanceof Problem && isGone(said)) {
      this.handle = null;
      return void this.read();
    }
    this.parts.set(name, said);
    for (const old of this.parts.keys()) {
      if (this.parts.size <= KEPT) break;
      const at = Number(old.split(" ")[0]);
      if (at !== this.picked && at !== this.last?.at) this.parts.delete(old);
    }
    if (this.isRead(this.picked, this.form)) this.last = { at: this.picked, form: this.form };
    this.changed();
  }

  /** What Escape does before it leaves. It says whether there was anything. */
  back(): boolean {
    if (this.typed) this.type("");
    else if (this.isNarrow && this.isOpen) this.showList();
    else return false;
    return true;
  }
}

/** What a form of a step is made of. A step that is not sent any more says so, and a review says what came of it, which its details know. */
function sheetsOf(row: Servo.BrowserRow | undefined, form: Form): Servo.Sheet[] {
  if (!row) return [];
  return [
    ...(form === "details" || form === "review" || row.faded ? ["details" as const] : []),
    ...(form === "details" ? [] : [form]),
    ...(form === "review" && row.sheets.includes("review_body") ? ["review_body" as const] : []),
  ];
}

const isGone = (error: unknown) => error instanceof Problem && (error.code === "not_open" || error.code === "gone");
const STEPS = new Set(["user", "outside", "reply", "thought", "command", "shell", "agent"]);
const isStep = (it: Servo.Block) => it.state !== "live" && STEPS.has(it.kind);
const newestOf = (it: Conversation) =>
  it.isLoaded ? (it.transcript.lastBlock((block, order) => (isStep(block) ? order : undefined)) ?? 0) : null;
