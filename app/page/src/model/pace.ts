/**
 * What keeps things in view long enough to read them, and lets text come evenly. Times are in
 * seconds, on a clock that the caller has.
 */

/** A step of the work that goes on, such as a thought or a command, and how long it has to last before it shows. */
export interface Step {
  order: number;
  lasts: number;
}

/**
 * The one step that shows while Servo works. It stays until another takes its place, also when it is over, so that the line is
 * never away and never shows anything for less than `time`.
 */
export class Steps {
  static readonly time = 1.2;
  /** A thought between two commands is often over at once, and then it would only take turns with them. */
  static readonly thought = 0.8;
  /** What a command is for comes at the end of it, and most are written in less. */
  static readonly writing = 1.2;
  shown: number | null = null;
  /** The newest that showed. */
  last = -1;
  /** When another can take its place, while one waits to. */
  due: number | null = null;
  private until = 0;
  private next: { order: number; from: number } | null = null;

  /** `step` is the newest there is, or null when there is something to read instead. `stays` is whether the one that shows still can. */
  see({ step, stays }: { step: Step | null; stays: boolean }, now: number) {
    this.due = null;
    if (!step || !stays) this.shown = null;
    if (!step || step.order === this.shown) {
      this.next = null;
      return;
    }
    if (this.next?.order !== step.order) this.next = { order: step.order, from: now };
    const at = this.shown === null ? now : Math.max(this.until, this.next.from + step.lasts);
    if (now < at) {
      this.due = at;
      return;
    }
    this.shown = step.order;
    this.last = Math.max(this.last, step.order);
    this.until = now + Steps.time;
    this.next = null;
  }
}

export interface Line {
  /** Where it starts in the thought. */
  start: number;
  text: string;
}

/** The line of the thought that goes on now: its newest that is whole, so that it does not grow while it is read. */
export class Thought {
  static readonly time = 2.4;
  /** As much of a line as a row holds. */
  static readonly most = 160;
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

  /** The newest line with words that is whole, or fills the row already. */
  static newest(thought: string): Line | null {
    let end = thought.length;
    let isWhole = false;
    for (;;) {
      const start = end === 0 ? 0 : thought.lastIndexOf("\n", end - 1) + 1;
      const words = thought.slice(start, end).slice(0, 2 * Thought.most).replaceAll("**", "").trimStart();
      if (words.trim() && (isWhole || words.length >= Thought.most)) return { start, text: words.slice(0, Thought.most).trimEnd() };
      if (start === 0) return null;
      end = start - 1;
      isWhole = true;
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
