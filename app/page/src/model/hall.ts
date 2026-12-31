import type { Desk } from "./desk";
import { Search } from "./search";
import { CHATS, type Item, STATES, type State } from "./sidebar";
import { Store } from "./store";

export type By = "state" | "workspace" | "date";
export const BYS: Record<By, string> = { state: "State", workspace: "Project", date: "Date" };

export interface HallGroup {
  id: string;
  name: string;
  items: Item[];
  /** What works or needs the owner says more, so it has cards. */
  isBig: boolean;
}

/** How many rows are drawn at first, and how many more each time the end is near. */
const PAGE = 120;

/** The page for finding one session among many. It keeps what was looked for while the owner is elsewhere. */
export class Hall extends Store {
  text = "";
  state: State | null = null;
  by: By = "state";
  picks = new Set<string>();
  most = PAGE;
  /** Where it was scrolled to. */
  top = 0;
  readonly search: Search;

  constructor(readonly desk: Desk, public root: string | null) {
    super();
    this.search = new Search(desk);
  }

  set(change: Partial<Pick<Hall, "text" | "state" | "by" | "root">>) {
    Object.assign(this, change);
    this.most = PAGE;
    this.top = 0;
    if ("text" in change || "root" in change) this.search.for(this.text, this.root === CHATS ? null : this.root);
    this.changed();
  }
  more() {
    this.most += PAGE;
    this.changed();
  }
  pick(id: string) {
    if (!this.picks.delete(id)) this.picks.add(id);
    this.changed();
  }
  pickNone() {
    this.picks.clear();
    this.changed();
  }

  /** Those that are picked and still there. */
  get picked(): Item[] {
    return this.desk.items().filter((it) => this.picks.has(it.id));
  }

  get items(): Item[] {
    const text = this.text.trim().toLowerCase();
    return this.desk.items().filter((it) =>
      (!this.root || it.root === this.root) && (!this.state || it.state === this.state) &&
      (!text || `${it.name} ${it.branch ?? ""} ${this.root ? "" : this.desk.nameOf(it.root)}`.toLowerCase().includes(text) || this.search.has(it.id)));
  }

  groups(now = new Date()): HallGroup[] {
    const { items, by } = this;
    const group = (id: string, name: string, own: Item[], isBig = false): HallGroup => ({ id, name, items: own, isBig });
    const all =
      by === "state"
        ? (Object.keys(STATES) as State[]).map((state) =>
            group(state, STATES[state], items.filter((it) => it.state === state), state === "needsYou" || state === "working"))
        : by === "workspace"
          ? [...new Set(items.map((it) => it.root))].map((root) => group(root, this.desk.nameOf(root), items.filter((it) => it.root === root)))
          : ["Today", "This week", "Earlier"].map((name) => group(name, name, items.filter((it) => dayOf(it.used, now) === name)));
    return all.filter((it) => it.items.length);
  }

  /** What Escape does first. It says whether there was anything. */
  back(): boolean {
    if (this.picks.size) this.pickNone();
    else if (this.text) this.set({ text: "" });
    else return false;
    return true;
  }
}

/** The part of the list by date that a time is in. A week begins on Monday. */
export function dayOf(at: number, now: Date): string {
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const monday = new Date(today);
  monday.setDate(today.getDate() - ((today.getDay() + 6) % 7));
  return at >= today.getTime() ? "Today" : at >= monday.getTime() ? "This week" : "Earlier";
}
