import type { Conversation } from "./conversation";
import type { Desk } from "./desk";
import { runsHere } from "./own";
import { Problem } from "./server";
import { Store } from "./store";

type Spot = { root: string } | { session: string };
const same = (a: Spot | null, b: Spot | null) => JSON.stringify(a) === JSON.stringify(b);

/** What the window shows, and what it showed before. */
export class Place extends Store {
  conversation: Conversation | null = null;
  /** Changes when the field should get the keyboard, or the card. */
  fieldCalls = 0;
  cardCalls = 0;
  endCalls = 0;
  /** The menu under the field that a command opens. */
  menu: { kind: "Model" | "Effort"; calls: number } | null = null;
  /** Changes when the menu of the branch button should open. */
  branchCalls = 0;
  quits: () => void = () => {};
  private past: Spot[] = [];
  private at = -1;

  constructor(readonly desk: Desk) {
    super();
    desk.settled = (root) => this.new(root);
    desk.shown = (next, at) => {
      if (this.conversation === at && next.session) this.open(next.session);
    };
    desk.runs = (at, name, args) => {
      if (!runsHere(this, at, name, args)) void at.slash.run(name, args);
    };
  }

  private get spot(): Spot | null {
    const it = this.conversation;
    return it && (it.session ? { session: it.session } : { root: it.root });
  }

  open(session: string) {
    this.go({ session });
  }
  new(root: string) {
    this.go({ root });
  }

  /** A new session in the workspace that is in view, or else in the one used last. */
  newHere() {
    const root = this.conversation?.root ?? this.desk.lists.groups[0]?.root;
    if (root) this.new(root);
    else void this.chooseFolder();
  }

  private go(spot: Spot) {
    this.settle();
    const next = same(spot, this.spot) ? null : this.find(spot);
    if (next) {
      this.past = [...this.past.slice(0, this.at + 1), spot];
      this.at = this.past.length - 1;
      this.show(next);
    }
    this.toField();
  }

  /** The session that was new when it was shown has an ID by now. */
  private settle() {
    const { spot } = this;
    if (this.past[this.at] && spot) this.past[this.at] = spot;
  }

  private find = (spot: Spot) =>
    "root" in spot ? this.desk.newConversation(spot.root) : this.desk.conversation(spot.session);

  private show(next: Conversation) {
    const old = this.conversation;
    if (next === old) return;
    this.conversation = next;
    this.desk.shows(next);
    if (old) this.desk.leaves(old);
    this.changed();
  }

  /** Where `by` leads. A session that was deleted is passed over. */
  private step(by: number): number | null {
    for (let next = this.at + by; this.past[next]; next += by)
      if (!same(this.past[next]!, this.spot) && this.find(this.past[next]!)) return next;
    return null;
  }
  get canGoBack() {
    return this.step(-1) !== null;
  }
  get canGoForward() {
    return this.step(1) !== null;
  }

  move(by: 1 | -1) {
    this.settle();
    const next = this.step(by);
    if (next === null) return;
    this.at = next;
    this.show(this.find(this.past[next]!)!);
  }

  toMenu(kind: "Model" | "Effort") {
    this.menu = { kind, calls: (this.menu?.calls ?? 0) + 1 };
    this.changed();
  }

  toBranches() {
    this.branchCalls += 1;
    this.changed();
  }

  toField() {
    this.fieldCalls += 1;
    this.changed();
  }
  toCard() {
    this.cardCalls += 1;
    this.changed();
  }
  toEnd() {
    this.endCalls += 1;
    this.changed();
  }

  /** Start in a folder that the owner picks. */
  async chooseFolder() {
    const { first } = this.desk;
    if (first) return void (first.from || first.choose());
    try {
      const folder = await this.desk.host.chooseFolder();
      if (!folder) return;
      const root = await this.desk.add(folder);
      const now = this.conversation;
      // What was typed for a new session goes along.
      if (now?.isNew && now.draft) now.chooseRoot(root);
      else this.new(root);
    } catch (error) {
      this.conversation?.say(Problem.of(error));
    }
  }
}
