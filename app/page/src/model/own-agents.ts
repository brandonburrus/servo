import type * as Servo from "servo-protocol";
import { Problem, type Server } from "./server";

/** What the form for an agent holds. */
export interface AgentDraft {
  name: string;
  about: string;
  /** Empty for that of the session. */
  model: string;
  effort: string;
  writes: Writes;
  /** In dollars, or `null` for no limit. */
  stop: number | null;
  text: string;
}
export type Writes = "yes" | "worktree" | "no";

export const NEW_AGENT: AgentDraft = { name: "", about: "", model: "", effort: "", writes: "worktree", stop: null, text: "" };

export const draftOf = ({ agent, instructions }: Servo.AgentText): AgentDraft => ({
  name: agent.name, about: agent.description, model: agent.model ?? "", effort: agent.effort ?? "",
  writes: agent.read_only ? "no" : agent.worktree ? "worktree" : "yes",
  stop: agent.limits?.cost_micros == null ? null : agent.limits.cost_micros / 1e6, text: instructions,
});

/** What Servo writes for `draft`. What the form does not show stays as `old` has it. */
export function writtenOf(draft: AgentDraft, old: Servo.AgentText | null): Omit<Servo.WriteAgent, "cwd" | "scope"> {
  const isSame = old !== null && draftOf(old).writes === draft.writes;
  return {
    name: draft.name.trim(), description: draft.about.trim(), instructions: draft.text,
    model: draft.model || null, effort: draft.effort || null,
    read_only: draft.writes === "no", worktree: isSame ? old.agent.worktree === true : draft.writes === "worktree",
    limits: { ...old?.agent.limits, cost_micros: draft.stop === null ? null : Math.round(draft.stop * 1e6) },
    ...(old ? { hash: old.hash } : {}),
  };
}

/** The definitions of agents: the owner's, and those of each project that was asked about. */
export class OwnAgents {
  private lists = new Map<string, Servo.DefinedAgents>();
  private problems = new Map<string, Problem>();
  private reading = 0;

  /** `isOther` hears when sessions have something else now. */
  constructor(private readonly server: Server, private readonly isOther: () => void, private readonly changed: () => void) {}

  /** Those of the project at `root`, or the owner's for `null`. It is `null` until they were read. */
  of(root: string | null): Servo.DefinedAgent[] | null {
    return this.lists.get(root ?? "")?.agents.filter((it) => (it.scope === "project") === (root !== null)) ?? null;
  }
  warnings = (root: string | null): Servo.Warning[] => this.lists.get(root ?? "")?.warnings ?? [];
  problem = (root: string | null) => this.problems.get(root ?? "");

  async read(root: string | null = null) {
    const at = root ?? "";
    const mine = (this.reading += 1);
    this.lastRead.set(at, mine);
    try {
      const all = await this.server.ask("agents.list", root === null ? {} : { cwd: root });
      if (this.lastRead.get(at) !== mine) return;
      this.lists.set(at, all);
      this.problems.delete(at);
    } catch (error) {
      const problem = Problem.of(error);
      if (this.lastRead.get(at) !== mine || problem.code === "gone") return;
      this.problems.set(at, problem);
    }
    this.changed();
  }
  private lastRead = new Map<string, number>();

  text = (root: string | null, path: string) => this.server.ask("agents.read", { path, ...(root === null ? {} : { cwd: root }) });

  save = (root: string | null, draft: AgentDraft, old: Servo.AgentText | null) =>
    this.does(root, this.server.ask("agents.write", { ...writtenOf(draft, old), ...(root === null ? {} : { cwd: root, scope: "project" }) }));

  remove = (root: string | null, { agent, hash }: Servo.AgentText) =>
    this.does(root, this.server.ask("agents.delete", { path: agent.path, hash, ...(root === null ? {} : { cwd: root }) }));

  private async does(root: string | null, it: Promise<unknown>) {
    await it;
    this.isOther();
    await this.read(root);
  }
}
