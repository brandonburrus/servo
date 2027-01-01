import type * as Servo from "servo-protocol";
import { spelled } from "./seen";
import { Store } from "./store";

const PARTS = ["markdown", "said", "label", "tasks", "code", "picture", "rule"];

/** Whether this version draws all of `review`. A yes to what it leaves out would be a yes to something unseen. */
export const isWhole = ({ tabs = [] }: Servo.QuestionReview) =>
  tabs.every(({ parts }) => parts.every((it) => PARTS.includes(it.type) && (it.type !== "tasks" || it.tasks.every((one) => ["task", "any_order"].includes(one.type)))));

/** What `choice` is called and does, with what was `given` for its fields. */
export function wordsOf({ label, says, with_notes, more }: Servo.ReviewChoice, isNoted: boolean, given: Given = {}): Servo.ReviewWords {
  const words = isNoted && with_notes ? with_notes : { label, says };
  let text = words.says;
  for (const { id, value, said } of more?.fields ?? []) {
    // What stands apart in a list, such as a model and its effort.
    const is = (given[id] ?? value).trim().replaceAll("  ", ", ");
    text = text.replaceAll(`{${id}}`, () => (is && said ? said.replace("{}", () => is) : is));
  }
  return { label: spelled(words.label), says: spelled(text) };
}

type Given = Record<string, string>;

/** Something long that the owner reads, such as a plan, with the notes that they write meanwhile. */
export class Review extends Store {
  notes: string;
  /** The part that is shown, counted from 0. */
  tab: number;
  /** Whether they chose an answer that needs notes and wrote none. */
  wants = false;
  problem: string | null = null;
  isBusy = false;
  /** It was answered here, or put aside. */
  isOver = false;
  /** Where each part was left. */
  readonly spots = new Map<string, number>();
  private readonly given = new Map<string, Given>();
  private began: string;
  private sent = "";

  constructor(public title: string, public content: Servo.QuestionReview, /** The question that it answers, or none when it only takes notes. */ readonly question: Servo.QuestionId | null) {
    super();
    this.notes = this.began = content.notes ?? "";
    this.tab = Math.min(content.start ?? 0, Math.max(0, (content.tabs?.length ?? 0) - 1));
  }

  /** The same where the owner is in it, without anything to answer. */
  toRead(): Review {
    const { title, content: { notes: _, answers: __, ...content }, tab, spots } = this;
    const it = new Review(title, content, null);
    it.tab = tab;
    for (const [name, spot] of spots) it.spots.set(name, spot);
    return it;
  }
  get isNoted() {
    return !!this.notes.trim();
  }
  /** What they wrote that nobody else has. */
  get unsaved() {
    return this.isNoted && this.notes !== this.began ? this.notes : null;
  }
  get tabs() {
    return this.content.tabs ?? [];
  }
  /** The answers that can be given. Of what is not all shown, those that approve nothing. */
  get answers() {
    const all = this.content.answers ?? [];
    return isWhole(this.content) ? all : all.filter((it, n) => it.needs_notes || n === all.length - 1);
  }
  givenFor = (id: string): Given => this.given.get(id) ?? {};

  /** Show how it stands by now, and leave the owner where they are. */
  shows(title: string, content: Servo.QuestionReview) {
    if (content === this.content) return;
    const name = this.tabs[this.tab]?.name;
    this.title = title;
    this.content = content;
    this.tab = Math.max(0, this.tabs.findIndex((it) => it.name === name));
    this.changed();
  }
  turns(tab: number) {
    if (!this.tabs[tab]) return;
    this.tab = tab;
    this.changed();
  }
  /** The part called `name`, which links in the others lead to. */
  named = (name: string) => {
    let is = name;
    try {
      is = decodeURIComponent(name);
    } catch {
      // It is a name with a percent sign in it.
    }
    return this.tabs.findIndex((it) => it.name === is || `./${it.name}` === is);
  };
  write(notes: string) {
    this.notes = notes;
    if (this.isNoted) this.wants = false;
    this.problem = null;
    this.changed();
  }
  gives(answer: string, field: string, value: string) {
    this.given.set(answer, { ...this.givenFor(answer), [field]: value });
    this.changed();
  }
  asksForNotes() {
    this.wants = true;
    this.changed();
  }
  /** The notes to send, which come back when they do not arrive. */
  takes(): string {
    this.sent = this.notes;
    this.began = this.notes = "";
    this.changed();
    return this.sent;
  }
  fails(problem: string) {
    this.problem = problem;
    this.isBusy = false;
    if (!this.isNoted) this.notes = this.sent;
    this.changed();
  }
  waits() {
    this.isBusy = true;
    this.problem = null;
    this.changed();
  }
  reply(answer: string | null): Servo.ReviewReply {
    const given = answer === null ? [] : Object.entries(this.givenFor(answer));
    return { notes: this.notes, ...(answer === null ? {} : { answer }), ...(given.length ? { given } : {}) };
  }
}

/** The tasks that have none below them, in their order. */
export const tasksIn = (items: Servo.PlanItem[]): Servo.PlanTask[] =>
  items.flatMap((it) => (it.type === "task" ? [it] : it.type === "any_order" ? it.tasks : []))
    .flatMap((it) => (it.below?.length ? tasksIn(it.below) : [it]));

/** The first `most` of these tasks, with what they are below, and those that are left. */
export function firstTasks(items: Servo.PlanItem[], most: number): { items: Servo.PlanItem[]; left: Servo.PlanTask[] } {
  const all = tasksIn(items);
  const kept = new Set(all.slice(0, most));
  const one = <T extends Servo.PlanTask>(it: T): T[] => {
    if (!it.below?.length) return kept.has(it) ? [it] : [];
    const below = cut(it.below);
    return below.length ? [{ ...it, below }] : [];
  };
  const cut = (of: Servo.PlanItem[]): Servo.PlanItem[] =>
    of.flatMap((it): Servo.PlanItem[] => {
      if (it.type === "task") return one(it);
      const tasks = it.type === "any_order" ? it.tasks.flatMap(one) : [];
      return tasks.length ? [{ ...it, tasks } as Servo.PlanItem] : [];
    });
  // What is below a new task is new too.
  const marks = new Map<Servo.PlanTask, Servo.PlanTask["change"]>();
  const mark = (it: Servo.PlanTask, above: Servo.PlanTask["change"]) => {
    const change = it.change ?? above;
    marks.set(it, change);
    for (const one of it.below ?? []) marksIn(one, change);
  };
  const marksIn = (it: Servo.PlanItem, above?: Servo.PlanTask["change"]) =>
    it.type === "task" ? mark(it, above) : it.type === "any_order" && it.tasks.forEach((one) => mark(one, above));
  for (const it of items) marksIn(it);
  return { items: cut(items), left: all.slice(most).map((it) => ({ ...it, change: marks.get(it) ?? null })) };
}

/** What a line about a plan says: how it stands, what it is about, what there is to say of that, and the owner's notes. */
export function planLine(text: string): { head: string; about: string; rest: string; below: string } {
  const [first = "", ...below] = text.split("\n");
  const [start = "", ...rest] = first.split("  ");
  const head = /^(?:Task:|(?:Changed plan|Plan)(?: approved(?: with notes)?| completed| canceled| mode:|(?= )))/u.exec(start)?.[0] ?? "";
  return { head, about: start.slice(head.length).trim(), rest: rest.join("  ").trim(), below: below.join("\n") };
}
