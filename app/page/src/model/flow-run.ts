import type * as Servo from "servo-protocol";
import { cost } from "./words";
import { flowTitle } from "./flows";
import { Problem } from "./server";
import { Store } from "./store";
import type { Asks } from "./undo";

/** So often a run that works is read again while it is looked at, in milliseconds. */
const AGAIN = 1200;
const LIVE = ["preparing", "running", "blocked"];

/** Whether steps of it run or wait for the owner. */
export const isLive = (run: Servo.WorkflowRun | null | undefined) => !!run && LIVE.includes(run.state);
/** Whether it can go on from where it is. */
export const canResume = (run: Servo.WorkflowRun) => run.state === "interrupted" || run.state === "limited";
export const micros = (sum: number) => cost(sum * 1e6);
/** A limit is mostly a round sum. */
export const tokens = (count: number) => `${count.toLocaleString("en-US")} tokens`;
export const limitOf = (sum: number) => micros(sum).replace(/\.00$/, "");

/** How a part of a run stands, for its sign and its color. */
export type Sign = "live" | "ok" | "bad" | "need" | "wait" | "off";
export function signOf(it: Servo.RunStep): Sign {
  switch (it.state) {
    case "running": return it.kind === "ask" ? "need" : it.needs_repair ? "bad" : "live";
    case "finished": return "ok";
    case "failed": return "bad";
    case "interrupted": case "skipped": case "left_out": return "off";
    default: return "wait";
  }
}

/** The steps that are not in a group, with what stands below each. */
export interface Top { step: Servo.RunStep; at: number; inside: Servo.RunStep[]; sign: Sign }
export function topsOf(steps: Servo.RunStep[]): Top[] {
  const tops: Top[] = [];
  steps.forEach((step, at) => {
    if (step.depth === 0) tops.push({ step, at, inside: [], sign: signOf(step) });
    else tops.at(-1)?.inside.push(step);
  });
  for (const top of tops) {
    if (top.inside.some((it) => it.needs_repair || (it.state === "failed" && top.sign === "live"))) top.sign = "bad";
    else if (top.sign === "live" && top.inside.some((it) => signOf(it) === "need")) top.sign = "need";
  }
  return tops;
}

/** Where a run is, in a few words. */
export function stateOf(run: Servo.WorkflowRun): string {
  const own = run.steps.filter((it) => it.id != null && it.kind !== "group" && it.kind !== "together" && it.kind !== "workflow");
  const failed = own.filter((it) => it.needs_repair).length;
  const working = own.filter((it) => signOf(it) === "live").length;
  switch (run.state) {
    case "preparing": return "Getting ready";
    case "finished": return "Finished";
    case "failed": return "Failed";
    case "stopped": return "Stopped";
    case "interrupted": return "Interrupted";
    case "limited": return "Reached its limit";
    default:
  }
  if (own.some((it) => signOf(it) === "need")) return "Waits for you";
  if (failed) return `${failed} ${failed === 1 ? "step" : "steps"} failed${working ? `, ${working} at work` : ""}`;
  return "Working";
}

/** How far a step is that says `Convert 3 of 6`, beside the name of its workflow. */
export const farOf = (step: string) => /\d+ of \d+$/u.exec(step)?.[0] ?? step;

/** The one that is worth a look first: what needs the owner, what works, or what came last. */
export function firstOf(steps: Servo.RunStep[]): Servo.RunStep | null {
  const own = steps.filter((it) => it.id != null);
  const by = (sign: Sign) => own.findLast((it) => signOf(it) === sign && it.kind !== "group" && it.kind !== "together" && it.kind !== "workflow");
  return own.find((it) => it.needs_repair) ?? by("need") ?? by("live") ?? by("bad") ?? own.findLast((it) => it.state !== "left_out" && it.state !== "skipped") ?? own.at(-1) ?? null;
}

