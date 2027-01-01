import type * as Servo from "servo-protocol";
import type { Edited } from "./command-edits";
import * as Pace from "./pace";
import {
  type Detail, type Held, type Row, idOf, opens, orderOf, rowsOf, stepOf, waits,
} from "./rows";
import { Store } from "./store";

/** The blocks of a conversation that are loaded, and the rows that show them. */
export class Transcript extends Store {
  rows: Row[] = [];
  /** Whether there are blocks before the first one. */
  hasOlder = false;
  now = () => performance.now() / 1000;

  private blocks: Held[] = [];
  private asking = new Set<number>();
  /** What waits for the owner before the first loaded block. */
  private before = new Map<number, Servo.Block>();
  private open = new Set<string>();
  /** The block that stands open while something in it is shown, such as what was found. */
  private peeked: number | null = null;
  private revision = 0;
  /** What commands changed in files, by their calls. */
  private edits = new Map<string, Edited>();
  /** Which block each call belongs to. A provider may use an id again, and then nobody can tell whose files they are. */
  private callers = new Map<string, number>();
  private shared = new Set<string>();
  private hasNewShared = false;
  private steps = new Pace.Steps();
  private thought: Pace.Thought | null = null;
  private text: Pace.Text | null = null;
  private waiter: { due: number; timer: ReturnType<typeof setTimeout> } | null = null;
  private _detail: Detail = { commands: "command", folds: true };

  /** Without `isPaced`, everything is shown as it comes. */
  constructor(private readonly isPaced = true) {
    super();
  }

  get detail() {
    return this._detail;
  }
  set detail(detail: Detail) {
    if (detail.commands === this._detail.commands && detail.folds === this._detail.folds) return;
    this._detail = detail;
    this.lay();
  }

  /** The loaded blocks, the oldest first. */
  get loaded(): readonly Held[] {
    return this.blocks;
  }

  get isEmpty() {
    return this.blocks.length === 0;
  }
  get newest(): number | null {
    return this.blocks.at(-1)?.order ?? null;
  }
  get oldest(): Servo.BlockId | null {
    return this.blocks[0]?.block.id ?? null;
  }
  /** The blocks that wait for the owner, the oldest first. */
  get waiting(): Servo.Block[] {
    return [...this.before.keys(), ...this.asking].sort((a, b) => a - b).flatMap((order) => {
      const at = this.placeOf(order);
      return at === null ? (this.before.get(order) ?? []) : [this.blocks[at]!.block];
    });
  }

  /** What `found` makes of the newest block it makes anything of. */
  lastBlock<Found>(found: (block: Servo.Block, order: number) => Found | undefined) {
    for (let at = this.blocks.length - 1; at >= 0; at -= 1) {
      const it = found(this.blocks[at]!.block, this.blocks[at]!.order);
      if (it !== undefined) return it;
    }
    return undefined;
  }

  /**
   * Show `page` in place of all there is. What was opened stays open, and so do the older pages that it goes on from.
   * `waiting` is what waits for the owner before it.
   */
  show(page: Servo.Block[], older: boolean, waiting: Servo.Block[] = []) {
    this.asking.clear();
    this.steps = new Pace.Steps();
    this.thought = null;
    this.text = null;
    const blocks = page.map((it) => this.held(it)).sort((a, b) => a.order - b.order);
    const first = blocks[0]?.order;
    const goesOn = older && first !== undefined && this.placeOf(first) !== null;
    const before = goesOn ? this.blocks.filter((it) => it.order < first) : [];
    this.blocks = [...before, ...blocks];
    this.before = new Map(waiting.filter((it) => waits(it) && this.placeOf(it.order) === null).map((it) => [it.order, it]));
    if (!before.length) this.hasOlder = older;
    this.lay();
  }

  /** Put `page` before all there is. */
  putOlder(page: Servo.Block[], hasMore: boolean) {
    this.hasOlder = hasMore;
    const first = this.blocks[0]?.order ?? Infinity;
    const more = page.map((it) => this.held(it)).filter((it) => it.order < first);
    this.blocks = [...more.sort((a, b) => a.order - b.order), ...this.blocks];
    this.lay();
  }

