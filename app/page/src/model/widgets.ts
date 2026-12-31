import type * as Servo from "servo-protocol";
import type { Ask } from "./ask";
import { Problem } from "./server";
import { Store } from "./store";
import type { Asks } from "./undo";
import { spelled } from "./seen";
import { sentence } from "./words";

/** What stands beside each other in a row, with more room around it than between its parts. */
export interface Bit {
  /** What it begins with, for a mark that the app has an icon for. */
  icon: "ok" | "bad" | "live" | null;
  color: Servo.WidgetColor | null;
  parts: Part[];
}
export type Part =
  | { is: "text"; text: string; color: Servo.WidgetColor | null }
  | { is: "bar"; full: number; width: number; color: Servo.WidgetColor | null }
  | { is: "button"; label: string; does: Servo.WidgetPress };
type Button = Extract<Part, { is: "button" }>;

const MARKS: Record<string, "ok" | "bad"> = { "✓": "ok", "✔": "ok", "✗": "bad", "✘": "bad", "✕": "bad" };

/** The bits of `row`. A widget writes for a terminal, where two spaces or more keep things apart. */
export function bitsOf(row: Servo.WidgetPiece[], isLine = false): Bit[] {
  const bits: Bit[] = [];
  let now: Bit | null = null;
  const bit = (color: Servo.WidgetColor | null): Bit => {
    if (!now) bits.push((now = { icon: null, color, parts: [] }));
    return now;
  };
  for (const it of row) {
    switch (it.kind) {
      case "text": {
        const color = it.color ?? null;
        spelled(it.text).replaceAll("\n", " ").split(/\s{2,}/u).forEach((text, n) => {
          if (n) now = null;
          if (!text || (!now && !text.trim())) return;
          const isFirst = !now;
          const into = bit(color);
          const mark = isFirst || !into.parts.length ? MARKS[text.trimStart()[0] ?? ""] : undefined;
          if (mark && !into.icon) into.icon = mark;
          const rest = mark ? text.trimStart().slice(1) : text;
          const said = into.parts.length ? rest : rest.trimStart();
          if (said) into.parts.push({ is: "text", text: said, color });
        });
        break;
      }
      case "bar":
        bit(it.color ?? null).parts.push({ is: "bar", full: Math.min(it.permille, 1000) / 1000, width: it.width, color: it.color ?? null });
        break;
      case "spinner":
        // Something that turns says that a session works.
        now = null;
        bit("amber").icon = "live";
        break;
      case "button":
        now = null;
        bits.push({ icon: null, color: null, parts: [{ is: "button", label: sentence(spelled(it.label)), does: it.does }] });
        break;
      default:
    }
  }
  const first = bits[0]?.parts[0];
  if (isLine && first?.is === "text") first.text = sentence(first.text);
  return bits.filter((it) => it.icon || it.parts.length);
}

/** The buttons at the end of a row, which stay in view when the rest is cut. */
export function apart(bits: Bit[]): { bits: Bit[]; buttons: Button[] } {
  const isButton = (it: Bit) => it.parts[0]?.is === "button";
  const from = bits.findLastIndex((it) => !isButton(it)) + 1;
  return { bits: bits.slice(0, from), buttons: bits.slice(from).map((it) => it.parts[0] as Button) };
}

/** What a row says, in words. */
export const saidOf = (row: Servo.WidgetPiece[]) =>
  bitsOf(row, true).map((it) => it.parts.map((part) => (part.is === "text" ? part.text : "")).join("")).filter(Boolean).join(", ");

/** The places of a line from the top of the window to its bottom, as the settings call them. */
export const PLACES: [Servo.WidgetPlace, string][] = [
  ["top", "Very top"], ["below_title", "Below the title"], ["above_field", "Above the message field"],
  ["below_field", "Below the message field"], ["bottom", "Very bottom"],
];

/** How high a line with `rows` is, with the room beside it. */
export const heightOf = (rows: number) => 42 + 22 * (rows - 1);

