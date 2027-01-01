import type * as Servo from "servo-protocol";
import type { Manage } from "./manage";
import { Problem, type Server } from "./server";
import { Store } from "./store";

const keyOf = (it: Servo.OwnMemory) => `${it.cwd ?? ""}\n${it.name}`;

/** What Servo remembers, in the open projects and everywhere. */
export class Memories extends Store {
  all: Servo.OwnMemories | null = null;
  problem: Problem | null = null;
  search = "";
  /** The one that the owner changes the words of. */
  editing: Servo.OwnMemory | null = null;
  private reading = 0;
  private leaving = new Set<string>();

  constructor(private readonly server: Server, private readonly roots: () => string[], private readonly manage: () => Manage) {
    super();
  }

  private fits = ({ about, details }: Servo.OwnMemory) => `${about} ${details ?? ""}`.toLowerCase().includes(this.search.trim().toLowerCase());

  get waiting(): Servo.WaitingMemory[] {
    return (this.all?.waiting ?? []).filter((it) => !this.leaving.has(`waits ${keyOf(it.memory)}`) && this.fits(it.memory));
  }
  get count(): number {
    return this.all?.waiting.length ?? 0;
  }
  /** Those of each project, and then those for every project. */
  get shelves(): { cwd: string | null; all: Servo.OwnMemory[] }[] {
    const all = (this.all?.memories ?? []).filter((it) => !this.leaving.has(keyOf(it)) && this.fits(it));
    return [...this.roots(), null].map((cwd) => ({ cwd, all: all.filter((it) => (it.cwd ?? null) === cwd) })).filter((it) => it.all.length);
  }

  finds(text: string) {
    this.search = text;
    this.changed();
  }
  edits(it: Servo.OwnMemory | null) {
    this.editing = it;
    this.changed();
  }

  async read() {
    const mine = (this.reading += 1);
    try {
      const all = await this.server.ask("memories.list", { cwds: this.roots() });
      if (mine !== this.reading) return;
      this.all = all;
      this.problem = null;
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.reading || problem.code === "gone") return;
      this.problem = problem;
    }
    this.changed();
  }

  private ask = (it: Pick<Servo.OwnMemory, "cwd" | "name">, to: Servo.MemoryTo, more: Partial<Servo.ChangeMemory> = {}) =>
    this.server.ask("memories.change", { name: it.name, ...(it.cwd ? { cwd: it.cwd } : { everywhere: true }), to, ...more });

  /** Do it, say so, and read them again. What `hides` names is gone from the page at once. */
  private async does(says: string | null, call: () => Promise<unknown>, back: Servo.MemoryTo["do"] | null, it: Pick<Servo.OwnMemory, "cwd" | "name">, hides?: string): Promise<boolean> {
    if (hides) {
      this.leaving.add(hides);
      this.changed();
    }
    let isDone = true;
    try {
      await call();
      if (says) this.manage().tell(says, back ? { name: "Undo", does: () => void this.takesBack(it, back) } : undefined);
    } catch (error) {
      isDone = false;
      this.manage().fails(error);
    }
    await this.read();
    if (hides) this.leaving.delete(hides);
    this.changed();
    return isDone;
  }
  private async takesBack(it: Pick<Servo.OwnMemory, "cwd" | "name">, to: Servo.MemoryTo["do"]) {
    if (await this.does(null, () => this.ask(it, { do: to } as Servo.MemoryTo), null, it)) this.manage().hush();
  }

  settle({ memory }: Servo.WaitingMemory, isYes: boolean) {
    const { seen } = memory;
    return this.does(isYes ? "Saved the memory" : "Declined the memory", () => this.ask(memory, { do: isYes ? "approve" : "decline" }, { seen }), "ask", memory, `waits ${keyOf(memory)}`);
  }
  save(it: Servo.OwnMemory, about: string, details: string) {
    return this.does("Changed the memory", () => this.ask(it, { do: "edit", about, details }, { seen: it.seen }), "undo", it);
  }
  remove(it: Servo.OwnMemory) {
    return this.does("Removed the memory", () => this.ask(it, { do: "remove" }, { seen: it.seen }), "undo", it, keyOf(it));
  }
  mark(it: Servo.OwnMemory) {
    return this.does(null, () => this.ask(it, { do: "mark", important: !it.important }, { seen: it.seen }), null, it);
  }
  /** From its project to every project, or from there to the project at `root`. */
  move(it: Servo.OwnMemory, root: string | null) {
    return this.does("Moved the memory", () => this.ask(it, { do: "move" }, { seen: it.seen, ...(it.cwd ? {} : { cwd: root, everywhere: true }) }), null, it, keyOf(it));
  }
  /** Bring back what reflection changed. */
  async undo(it: Servo.LearnedMemory) {
    return this.does("Took the memory back", () => this.ask(it, { do: "undo", learned: true }), null, it);
  }
}
