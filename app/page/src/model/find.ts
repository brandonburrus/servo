import type * as Servo from "servo-protocol";
import { lastOf, orderOf } from "./rows";
import { finderOf, saidIn, termOf } from "./said";
import { Store } from "./store";
import type { Transcript } from "./transcript";

/** One place where the text is: the block, and which of the places in it. */
export interface Found {
  order: number;
  nth: number;
}
interface Said {
  block: Servo.Block;
  text: string;
  count: number;
}

/** How long it works at a time, in milliseconds, so that typing never waits. */
const SLICE = 8;

/**
 * Finds text in the whole conversation. It begins with the blocks that are loaded, the newest first, and
 * then reads the older pages on its own, so that what is in view stays as it is.
 */
export class Find extends Store {
  isOpen = false;
  /** Changes when the field should get the keyboard. */
  calls = 0;
  text = "";
  /** The place that is shown. */
  now: Found | null = null;
  count = 0;
  /** Which one is shown, counted from the newest. */
  place = 0;
  /** Whether there is more to look through. */
  isReading = false;
  /** Older blocks could not be read, so there may be more. */
  isCut = false;
  pattern: RegExp | null = null;

  private said = new Map<number, Said>();
  private todo: Servo.Block[] = [];
  /** The block that the next page ends before. `null` once all are in. */
  private before: Servo.BlockId | null = null;
  /** Whether it is known what is older than the loaded blocks. A conversation can be searched before it has any. */
  private hasBegun = false;
  private timer: ReturnType<typeof setTimeout> | null = null;
  /** The newest block that the owner saw when they began. */
  private from = Infinity;
  private leave: (() => void) | null = null;

  constructor(
    private readonly transcript: Transcript,
    private readonly read: (before: Servo.BlockId) => Promise<Servo.BlockPage>,
  ) {
    super();
  }

  /** Open it, or give it the keyboard again. `from` is the newest block in view, and `text` is what was selected. */
  open(from: number, text = "") {
    this.calls += 1;
    this.from = from;
    if (!this.isOpen) {
      this.isOpen = true;
      this.hasBegun = false;
      this.before = null;
      this.leave = this.transcript.subscribe(() => this.sync());
      this.sync();
    }
    if (text) this.look(text);
    else this.changed();
  }

  /** Open it where the search of all sessions found `typed`, in the event `seq` or a block that began before it. */
  openAt(seq: number, typed: string) {
    this.now = null;
    this.open(lastOf(seq), termOf(typed));
  }

  /** What it stands at stays open. */
  close() {
    if (!this.isOpen) return;
    this.isOpen = false;
    this.leave?.();
    this.leave = null;
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    this.said.clear();
    this.todo = [];
    this.now = null;
    this.count = this.place = 0;
    this.isCut = false;
    this.transcript.keepPeek();
    this.changed();
  }

  look(text: string) {
    this.text = text;
    const next = finderOf(text);
    if (next?.source === this.pattern?.source && this.said.size) return this.changed();
    this.pattern = next;
    for (const it of this.said.values()) it.count = this.countIn(it.text);
    this.tell();
  }

  /** Go to the next one: an older one, or with -1 a newer one. */
  go(by: 1 | -1) {
    if (!this.count) return;
    this.now = this.at((this.place - 1 + by + this.count) % this.count);
    this.tell();
  }

  countOf(order: number): number {
    return this.said.get(order)?.count ?? 0;
  }

  private countIn(text: string): number {
    return this.pattern ? (text.match(this.pattern)?.length ?? 0) : 0;
  }

  /** The blocks with anything found in them, the newest first. */
  private get hits(): [order: number, count: number][] {
    const all: [number, number][] = [];
    for (const [order, it] of this.said) if (it.count) all.push([order, it.count]);
    return all.sort((a, b) => b[0] - a[0]);
  }
  private at(place: number): Found | null {
    let left = place;
    for (const [order, count] of this.hits) {
      if (left < count) return { order, nth: count - 1 - left };
      left -= count;
    }
    return null;
  }

  private tell() {
    const { hits } = this;
    this.count = hits.reduce((all, [, count]) => all + count, 0);
    // What is shown stays, also when more is typed.
    const { now } = this;
    const stays = now && this.countOf(now.order) > 0;
    if (stays) this.now = { order: now.order, nth: Math.min(now.nth, this.countOf(now.order) - 1) };
    else {
      const from = now?.order ?? this.from;
      const older = hits.find(([order]) => order <= from);
      // There may be one in what is still being read.
      const next = older ?? (this.isReading ? undefined : hits.at(-1));
      this.now = next ? { order: next[0], nth: next[1] - 1 } : null;
      if (!next && now) this.from = Math.max(this.from, now.order);
    }
    this.place = 0;
    if (this.now) {
      for (const [order, count] of hits) {
        if (order > this.now.order) this.place += count;
        else if (order === this.now.order) this.place += count - this.now.nth;
      }
    }
    this.changed();
  }

  /** Take in what changed in the loaded blocks. */
  private sync() {
    const { loaded } = this.transcript;
    if (!this.hasBegun && loaded.length) {
      this.hasBegun = true;
      this.before = this.transcript.hasOlder ? this.transcript.oldest : null;
    }
    const first = loaded[0]?.order ?? Infinity;
    const known = new Set(loaded.map((it) => it.order));
    for (const order of this.said.keys()) if (order >= first && !known.has(order)) this.said.delete(order);
    const waits = new Map(this.todo.map((it) => [it.order, it]));
    let isNew = false;
    for (let n = loaded.length - 1; n >= 0; n -= 1) {
      const { block, order } = loaded[n]!;
      if (this.said.get(order)?.block === block || waits.get(order) === block) continue;
      waits.set(order, block);
      isNew = true;
    }
    if (!isNew) return;
    this.todo = [...waits.values()].sort((a, b) => a.order - b.order);
    this.wake();
  }

  private wake() {
    this.isReading = true;
    this.timer ??= setTimeout(() => {
      this.timer = null;
      this.work();
    });
  }

  private work() {
    const until = performance.now() + SLICE;
    while (this.todo.length && performance.now() < until) {
      const block = this.todo.pop()!;
      const text = saidIn(block);
      this.said.set(block.order, { block, text, count: this.countIn(text) });
    }
    if (this.todo.length) this.wake();
    else if (this.before) this.more(this.before);
    else this.isReading = false;
    this.tell();
  }

  private more(before: Servo.BlockId) {
    this.before = null;
    const { leave } = this;
    const isOver = () => !this.isOpen || this.leave !== leave;
    this.read(before).then((page) => {
      if (isOver()) return;
      // Those that the conversation loaded meanwhile are newer.
      const first = this.transcript.loaded[0]?.order ?? Infinity;
      this.todo.unshift(...page.blocks.filter((it) => it.order < first && !this.said.has(it.order)).sort((a, b) => a.order - b.order));
      const oldest = page.blocks.reduce<Servo.Block | null>((one, it) => (one && one.order < it.order ? one : it), null);
      this.before = page.older && oldest && oldest.order < (orderOf(before) ?? Infinity) ? oldest.id : null;
      this.wake();
    }, () => {
      if (isOver()) return;
      this.isReading = false;
      this.isCut = true;
      this.tell();
    });
  }
}
