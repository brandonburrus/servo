import type * as Servo from "servo-protocol";
import type { Server } from "./server";

/** What the files of a folder, and those of the owner, have to offer in a message. */
interface Offering {
  /** Its skills and workflows, as the commands that they will be. */
  commands: Servo.SlashState[];
  agents: { name: string; note: string }[];
}

const command = (kind: string, name: string, about: string): Servo.SlashState =>
  ({ name, summary: about.trim().replace(/\s+/g, " "), kind, cancellable: false, echoed: true });
/** A skill with another name is none to type. */
const TYPED = /^[a-z][a-z0-9-]{0,31}$/;

/** What can be named in a message before a session says it. It is read from the files, which starts nothing. */
export class Listed {
  private all = new Map<string, Offering>();
  private reading = new Map<string, Promise<void>>();
  /** The one look after that, however many asked for it. */
  private next = new Map<string, Promise<void>>();

  constructor(private readonly server: Server, private readonly changed: () => void) {}

  /** What was found last for a session in `folder`. */
  of = (folder: string | null): Offering | null => this.all.get(folder ?? "") ?? null;

  /** Look once more, because a file may be there by now. */
  read(folder: string | null): Promise<void> {
    const at = folder ?? "";
    const under = this.reading.get(at);
    if (under) {
      // What is being read may be from before a file came, or before the folder was trusted.
      const next = this.next.get(at) ?? under.then(() => {
        this.next.delete(at);
        return this.read(folder);
      });
      this.next.set(at, next);
      return next;
    }
    const reading = this.find(folder).finally(() => this.reading.delete(at));
    this.reading.set(at, reading);
    return reading;
  }

  private async find(folder: string | null) {
    const was = this.of(folder);
    const cwd = folder === null ? {} : { cwd: folder };
    // One that can't be read leaves the others.
    const ask = <T>(asked: Promise<T>) => asked.catch(() => null);
    const [skills, workflows, agents] = await Promise.all([
      ask(this.server.ask("skills.list", cwd)), ask(this.server.ask("workflows.list", { cwds: folder === null ? [] : [folder] })), ask(this.server.ask("agents.list", cwd)),
    ]);
    if (!skills && !workflows && !agents) return;
    const isKind = (kind: string) => was?.commands.filter((it) => it.kind === kind) ?? [];
    const next: Offering = {
      commands: [
        ...(skills?.skills.filter((it) => ["both", "owner"].includes(it.starts ?? "both") && TYPED.test(it.name))
          .map((it) => command("Skill", it.name, it.description)) ?? isKind("Skill")),
        ...(workflows?.workflows.filter((it) => !it.trouble).map((it) => command("Workflow", it.name, it.about ?? "")) ?? isKind("Workflow")),
      ],
      agents: agents ? [...agents.agents, ...(agents.programs ?? [])].map((it) => ({ name: it.name, note: it.description })) : was?.agents ?? [],
    };
    if (JSON.stringify(was) === JSON.stringify(next)) return;
    this.all.set(folder ?? "", next);
    this.changed();
  }
}
