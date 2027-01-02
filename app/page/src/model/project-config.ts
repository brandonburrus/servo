import { Problem, type Server } from "./server";
import type { Json } from "./settings";
import type * as Servo from "servo-protocol";

/** What the config of each project sets for itself, in its `.servo.json`. */
export class ProjectConfigs {
  private all = new Map<string, Map<string, Servo.ConfigSetting>>();
  private problems = new Map<string, Problem>();
  private changes = 0;
  private writing: Promise<unknown> = Promise.resolve();

  constructor(private readonly server: Server, private readonly isOther: () => void, private readonly changed: () => void) {}

  isRead = (root: string) => this.all.has(root);
  refusal = (root: string, key = "") => this.problems.get(`${root}\n${key}`);

  /** What the project itself says, or `undefined`. */
  own(root: string, key: string): Json | undefined {
    const over = this.all.get(root)?.get(key)?.overridden;
    return over?.source.endsWith(".servo.json") ? over.value : undefined;
  }

  async read(root: string) {
    try {
      for (;;) {
        await this.writing;
        const before = this.changes;
        const { settings } = await this.server.ask("config.list", { cwd: root });
        if (before !== this.changes) continue;
        this.all.set(root, new Map(settings.map((it) => [it.key, it])));
        this.problems.delete(`${root}\n`);
        break;
      }
    } catch (error) {
      const problem = Problem.of(error);
      if (problem.code === "gone") return;
      this.problems.set(`${root}\n`, problem);
    }
    this.changed();
  }

  /** Show `value` at once, and take it back when Servo refuses it. `null` leaves it to the owner's own settings. */
  set(root: string, key: string, value: Json | null) {
    const all = this.all.get(root);
    const old = all?.get(key);
    if (all && old) {
      const { overridden: _, ...bare } = old;
      all.set(key, value === null ? bare : { ...bare, overridden: { source: `${root}/.servo.json`, value } });
    }
    this.changes += 1;
    this.problems.delete(`${root}\n${key}`);
    this.changed();
    const at = { key, scope: "project" as const, cwd: root };
    this.writing = this.writing.then(() => (value === null ? this.server.ask("config.unset", at) : this.server.ask("config.set", { ...at, value }))).then(
      () => this.isOther(),
      (error) => {
        this.problems.set(`${root}\n${key}`, Problem.of(error));
        this.changes += 1;
        void this.read(root);
      },
    );
  }
}