/** The newest run of a workflow in a session. */
export class FlowRun extends Store {
  run: Servo.WorkflowRun | null = null;
  problem: Problem | null = null;
  /** Why the last thing that was asked of it was not done. It stays while the run is read again. */
  refusal: Problem | null = null;
  /** What is being done to it: a step that is repaired, or the run itself. */
  busy: string | null = null;
  /** The step that the owner looks at. Until they chose one it goes with the run. */
  private chosen: string | null = null;
  private isClosed = false;
  private details = new Map<string, Servo.WorkflowStepDetail>();
  private views = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private reading = 0;

  constructor(private readonly asks: Asks, private readonly tell: (text: string) => void) {
    super();
  }

  /** Whether a run is known to go on, or to have been. */
  get isKnown() {
    return !!this.run;
  }
  get step(): Servo.RunStep | null {
    if (this.isClosed) return null;
    const { steps = [] } = this.run ?? {};
    return steps.find((it) => it.id != null && it.id === this.chosen) ?? firstOf(steps);
  }
  detail = (id: string) => this.details.get(id) ?? null;

  /** It is looked at. While it is, it is read again and again. */
  view(): () => void {
    this.views += 1;
    void this.goesOn();
    return () => {
      this.views -= 1;
      if (!this.views) clearTimeout(this.timer);
    };
  }
  private async goesOn() {
    clearTimeout(this.timer);
    if (!document.hidden) await this.read();
    clearTimeout(this.timer);
    if (this.views && isLive(this.run)) this.timer = setTimeout(() => void this.goesOn(), AGAIN);
  }
  /** Something happened to it. */
  touch() {
    if (this.views) void this.goesOn();
  }

  async read() {
    const mine = (this.reading += 1);
    try {
      const { run = null } = await this.asks.ask("workflow.read", {});
      const { step } = this;
      if (mine !== this.reading) return;
      if (run?.number !== this.run?.number) {
        this.details.clear();
        this.refusal = null;
        this.chosen = null;
        this.isClosed = false;
      }
      this.run = run;
      this.problem = null;
      if (step?.id || this.step?.id) await this.readStep(this.step?.id ?? null);
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.reading || problem.code === "gone") return;
      this.problem = problem;
    }
    this.changed();
  }
  private async readStep(id: string | null) {
    if (!id) return;
    const known = this.details.get(id);
    const step = this.run?.steps.find((it) => it.id === id);
    // What is over stays as it was.
    if (known && step?.ended_at_ms != null && this.ended.has(id)) return;
    const detail = await this.asks.ask("workflow.step", { step: id }).catch(() => null);
    if (!detail) return;
    this.details.set(id, detail);
    if (step?.ended_at_ms != null) this.ended.add(id);
    else this.ended.delete(id);
    this.changed();
  }
  private ended = new Set<string>();

  /** Look at a step, or close the one that is open. */
  choose(id: string, canClose = false) {
    this.isClosed = canClose && this.step?.id === id;
    this.chosen = id;
    this.changed();
    if (!this.isClosed) void this.readStep(id);
  }

  repair = (step: string, skip: boolean) => {
    this.ended.delete(step);
    return this.does(step, this.asks.ask("workflow.repair", { step, ...(skip ? { skip } : {}) }));
  };
  stop = () => this.does("stop", this.asks.ask("workflow.stop", {}));
  resume = () => this.does("resume", this.asks.ask("workflow.resume", {}));
  save = (global: boolean) =>
    this.does("save", this.asks.ask("workflow.save", global ? { global } : {}).then(({ folder }) => this.tell(`Saved ${flowTitle(this.run?.workflow ?? "")} in ${folder}. Start it with /${this.run?.workflow}`)));

  private async does(what: string, it: Promise<unknown>) {
    this.busy = what;
    this.refusal = null;
    this.changed();
    try {
      await it;
    } catch (error) {
      this.refusal = Problem.of(error);
      this.busy = null;
      return this.changed();
    }
    this.busy = null;
    await this.goesOn();
  }
}