  put(block: Servo.Block) {
    const order = block.order;
    const at = this.placeOf(order);
    if (this.text?.order === order) this.text = null;
    if (at !== null) {
      const { line, isFresh } = this.blocks[at]!;
      // The line of a thought stays as long as its row does.
      this.blocks[at] = { line, ...this.held(block), isFresh: isFresh ?? false };
    } else {
      // It comes with its page when the owner gets there.
      const first = this.blocks[0];
      if (this.hasOlder && first && order < first.order) {
        if (waits(block)) this.before.set(order, block);
        else this.before.delete(order);
        return;
      }
      this.blocks.splice(this.firstPlace(order), 0, { ...this.held(block), isFresh: order > (this.newest ?? 0) });
    }
    this.lay();
    this.wait();
  }

  /** What commands changed in files, which is told after them. */
  learns(sets: Edited[]) {
    for (const it of sets) if (it.view.kind === "command") this.edits.set(it.view.call, it);
    this.tellsEdits();
    this.lay();
  }
  private tellsEdits() {
    for (const held of this.blocks) {
      const edited = this.editedBy(held.block);
      if (edited === held.edited) continue;
      held.edited = edited;
      held.revision = this.revision += 1;
    }
  }
  private editedBy = (it: Servo.Block) => (it.kind === "command" && it.call_id && !this.shared.has(it.call_id) ? this.edits.get(it.call_id) : undefined);

  grow(text: Servo.ViewText) {
    const order = orderOf(text.id);
    const at = order === null ? null : this.placeOf(order);
    if (order === null || at === null) return;
    const held = this.blocks[at]!;
    held.block = grown(held.block, text);
    const { block } = held;
    if (block.kind === "thought" && block.state === "live") {
      const changed = this.think(held, block.markdown);
      // Only its line shows.
      if (!changed && !this.open.has(idOf(order, false))) return this.wait();
    } else if (
      this.isPaced && block.kind === "reply" && block.state === "live" && text.part === "markdown"
    ) {
      if (this.text?.order !== order) this.text = new Pace.Text(order);
      this.text.come(text.add.length, this.now());
      const isMore = this.text.pass(this.now());
      held.behind = this.text.behind;
      if (!isMore) return this.wait();
    }
    held.revision = this.revision += 1;
    this.lay();
    this.wait();
  }

  remove(id: Servo.BlockId) {
    const order = orderOf(id);
    const at = order === null ? null : this.placeOf(order);
    if (order === null || at === null) return;
    if (this.text?.order === order) this.text = null;
    if (this.thought?.order === order) this.thought = null;
    this.blocks.splice(at, 1);
    this.asking.delete(order);
    this.lay();
  }

  /** Have the block `order` open until another one is, whatever it is folded into. */
  peek(order: number | null) {
    if (order === this.peeked) return;
    this.peeked = order;
    this.lay();
  }
  isPeeked = (order: number) => order === this.peeked;
  /** What stands open that way stays so, as if the owner had opened it. */
  keepPeek() {
    this.open = this.opened;
    this.peeked = null;
  }
  private get opened(): Set<string> {
    const at = this.peeked === null ? null : this.placeOf(this.peeked);
    if (at === null) return this.open;
    const { block, order } = this.blocks[at]!;
    const next = new Set(this.open).add(idOf(order, true));
    // With the output of every command open, what the owner closed is noted instead.
    const isInverse = (block.kind === "command" || block.kind === "shell") && this._detail.commands === "output";
    if (isInverse) next.delete(idOf(order, false));
    else if (opens(block)) next.add(idOf(order, false));
    return next;
  }

  /** Open the row, or close it. */
  toggle(id: string) {
    this.keepPeek();
    const at = this.rows.findIndex((it) => it.id === id);
    const row = this.rows[at];
    if (!row) return;
    if (row.kind === "block") {
      if (!opens(row.block)) return;
      if (!this.open.delete(id)) this.open.add(id);
    } else if (!row.fold.isOpen) {
      this.open.add(id);
    } else {
      // Any of its blocks may be the one that holds it open.
      this.open.delete(id);
      for (const inside of this.rows.slice(at + 1)) {
        if (inside.kind !== "block" || !inside.isInside) break;
        this.open.delete(idOf(inside.order, true));
      }
    }
    this.lay();
  }

  /** Nothing goes on any longer, so what is over goes to the other work. */
  rests() {
    if (this.steps.shown === null) return;
    for (const held of this.blocks) held.isFresh = false;
    this.steps = new Pace.Steps();
    this.lay();
    this.wait();
  }

