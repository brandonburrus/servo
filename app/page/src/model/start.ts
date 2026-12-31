import type * as Servo from "servo-protocol";
import type ui from "../design/ui.json";
import type { Conversation } from "./conversation";
import type { Desk } from "./desk";
import { GitHub } from "./github";
import { spelled } from "./seen";
import { Problem } from "./server";
import { Setup } from "./setup";
import { CHATS } from "./sidebar";
import { Store } from "./store";

const STEPS = ["Folder", "Trust", "Provider", "Model", "Permissions", "GitHub"] as const;
export type Step = (typeof STEPS)[number];

/** One line of what a folder brings, for its owner to trust. */
export interface Brought {
  icon: keyof typeof ui;
  name: string;
  what: string;
  /** All of them, where `what` names only some. */
  all: string;
}

/** Up to three names, and how many more there are. */
const some = (names: string[]) =>
  names.length > 4 ? `${names.slice(0, 3).join(", ")} and ${names.length - 3} more` : names.join(", ");
const count = (names: string[], one: string) => (names.length === 1 ? `1 ${one}` : `${names.length} ${one}s`);

/** What the files that need trust are, in a few lines. Each file is in one of them. */
export function broughtBy(need: Servo.TrustNeed): Brought[] {
  /** Each with its folder. */
  const skills = new Map<string, string>();
  const agents: string[] = [];
  const workflows = new Set<string>();
  const configs: string[] = [];
  const servers: string[] = [];
  const others: string[] = [];
  for (const file of need.files) {
    const skill = /(?:^|\/)skills\/(?:.*\/)?([^/]+)\/SKILL\.md$/.exec(file);
    const agent = /^\.[^/]+\/agents\/(?:.*\/)?([^/]+)\.md$/.exec(file);
    const workflow = /^\.servo\/workflows\/([^/]+)\//.exec(file);
    if (file === ".servo.json") configs.push(file);
    else if (file === ".mcp.json") servers.push(file);
    else if (skill) skills.set(file.slice(0, -"SKILL.md".length), skill[1]!);
    else if (agent) agents.push(agent[1]!);
    else if (workflow) workflows.add(workflow[1]!);
    else others.push(file);
  }
  // What a skill brings along is part of it.
  const beside = others.filter((file) => ![...skills.keys()].some((it) => file.startsWith(it)));
  const lines: Brought[] = [];
  const keys = need.keys.map(spelled);
  if (configs.length || keys.length)
    lines.push({ icon: "file", name: ".servo.json", what: keys.length ? `Sets ${some(keys)}` : "Changes how Servo works here", all: keys.join("\n") });
  if (servers.length) lines.push({ icon: "server", name: ".mcp.json", what: "MCP servers. Each starts only after you approve it", all: ".mcp.json" });
  const names = (icon: Brought["icon"], all: string[], one: string) => {
    if (all.length) lines.push({ icon, name: count(all, one), what: some(all.map(spelled)), all: all.map(spelled).join("\n") });
  };
  names("puzzle", [...skills.values()], "skill");
  names("bot", agents, "agent");
  names("route", [...workflows], "workflow");
  names("files", beside, "other file");
  return lines;
}

/** The first start: a folder, whether it is trusted, and who runs the models. */
export class Start extends Store {
  step: Step = "Folder";
  /** The project, or `CHATS` for none. */
  folder: string | null = null;
  need: Servo.TrustNeed | null = null;
  problem: Problem | null = null;
  isBusy = false;
  /** `null` until Servo has said it. */
  needsProvider: boolean | null = null;
  readonly setup: Setup;
  readonly github: GitHub;
  /** Whether the owner is asked about GitHub. With `gh` signed in there is nothing to ask. */
  private asksGitHub = false;

  /** With `from`, a session that could not start without a model, or with `model`, only that is set up. */
  constructor(private readonly desk: Desk, readonly from: Conversation | "model" | null = null) {
    super();
    this.setup = new Setup(desk.server);
    this.github = new GitHub(desk.server, desk.host);
    if (from) this.step = "Provider";
    void this.look();
  }

  private async look() {
    try {
      if (this.from) return void (await this.toProvider());
      this.needsProvider = (await this.desk.server.again("providers.list", {})).needs_setup;
      this.changed();
      this.asksGitHub = (await this.desk.server.ask("github.status", {})).via === "none";
      this.changed();
    } catch {
      // The window says that Servo doesn't start.
    }
  }

