import type * as Servo from "servo-protocol";
import { Problem, type Server } from "./server";
import { spelled } from "./seen";

export const counted = (n: number, one: string) => (n ? `${n} ${n === 1 ? one : `${one}s`}` : "");

/** What an Agent Plugin has, counted. */
export const bringsOf = (it: Servo.PackageAbout): string =>
  [
    it.harness ? "A plugin for Servo itself" : "", counted(it.skills?.length ?? 0, "skill"), counted(it.commands?.length ?? 0, "command"), counted(it.agents?.length ?? 0, "agent"),
    counted(serversOf(it).length, "server"), counted(hooksOf(it).length, "hook"), counted(it.programs?.length ?? 0, "program"),
  ].filter(Boolean).join(", ");
/** The skills by name, without that of the plugin before them. */
export const bringsSkills = (it: Servo.PackageAbout) => (it.skills ?? []).map((one) => spelled(one.name.split(":").at(-1)!)).join(", ");
/** The model reaches a server by a command. What else runs is a hook. */
export const serversOf = (it: Servo.PackageAbout) => (it.runs ?? []).filter((one) => one.command);
export const hooksOf = (it: Servo.PackageAbout) => (it.runs ?? []).filter((one) => !one.command);

/** What the owner looks at before it is installed or updated. */
export type Finding =
  | { is: "one"; about: Servo.PackageAbout; seen: string; difference: Servo.PackageDifference | null }
  | { is: "several"; packages: Servo.ListedPackage[] }
  /** There is no other version to take, and why. */
  | { is: "none"; why: string };

/** The Agent Plugins that the owner added. */
export class OwnPackages {
  all: Servo.PackageListing[] | null = null;
  problem: Problem | null = null;
  private refusals = new Map<string, Problem>();
  private reading = 0;

  /** `isOther` hears when sessions have something else now. */
  constructor(private readonly server: Server, private readonly isOther: () => void, private readonly changed: () => void) {}

  find = (name: string) => this.all?.find((it) => it.about.name === name) ?? null;
  refusal = (name: string) => this.refusals.get(name);

  async read() {
    const mine = (this.reading += 1);
    try {
      const { packages } = await this.server.ask("packages.list", {});
      if (mine !== this.reading) return;
      this.all = packages;
      this.problem = null;
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.reading || problem.code === "gone") return;
      this.problem = problem;
    }
    this.changed();
  }

  /** Show whether it is on at once, and take that back when Servo refuses it. */
  turn(name: string, enabled: boolean) {
    this.reading += 1;
    this.all = this.all?.map((it) => (it.about.name === name ? { ...it, state: enabled ? "on" : "off" } : it)) ?? null;
    void this.set(name, { enabled });
  }
  set = (name: string, setting: Servo.PackageSetting) => this.does(name, this.server.ask("packages.set", { name, setting }));
  /** Have it follow what holds for all of them again. */
  unset = (name: string, key: "auto_update" | "min_age_days") => this.does(name, this.server.ask("config.unset", { key: `packages.overrides.${name}.${key}` }));
  remove = (name: string, saved: boolean) => this.does(name, this.server.ask("packages.remove", { name, ...(saved ? { saved } : {}) }));

  private async does(name: string, it: Promise<unknown>): Promise<boolean> {
    this.refusals.delete(name);
    this.changed();
    const problem = await it.then(() => null, Problem.of);
    if (problem) this.refusals.set(name, problem);
    else this.isOther();
    await this.read();
    return problem === null;
  }

  /** Fetch what `source` has. Nothing of it runs. */
  async look(source: string, name?: string): Promise<Finding> {
    const it = await this.server.ask("packages.find", { source, ...(name ? { name } : {}) });
    return it.kind === "one" ? { is: "one", about: it.about, seen: it.seen, difference: null } : { is: "several", packages: it.packages };
  }
  async update(name: string): Promise<Finding> {
    const it = await this.server.ask("packages.find_update", { name });
    switch (it.kind) {
      case "ready": return { is: "one", about: it.about, seen: it.seen, difference: it.difference };
      case "held": return { is: "none", why: `It stays at ${it.at}. Add it again with another version to change that` };
      case "too_young": return { is: "none", why: `A newer version can be taken from ${it.from} on` };
      default: return { is: "none", why: "It is up to date" };
    }
  }
  async approve(seen: string, variables: string[], install: boolean) {
    await this.server.ask("packages.approve", { seen, ...(variables.length ? { variables } : {}), ...(install ? { install_packages: true } : {}) });
    this.isOther();
    await this.read();
  }
}
