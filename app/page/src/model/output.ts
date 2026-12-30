import type * as Servo from "servo-protocol";
import { finderOf } from "./said";
import { output, spelled } from "./seen";
import { Problem } from "./server";
import { Store } from "./store";

/** How much is read before the owner asks for more. A page with all of a longer one gets slow. */
const ENOUGH = 20 * 1024 * 1024;
/** How many lines are one piece of the page, which is only laid out when it is near the view. */
const PIECE = 200;

/** All that a command printed, read from its file in parts. */
export class FullOutput extends Store {
  /** Lines, `PIECE` at a time. */
  pieces: string[] = [];
  lines = 0;
  /** How many bytes there are, once the first part is in. */
  bytes: number | null = null;
  problem: Problem | null = null;
  /** Where the rest starts. `null` once all is in. */
  next: number | null = 0;
  isReading = false;
  private isOver = false;
  private isRead = false;

  text = "";
  pattern: RegExp | null = null;
  /** How often the text is in each piece. */
  private counts: number[] = [];
  count = 0;
  /** Which one is shown, counted from the top. */
  place = 0;

  constructor(private readonly read: (offset: number) => Promise<Servo.OutputPart>) {
    super();
  }

  async go() {
    if (this.isReading || this.next === null) return;
    this.isReading = true;
    this.problem = null;
    this.changed();
    const until = this.next + ENOUGH;
    while (this.next !== null && this.next < until && !this.isOver) {
      try {
        const part = await this.read(this.next);
        this.bytes = part.bytes;
        this.next = part.next ?? null;
        this.add(part.text);
      } catch (error) {
        this.problem = Problem.of(error);
        break;
      }
      if (!this.isOver) this.changed();
    }
    this.isReading = false;
    if (!this.isOver) this.changed();
  }
  stop() {
    this.isOver = true;
  }

  /** All of it, for the clipboard. */
  get whole() {
    return this.pieces.join("\n");
  }

  private add(text: string) {
    const lines = spelled(output(text)).split("\n");
    // A part ends with a line, but for the last one and a line longer than a part.
    const ends = lines.at(-1) === "";
    if (ends) lines.pop();
    if (this.isRead && !this.endsLine && this.pieces.length) {
      this.pieces[this.pieces.length - 1] += lines.shift() ?? "";
      this.recount(this.pieces.length - 1);
    }
    this.endsLine = ends;
    this.isRead = true;
    this.lines += lines.length;
    for (let at = 0; at < lines.length; at += PIECE) {
      this.pieces.push(lines.slice(at, at + PIECE).join("\n"));
      this.recount(this.pieces.length - 1);
    }
    this.sum();
  }
  private endsLine = true;

  private recount(at: number) {
    this.counts[at] = this.pattern ? (this.pieces[at]!.match(this.pattern)?.length ?? 0) : 0;
  }
  private sum() {
    this.count = this.counts.reduce((all, it) => all + it, 0);
  }

  look(text: string, from: number) {
    this.text = text;
    this.pattern = finderOf(text);
    this.pieces.forEach((_, at) => this.recount(at));
    this.sum();
    // The first one from the piece in view on, or else from the top.
    const above = this.counts.slice(0, from).reduce((all, it) => all + it, 0);
    this.place = this.count ? (above < this.count ? above + 1 : 1) : 0;
    this.changed();
  }
  step(by: 1 | -1) {
    if (!this.count) return;
    this.place = ((this.place - 1 + by + this.count) % this.count) + 1;
    this.changed();
  }
  /** The piece with the one that is shown, and which one it is in there. */
  get now(): { piece: number; nth: number } | null {
    let left = this.place - 1;
    if (left < 0) return null;
    for (let piece = 0; piece < this.counts.length; piece += 1) {
      if (left < this.counts[piece]!) return { piece, nth: left };
      left -= this.counts[piece]!;
    }
    return null;
  }
  countOf(piece: number) {
    return this.counts[piece] ?? 0;
  }
}
