import { Store } from "./store";

/** What the typed word at the caret asks for. Taking an offer replaces `from` to `to`. */
export interface Asked {
  from: number;
  to: number;
  /** What was typed of the name, without the `/`, `@`, or `#` before it. */
  typed: string;
}

/** The drawing before a name: the path of an icon in a box of 16, or a picture. */
export type Drawing = { path: string; isSolid?: boolean; color?: string } | { src: string };

/** One row of the list over the message field. */
export interface Offer {
  id: string;
  name: string;
  drawing: Drawing;
  /** What there is to know of it, in a column of its own. */
  note?: string;
  /** Said at the right, such as `Current`, the number of an issue, or a shortcut. */
  tags?: { text: string; color?: string }[];
  /** The heading that it stands under. Neighbors with the same one share it. */
  group?: string;
  /** Whether the list opens on it. */
  isCurrent?: boolean;
  /** What `Return` puts in place of what was typed. `Tab` does so too. */
  put?: string;
  /** What `Return` or a click does instead, once the typed words are gone. */
  act?: () => void;
}

export interface Offers {
  rows: Offer[];
  /** What the list says while it has no rows. */
  none: string;
  /** The rows are still looked for, and `none` says where. */
  isComing?: boolean;
  /** There is nothing here that could be named like that, so no list opens. */
  isAbsent?: boolean;
  /** No row is chosen until the arrows go to one, because what was typed may be what is meant. */
  isLoose?: boolean;
}

/** Something that can be named in the message field. */
export interface Source {
  /** What the list is of, for those who can't see it. */
  label: string;
  /** How wide the names are, so that all notes begin in one column. */
  nameWidth: number;
  /** What is asked for with the caret at `at`, if this source is. */
  asks(text: string, at: number): Asked | null;
  /**
   * Find what could be meant. `tell` can be called at once, later, and more than once. What an older question
   * is told is dropped.
   */
  find(asked: Asked, tell: (offers: Offers) => void): void;
}

/** The list over the message field: what it offers for the words at the caret, and which row is chosen. */
export class Finder extends Store {
  source: Source | null = null;
  asked: Asked | null = null;
  offers: Offers | null = null;
  /** The row that `Return` takes, or -1. */
  at = -1;
  private text = "";
  private caret = -1;
  private closedOn: string | null = null;
  private question = 0;
  private hasMoved = false;
  /** The question that the rows in view answer. */
  private answered = 0;
  /** A row was asked for while the rows of fewer letters stood there, so the first one of this question is taken once it comes. */
  private wanted: { question: number; puts: boolean } | null = null;

  constructor(public sources: Source[], private readonly write: (text: string, at: number) => void) {
    super();
  }

  get isOpen() {
    return this.offers !== null && !this.offers.isAbsent;
  }

  /** The field holds `text` with the caret at `caret`. */
  look(text: string, caret: number) {
    if (text === this.text && caret === this.caret) return;
    if (text !== this.text) this.closedOn = null;
    this.text = text;
    this.caret = caret;
    this.ask();
  }

  /** The field got `text` in another way than by typing, so no list opens for it. */
  got(text: string) {
    if (text === this.text) return;
    this.text = text;
    this.caret = text.length;
    this.closedOn = text;
    this.ask();
  }

  /** Ask once more, such as after there is more to offer. */
  ask(keepsRow = false) {
    const was = this.source;
    this.source = null;
    this.asked = null;
    if (this.closedOn !== this.text) {
      for (const it of this.sources) {
        const asked = it.asks(this.text, this.caret);
        if (!asked) continue;
        this.source = it;
        this.asked = asked;
        break;
      }
    }
    const isWanted = keepsRow && this.wanted?.question === this.question;
    const mine = (this.question += 1);
    this.wanted = isWanted ? { ...this.wanted!, question: mine } : null;
    if (!keepsRow) this.hasMoved = false;
    if (!this.source || !this.asked) {
      if (!this.offers) return;
      this.offers = null;
      return this.changed();
    }
    // Another list must not stand there while this one is looked for.
    if (was !== this.source) this.offers = null;
    this.source.find(this.asked, (found) => {
      if (mine !== this.question) return;
      const offers = { ...found, rows: inGroups(found.rows) };
      const on = this.hasMoved ? this.offers?.rows[this.at]?.id : undefined;
      const same = on === undefined ? -1 : offers.rows.findIndex((it) => it.id === on);
      const current = offers.rows.findIndex((it) => it.isCurrent);
      this.offers = offers;
      this.answered = mine;
      this.at = same >= 0 ? same : current >= 0 ? current : offers.isLoose || !offers.rows.length ? -1 : 0;
      const { wanted } = this;
      if (wanted?.question === mine && (this.at >= 0 || !offers.isComing)) {
        this.wanted = null;
        if (this.at >= 0) return this.take(this.at, wanted.puts);
      }
      this.changed();
    });
    this.changed();
  }

