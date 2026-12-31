import type * as Servo from "servo-protocol";
import { spelled } from "./seen";
import { Problem, type Server } from "./server";
import { Store } from "./store";
import { capital } from "./words";

/** A workflow by its name, and by the project that has it. The owner's own have none. */
export interface FlowId { name: string; cwd: string | null }
export const flowId = (it: Servo.OwnWorkflow): FlowId => ({ name: it.name, cwd: it.cwd ?? null });
const keyOf = (it: FlowId) => `${it.cwd ?? ""}\n${it.name}`;

/** Its name as a person reads it: `review-change` is Review Change. */
export const flowTitle = (name: string) => spelled(name.split("-").filter(Boolean).map(capital).join(" "));

/** A value as the line of a command takes it. */
const written = (value: string) => (/^[^\s"]+$/u.test(value) ? value : `"${value.replaceAll(/["\\]/gu, "\\$&")}"`);
/** What is typed after the name of a workflow to give it `values`. */
export const argsOf = (inputs: Servo.FormInput[], values: Record<string, string[]>) =>
  inputs.flatMap(({ name }) => (values[name] ?? []).filter((it) => it.trim()).map((it) => `${name}=${written(it.trim())}`)).join(" ");

export interface Shelf { cwd: string | null; all: Servo.OwnWorkflow[] }

/** The workflows of the owner and of their projects. */
export class Flows extends Store {
  all: Servo.OwnWorkflow[] | null = null;
  problem: Problem | null = null;
  /** The one that the owner fills in to start it. */
  starting: { it: Servo.OwnWorkflow } | null = null;
  private details = new Map<string, Servo.WorkflowDetail | Problem>();
  private reading = 0;

  constructor(private readonly server: Server, private readonly roots: () => string[]) {
    super();
  }

  detail = (it: FlowId) => this.details.get(keyOf(it)) ?? null;

  /** Those of the owner, and then those of each project that has any. */
  get shelves(): Shelf[] {
    const all = this.all ?? [];
    const cwds = [null, ...new Set(all.flatMap((it) => it.cwd ?? []))];
    return cwds.map((cwd) => ({ cwd, all: all.filter((it) => (it.cwd ?? null) === cwd) })).filter((it) => it.all.length);
  }

  async read() {
    const mine = (this.reading += 1);
    try {
      const { workflows } = await this.server.ask("workflows.list", { cwds: this.roots() });
      if (mine !== this.reading) return;
      this.all = workflows;
      this.problem = null;
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.reading || problem.code === "gone") return;
      this.problem = problem;
    }
    this.changed();
  }

  async readOne(it: FlowId) {
    const detail = await this.server.ask("workflows.read", { name: it.name, ...(it.cwd ? { cwd: it.cwd } : {}) }).catch(Problem.of);
    if (detail instanceof Problem && detail.code === "gone") return;
    this.details.set(keyOf(it), detail);
    this.changed();
  }

  /** Whether another one would start in the project at `root`, because what a project calls so comes first. */
  isTaken = (it: Servo.OwnWorkflow, root: string) => !it.cwd && !!this.all?.some((one) => one.name === it.name && one.cwd === root);

  /** Ask what a run is to be given, and where it works. */
  starts(it: Servo.OwnWorkflow | null) {
    this.starting = it && { it };
    this.changed();
  }
}
