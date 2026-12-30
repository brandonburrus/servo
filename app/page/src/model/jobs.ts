import type * as Servo from "servo-protocol";
import { Problem } from "./server";
import { Store } from "./store";
import type { Asks } from "./undo";

/** How often the output of a job that runs is read while it is shown. */
const EVERY = 1000;

/** The background jobs of a session: the commands that go on beside its turns. */
export class Jobs extends Store {
  list: Servo.JobInfo[] = [];
  /** The job whose output is shown. */
  open: string | null = null;
  log: Servo.JobLog | null = null;
  problem: Problem | null = null;
  /** Those that were told to stop and have not ended. */
  stopping: ReadonlySet<string> = new Set();

  private running: string[] = [];
  private reading = 0;
  private isWatched = false;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(private readonly asks: Asks) {
    super();
  }

  /** How many run. The state of the session knows it before the list does. */
  get count() {
    return this.running.length;
  }
  get isEmpty() {
    return !this.running.length && !this.list.length;
  }

  /** The session says which ones run now. */
  run(ids: string[]) {
    const isSame = ids.length === this.running.length && ids.every((it) => this.running.includes(it));
    if (isSame && this.wasAsked) return;
    this.wasAsked = true;
    this.running = ids;
    this.changed();
    void this.read();
  }
  /** Those that ended are in the list alone, so it is read once also when none runs. */
  private wasAsked = false;

  /** The session is not open any more, and its jobs are known again once it is. */
  drop() {
    this.reading += 1;
    this.wasAsked = false;
    this.running = [];
    this.list = [];
    this.stopping = new Set();
    this.problem = null;
    this.show(null);
  }

  async read() {
    const mine = (this.reading += 1);
    try {
      const { jobs } = await this.asks.ask("jobs.list", {});
      if (mine !== this.reading) return;
      this.list = jobs;
      this.problem = null;
      if (this.open && !jobs.some((it) => it.id === this.open)) this.show(null);
    } catch (error) {
      if (mine !== this.reading) return;
      const problem = Problem.of(error);
      // An older host has no such call, and a session can go without jobs. Then none run either.
      if (problem.code !== "gone" && this.running.length) this.problem = problem;
    }
    this.changed();
  }

  /** The list is in view. */
  watch() {
    this.isWatched = true;
    void this.read();
    void this.follow();
    return () => {
      this.isWatched = false;
      this.rest();
    };
  }

  /** Show what a job printed, or nothing. */
  show(id: string | null) {
    this.open = id;
    this.log = null;
    this.rest();
    this.changed();
    void this.follow();
  }

  private rest() {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }

  private async follow() {
    const { open: id } = this;
    this.rest();
    if (!id || !this.isWatched) return;
    const isEnded = !this.running.includes(id);
    try {
      const log = await this.asks.ask("jobs.log", { id });
      if (this.open !== id) return;
      const isSame = JSON.stringify(log) === JSON.stringify(this.log);
      this.log = log;
      if (!isSame) this.changed();
    } catch (error) {
      if (this.open !== id) return;
      this.log = { text: Problem.of(error).message };
      return this.changed();
    }
    // Once more after its end, for what it printed last.
    if (!isEnded && this.isWatched && !this.timer) this.timer = setTimeout(() => void this.follow(), EVERY);
  }

  async stop(id: string) {
    if (this.stopping.has(id)) return;
    this.stopping = new Set([...this.stopping, id]);
    this.changed();
    const problem = await this.asks.ask("jobs.stop", { id }).then(() => null, (error: unknown) => Problem.of(error));
    this.stopping = new Set([...this.stopping].filter((it) => it !== id));
    await this.read();
    if (!problem || problem.code === "gone") return;
    this.problem = problem;
    this.changed();
  }
}