  get steps(): readonly Step[] {
    if (this.from) return STEPS.slice(2, -1);
    const all = STEPS.filter((it) => (it === "GitHub" ? this.asksGitHub : this.needsProvider !== false || it === "Folder" || it === "Trust"));
    // Nothing in the folder has to be trusted.
    return this.folder && !this.need ? all.filter((it) => it !== "Trust") : all;
  }

  /** Where the owner is among the steps. A key belongs to its provider, so the model comes after it. */
  get stands(): Step {
    return this.step === "Model" && !this.setup.isAnswered ? "Provider" : this.step;
  }

  /** Servo isn't there yet, because the app reads what the owner's shell sets. */
  get isWaking() {
    return this.desk.server.state.is === "starting";
  }

  canGoTo(step: Step) {
    // What was set up before is kept already.
    return this.step !== "GitHub" && this.steps.indexOf(step) < this.steps.indexOf(this.step);
  }
  goTo(step: Step) {
    if (this.isBusy || this.setup.isAdding || !this.canGoTo(step)) return;
    if (step === "Provider") this.setup.leave();
    this.problem = null;
    this.step = step;
    this.changed();
  }

  private async does(work: () => Promise<void>) {
    if (this.isBusy) return;
    this.isBusy = true;
    this.problem = null;
    this.changed();
    try {
      await work();
    } catch (error) {
      this.problem = Problem.of(error);
    }
    this.isBusy = false;
    this.changed();
  }

  /** Take the folder `opened`, or else the one that the owner picks. */
  choose = (opened?: string) =>
    this.does(async () => {
      const folder = opened ?? await this.desk.host.chooseFolder();
      if (!folder) return;
      const { root } = await this.desk.server.again("folders.open", { path: folder });
      const { needs } = await this.desk.server.again("folders.trust", { path: root });
      this.folder = root;
      this.need = needs ?? null;
      if (needs) this.step = "Trust";
      else await this.afterTrust();
    });

  /** Go on without a project, so there is no folder to trust. */
  chat = () =>
    this.does(async () => {
      await this.desk.server.ready();
      this.folder = CHATS;
      this.need = null;
      await this.afterTrust();
    });

  trust = () =>
    this.does(async () => {
      const { folder, need } = this;
      if (!folder || !need) return;
      const answer = { accept: true, digest: need.digest };
      const { needs } = await this.desk.server.again("folders.trust", { path: folder, answer });
      // Its files changed since they were shown.
      if (needs) this.need = needs;
      else await this.afterTrust();
    });

  private async afterTrust() {
    this.needsProvider = (await this.desk.server.again("providers.list", {})).needs_setup;
    if (this.needsProvider) await this.toProvider();
    else await this.toGitHub();
  }

  private async toProvider() {
    this.step = "Provider";
    this.changed();
    await this.setup.load();
  }

  hasPicked() {
    this.step = "Model";
    this.changed();
  }

  /** The provider's page is done. */
  toCheckers = () =>
    this.does(async () => {
      await this.setup.asksCheckers();
      if (this.setup.checkers?.length) this.step = "Permissions";
      else await this.add();
    });

  add = async () => {
    if (!(await this.setup.add())) return this.changed();
    try {
      await this.toGitHub();
    } catch (error) {
      this.problem = Problem.of(error);
      this.changed();
    }
  };

  /** The provider is there, so what is left is optional. */
  private async toGitHub() {
    if (this.from) return this.finish();
    // What was asked at the start may not be answered yet, and the step must not depend on that.
    await this.github.read(this.folder === CHATS ? [] : [this.folder!]);
    this.asksGitHub = this.github.standing?.via === "none";
    if (!this.asksGitHub) return this.finish();
    this.step = "GitHub";
    this.changed();
  }

  /** Everything is there, or as much as the owner wants. */
  async finish() {
    this.github.cancel();
    if (this.from) return this.desk.hasSetUp(null, this.from === "model" ? null : this.from);
    this.desk.hasSetUp(this.folder === CHATS ? CHATS : await this.desk.add(this.folder!), null);
  }

  close() {
    this.github.cancel();
    this.setup.leave();
    this.desk.hasSetUp(null, null);
  }
}