  /** Go on with what was held long enough. */
  pass() {
    const now = this.now();
    let changed = this.steps.due !== null && now >= this.steps.due;
    if (this.thought?.pass(now)) {
      const at = this.placeOf(this.thought.order);
      if (at !== null) {
        this.blocks[at]!.line = this.thought.line?.text;
        this.blocks[at]!.revision = this.revision += 1;
        changed = true;
      }
    }
    if (this.text?.pass(now)) {
      const at = this.placeOf(this.text.order);
      if (at !== null) {
        this.blocks[at]!.behind = this.text.behind;
        this.blocks[at]!.revision = this.revision += 1;
        changed = true;
      }
    }
    if (changed) this.lay();
    this.wait();
  }

  /** When something is held no longer. */
  get due(): number | null {
    const all = [this.steps.due, this.thought?.due, this.text?.due].filter((it) => it != null);
    return all.length ? Math.min(...all) : null;
  }

  private wait() {
    const due = this.due;
    if (due !== null && this.waiter?.due === due) return;
    if (this.waiter) clearTimeout(this.waiter.timer);
    this.waiter = null;
    if (due === null) return;
    const timer = setTimeout(() => {
      this.waiter = null;
      this.pass();
    }, Math.max(due - this.now(), 0) * 1000);
    this.waiter = { due, timer };
  }

  private think(held: Held, markdown: string): boolean {
    if (this.thought?.order !== held.order) this.thought = new Pace.Thought(held.order);
    const line = Pace.Thought.newest(markdown);
    if (!this.thought.come(line, this.isPaced ? this.now() : Infinity)) return false;
    held.line = this.thought.line?.text;
    return true;
  }

  private held(block: Servo.Block): Held {
    this.before.delete(block.order);
    if (waits(block)) this.asking.add(block.order);
    else this.asking.delete(block.order);
    if (block.kind === "command" && block.call_id) {
      const caller = this.callers.get(block.call_id);
      if (caller === undefined) this.callers.set(block.call_id, block.order);
      else if (caller !== block.order && !this.shared.has(block.call_id)) {
        this.shared.add(block.call_id);
        this.hasNewShared = true;
      }
    }
    const held: Held = { block, order: block.order, revision: (this.revision += 1), behind: 0, edited: this.editedBy(block) };
    if (block.state === "live" && block.kind === "thought") {
      this.think(held, block.markdown);
      if (this.thought?.line) held.line = this.thought.line.text;
    } else if (this.thought?.order === block.order) {
      this.thought = null;
    }
    return held;
  }

  private lay() {
    if (this.hasNewShared) {
      this.hasNewShared = false;
      this.tellsEdits();
    }
    // Where nothing folds, each step has a line of its own.
    const steps = this.isPaced && this._detail.folds ? this.steps : null;
    steps?.see(stepOf(this.blocks, steps), this.now());
    const before = new Map(this.rows.map((it) => [it.id, it]));
    // A row that says the same stays the same object, so that it is not drawn again.
    this.rows = rowsOf(this.blocks, this.opened, steps, this._detail).map((row) => {
      const old = before.get(row.id);
      return old?.revision === row.revision && old.kind === row.kind && old.isNow === row.isNow ? old : row;
    });
    this.changed();
  }

  private firstPlace(order: number): number {
    let low = 0;
    let high = this.blocks.length;
    // Nearly every change is at the end.
    if (high > 0 && this.blocks[high - 1]!.order < order) return high;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (this.blocks[middle]!.order < order) low = middle + 1;
      else high = middle;
    }
    return low;
  }

  private placeOf(order: number): number | null {
    const at = this.firstPlace(order);
    return this.blocks[at]?.order === order ? at : null;
  }
}

/** `block` with more text at the end of one of its parts. */
function grown(block: Servo.Block, text: Servo.ViewText): Servo.Block {
  if (text.part === "markdown" && "markdown" in block)
    return { ...block, markdown: block.markdown + text.add } as Servo.Block;
  if (block.kind !== "command" && block.kind !== "shell") return block;
  if (text.part === "command") return { ...block, command: block.command + text.add };
  if (text.part !== "output" || !block.output) return block;
  return { ...block, output: { ...block.output, end: block.output.end + text.add } };
}
