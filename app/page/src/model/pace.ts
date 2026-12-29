/**
 * What keeps things in view long enough to read them, and lets text come evenly. Times are in
 * seconds, on a clock that the caller has.
 */

/** Quick commands take turns, so each that shows can be read before it goes into its fold. */
export class Commands {
  static readonly time = 0.9;
  shown: number | null = null;
  until = 0;
  waiting = new Set<number>();

  get due() {
    return this.shown === null ? null : this.until;
  }

  come(order: number, now: number) {
    if (this.shown === null || now >= this.until) {
      this.shown = order;
      this.until = now + Commands.time;
      this.waiting.clear();
    } else {
      this.waiting.add(order);
    }
  }

  /** Go on to the newest. Returns whether anything changed. */
  pass(now: number): boolean {
    if (this.shown === null || now < this.until) return false;
    this.shown = this.waiting.size ? Math.max(...this.waiting) : null;
    this.waiting.clear();
    this.until = now + Commands.time;
    return true;
  }

  /** Something came that is read instead. */
  end(): boolean {
    const had = this.shown !== null;
    this.shown = null;
    this.until = 0;
    this.waiting.clear();
    return had;
  }
}

export interface Line {
  /** Where it starts in the thought. */
  start: number;
  text: string;
}

/** The line of the thought that goes on now, which is its newest. */
export class Thought {
  static readonly time = 1.0;
  line: Line | null = null;
  private until = 0;
  private next: Line | null = null;
  constructor(readonly order: number) {}

  get due() {
    return this.next === null ? null : this.until;
  }

  /** Returns whether another text shows. */
  come(line: Line | null, now: number): boolean {
    if (!line || (line.start === this.line?.start && line.text === this.line.text)) return false;
    if (line.start !== this.line?.start) {
      if (now < this.until) {
        this.next = line;
        return false;
      }
      this.until = now + Thought.time;
    }
    this.next = null;
    this.line = line;
    return true;
  }

  pass(now: number): boolean {
    return this.next !== null && now >= this.until && this.come(this.next, now);
  }

  /** The newest line with words, and only so much of it as a row holds. */
  static newest(thought: string): Line | null {
    let end = thought.length;
    for (;;) {
      const start = end === 0 ? 0 : thought.lastIndexOf("\n", end - 1) + 1;
      const words = thought.slice(start, end).slice(0, 300).replaceAll("**", "").trimStart();
      if (words) return { start, text: words };
      if (start === 0) return null;
      end = start - 1;
    }
  }
}

/** The text of a reply comes in bursts and shows evenly, a little behind. */
export class Text {
  static readonly step = 0.033;
  /** Nothing waits longer than this. */
  static readonly latest = 0.132;
  private arrived = 0;
  private shown = 0;
  private arrivals: { at: number; total: number }[] = [];
  private last = -Infinity;
  constructor(readonly order: number) {}

  /** How many characters are not shown yet. */
  get behind() {
    return this.arrived - this.shown;
  }
  get due() {
    return this.behind === 0 ? null : this.last + Text.step;
  }

  come(count: number, now: number) {
    this.arrived += count;
    this.arrivals.push({ at: now, total: this.arrived });
  }

  /** Returns whether more shows. */
  pass(now: number): boolean {
    if (this.behind <= 0 || now < this.last + Text.step - 0.001) return false;
    const late = this.arrivals.findLast((it) => it.at <= now - Text.latest)?.total ?? 0;
    this.shown += Math.max(Math.floor((this.behind + 4) / 5), late - this.shown);
    this.arrivals = this.arrivals.filter((it) => it.total > this.shown);
    this.last = now;
    return true;
  }
}