/** What a widget's page shows, or why it can't be read. */
export interface Shown {
  version: number;
  page: Servo.WidgetPage | null;
  problem: Problem | null;
}

/** What the owner's widgets show in one session. */
export class Widgets extends Store {
  all: Servo.ShownWidget[] = [];
  private pages = new Map<string, Shown>();
  private reading = new Set<string>();
  /** The row that is selected on each page. */
  private rows = new Map<string, string>();

  constructor(private readonly around: Asks & { puts(words: string): void; says(text: string): void; fails(problem: Problem): void }) {
    super();
  }

  shows(all: Servo.ShownWidget[]) {
    this.all = all;
    for (const name of this.pages.keys()) if (!this.pageOf(name)) this.pages.delete(name);
    this.changed();
  }

  /** The lines in `places`, from top to bottom, and those in one place in the order of the list. */
  linesIn(...places: Servo.WidgetPlace[]): Servo.ShownWidget[] {
    return places.flatMap((place) => this.all.filter((it) => it.line?.length && this.placeOf(it) === place));
  }
  /** A place that this app does not know is the usual one. */
  private placeOf = (it: Servo.ShownWidget) => (PLACES.some(([place]) => place === it.place) ? it.place : "above_field");
  get entries() {
    return this.all.filter((it) => it.entry?.length);
  }
  get tabs() {
    return this.all.filter((it) => it.page);
  }
  pageOf = (name: string) => this.all.find((it) => it.name === name)?.page ?? null;
  /** The widget whose page the slash command `name` opens. */
  openedBy = (name: string) => this.all.find((it) => it.page?.command === name)?.name ?? null;

  /** What is known of the page of `name`. An older one stands until the newer one is there. */
  shown = (name: string): Shown | null => this.pages.get(name) ?? null;
  /** Read the page of `name` when it is not the one that is known. */
  read(name: string) {
    const version = this.pageOf(name)?.version;
    if (version === undefined || this.reading.has(name) || this.pages.get(name)?.version === version) return;
    this.reading.add(name);
    this.around.ask("widget.page", { widget: name }).then(
      (page): Shown => ({ version, page, problem: null }),
      (error: unknown): Shown => ({ version, page: this.pages.get(name)?.page ?? null, problem: Problem.of(error) }),
    ).then((it) => {
      this.reading.delete(name);
      if (this.pageOf(name)) this.pages.set(name, it);
      this.changed();
    });
  }

  /** The row that is selected on the page of `name`, which is the first one until the owner picks. */
  rowOf(name: string): Servo.WidgetPageRow | null {
    const rows = this.pages.get(name)?.page?.rows ?? [];
    return rows.find((it) => it.id === this.rows.get(name)) ?? rows[0] ?? null;
  }
  pick(name: string, row: string) {
    this.rows.set(name, row);
    this.changed();
  }

  /** The question whose program the owner looks at. Servo asks another one with it, and this one stays until that is there. */
  held: Ask | null = null;
  private first: Ask | null = null;
  holds(ask: Ask) {
    this.first = ask;
    this.held = ask;
    this.changed();
    setTimeout(() => this.held === ask && this.lets(), 2000);
  }
  lets() {
    if (!this.held) return;
    this.held = null;
    this.changed();
  }
  /** What was asked before the program was shown with `ask`. */
  firstOf = (ask: Ask): Ask | null => (ask.bar && !ask.lines && this.first?.title === ask.title ? this.first : null);

  /** Do what a button of the widget `name` does. */
  press(name: string, does: Servo.WidgetPress) {
    if (does.kind === "fill") return this.around.puts(does.text);
    if (does.kind !== "press") return this.around.fails(new Problem("This button is newer than the app", "Update the app.", "warning"));
    this.around.ask("widget.press", { widget: name, id: does.id }).then((it) => {
      if (it.fill) this.around.puts(it.fill);
      if (it.text) this.around.says(sentence(spelled(it.text)));
    }, (error: unknown) => {
      const { message, hint, code } = Problem.of(error);
      this.around.fails(new Problem(message, hint, code === "gone" || code === "needs" ? code : "warning"));
    });
  }
}
