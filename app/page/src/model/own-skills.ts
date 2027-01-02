import type * as Servo from "servo-protocol";
import { Problem, type Server } from "./server";

/** What the form for a skill holds. */
export interface SkillDraft { name: string; about: string; hint: string; starts: Servo.SkillStarts; text: string }
export const NEW_SKILL: SkillDraft = { name: "", about: "", hint: "", starts: "both", text: "" };
export const draftOf = ({ skill, instructions }: Servo.SkillText): SkillDraft =>
  ({ name: skill.name, about: skill.description, hint: skill.argument_hint ?? "", starts: skill.starts ?? "both", text: instructions });

/** The skills of the owner, and those of each project that was asked about. */
export class OwnSkills {
  private lists = new Map<string, Servo.DefinedSkills>();
  private problems = new Map<string, Problem>();
  private lastRead = new Map<string, number>();
  private reading = 0;

  /** `isOther` hears when sessions have something else now. */
  constructor(private readonly server: Server, private readonly isOther: () => void, private readonly changed: () => void) {}

  of(root: string | null): Servo.DefinedSkill[] | null {
    return this.lists.get(root ?? "")?.skills.filter((it) => (it.scope === "project") === (root !== null)) ?? null;
  }
  warnings = (root: string | null): Servo.Warning[] => this.lists.get(root ?? "")?.warnings ?? [];
  problem = (root: string | null) => this.problems.get(root ?? "");

  async read(root: string | null = null) {
    const at = root ?? "";
    const mine = (this.reading += 1);
    this.lastRead.set(at, mine);
    try {
      const all = await this.server.ask("skills.list", root === null ? {} : { cwd: root });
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

  text = (root: string | null, path: string) => this.server.ask("skills.read", { path, ...(root === null ? {} : { cwd: root }) });
  save = (root: string | null, draft: SkillDraft, old: Servo.SkillText | null) =>
    this.does(root, () => this.server.ask("skills.write", {
      name: draft.name.trim(), description: draft.about.trim(), instructions: draft.text, starts: draft.starts,
      ...(draft.hint.trim() ? { argument_hint: draft.hint.trim() } : {}), ...(old ? { hash: old.hash } : {}), ...(root === null ? {} : { cwd: root, scope: "project" }),
    }));
  remove = (root: string | null, { skill, hash }: Servo.SkillText) =>
    this.does(root, () => this.server.ask("skills.delete", { path: skill.path, hash, ...(root === null ? {} : { cwd: root }) }));

  private async does(root: string | null, run: () => Promise<unknown>) {
    await run();
    this.isOther();
    await this.read(root);
  }
}