  /** The same, and the row that was chosen stays so. */
  more() {
    this.ask(true);
  }

  move(by: 1 | -1) {
    const count = this.offers?.rows.length ?? 0;
    if (count) this.point(this.at < 0 ? (by > 0 ? 0 : count - 1) : (this.at + by + count) % count);
  }

  point(at: number) {
    if (this.at === at) return;
    this.at = at;
    this.hasMoved = true;
    this.changed();
  }

  /** Close it until the text changes. */
  close() {
    this.closedOn = this.text;
    this.ask();
  }

  /** Take a row. `puts` only writes its name, as `Tab` does. */
  take(at = this.at, puts = false) {
    const offer = this.offers?.rows[at];
    const { asked } = this;
    if (!offer || !asked) return;
    const put = (text: string) =>
      this.write(this.text.slice(0, asked.from) + text + this.text.slice(asked.to), asked.from + text.length);
    if (offer.act && !(puts && offer.put !== undefined)) {
      put("");
      offer.act();
    } else put(offer.put ?? offer.name);
  }

  /** Take the chosen row, or the one that will be, when the rows still are those of fewer letters. */
  private takeChosen(puts: boolean) {
    if (this.answered === this.question || this.hasMoved) this.take(this.at, puts);
    else this.wanted = { question: this.question, puts };
  }

  /** Whether the key was one for the list. */
  press(key: { key: string; shiftKey: boolean; metaKey: boolean; altKey: boolean; ctrlKey: boolean }): boolean {
    if (!this.isOpen || key.metaKey || key.altKey || key.ctrlKey) return false;
    switch (key.key) {
      case "Escape":
        this.close();
        return true;
      case "ArrowDown":
      case "ArrowUp":
        if (!this.offers!.rows.length) return false;
        this.move(key.key === "ArrowDown" ? 1 : -1);
        return true;
      case "Tab":
        if (key.shiftKey) this.move(-1);
        else if (this.at < 0) this.move(1);
        else this.takeChosen(true);
        return true;
      case "Enter":
        if (key.shiftKey || this.at < 0) return false;
        this.takeChosen(false);
        return true;
      default: return false;
    }
  }
}

/** Each row once, and each group in one piece where its first row is. Two rows with one ID would stay in the list and look chosen after they are gone. */
export function inGroups(rows: Offer[]): Offer[] {
  const groups = new Map<string | undefined, Map<string, Offer>>();
  const known = new Set<string>();
  for (const it of rows) {
    if (known.has(it.id)) continue;
    known.add(it.id);
    const group = groups.get(it.group) ?? new Map<string, Offer>();
    groups.set(it.group, group.set(it.id, it));
  }
  return [...groups.values()].flatMap((it) => [...it.values()]);
}

/** How well `name` fits what was typed: from its start, from one of its words, or anywhere. */
function rank(name: string, typed: string): number {
  const it = name.toLowerCase();
  if (it.startsWith(typed)) return 0;
  if (it.split(/[-:./_\s]/).some((word) => word.startsWith(typed))) return 1;
  return it.includes(typed) ? 2 : 3;
}

/** The rows whose name has what was typed, the best first and otherwise as they were. */
export function fitting<T>(rows: T[], typed: string, nameOf: (row: T) => string): T[] {
  const low = typed.toLowerCase();
  if (!low) return rows;
  return rows
    .map((row) => ({ row, rank: rank(nameOf(row), low) }))
    .filter((it) => it.rank < 3)
    .sort((a, b) => a.rank - b.rank)
    .map((it) => it.row);
}
