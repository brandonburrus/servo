import type * as Servo from "servo-protocol";
import { Problem, type Server } from "./server";

/** What the owner is asked before something of old sessions goes. */
export interface Trimming {
  /** One session, or `null` for all that are due. */
  session: Servo.StoredSize | null;
  /** What would go. `null` until Servo has counted it. */
  report: Servo.TrimReport | null;
  problem: Problem | null;
  isBusy: boolean;
}

/** What a report counts, as the app names it, and what is lost with it. */
const KINDS: { name: string; of: string[]; loses: string }[] = [
  { name: "Restore points", of: ["checkpoints", "snapshots"], loses: "Undo and copies of a session can’t go back to older turns" },
  { name: "Full command output", of: ["outputs"], loses: "The start and end stay in the conversation" },
  { name: "Job logs", of: ["jobs"], loses: "The results stay" },
  { name: "Conversations", of: ["conversations"], loses: "" },
];
const REST = "Everything else";

/** What the sessions take, by what it is. */
export function partsOf(report: Servo.StorageReport): { name: string; bytes: number }[] {
  const parts = report.parts ?? [];
  const sum = (is: (name: string) => boolean) => parts.filter((it) => is(it.name)).reduce((n, it) => n + (it.bytes ?? 0), 0);
  return [
    ...KINDS.map(({ name, of }) => ({ name, bytes: sum((it) => of.includes(it)) })),
    { name: REST, bytes: sum((it) => !KINDS.some(({ of }) => of.includes(it))) },
  ];
}

/** What a trim frees, by what it is and what is lost with it. */
export function goesOf(report: Servo.TrimReport): { name: string; loses: string; bytes: number }[] {
  const all = (report.freed ?? []).flatMap((it) => it.kinds);
  const sum = (is: (kind: string) => boolean) => all.filter((it) => is(it.kind)).reduce((n, it) => n + it.bytes, 0);
  return [
    ...KINDS.map(({ name, of, loses }) => ({ name, loses, bytes: sum((it) => of.includes(it)) })),
    { name: REST, loses: "", bytes: sum((it) => !KINDS.some(({ of }) => of.includes(it))) },
  ].filter((it) => it.bytes > 0);
}

/** The space that sessions take on the disk. */
export class Stored {
  report: Servo.StorageReport | null = null;
  problem: Problem | null = null;
  trimming: Trimming | null = null;
  /** The projects of the sessions, by their ids. */
  roots = new Map<string, string>();
  chats = new Set<string>();
  private refusals = new Map<string, Problem>();
  private reading = 0;

  constructor(private readonly server: Server, private readonly isOther: () => void, private readonly changed: () => void) {}

  refusal = (id: string) => this.refusals.get(id);

  async read() {
    const mine = (this.reading += 1);
    try {
      const report = await this.server.ask("storage", {});
      if (mine !== this.reading) return;
      this.report = report;
      this.problem = null;
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.reading || problem.code === "gone") return;
      this.problem = problem;
    }
    this.changed();
    try {
      const { sessions } = await this.server.ask("sessions.list", {});
      this.chats = new Set(sessions.filter((it) => it.chat).map((it) => it.id));
      this.roots = new Map(sessions.map((it) => [it.id, it.root ?? it.cwd]));
      this.changed();
    } catch {
      // They only say which project a session is of.
    }
  }

  async keep(id: string, kept: boolean) {
    this.reading += 1;
    this.refusals.delete(id);
    if (this.report) this.report = { ...this.report, largest: (this.report.largest ?? []).map((it) => (it.id === id ? { ...it, kept } : it)) };
    this.changed();
    try {
      await this.server.ask("sessions.keep", { id, kept });
      this.isOther();
    } catch (error) {
      this.refusals.set(id, Problem.of(error));
    }
    await this.read();
  }

  private asks(it: Trimming | null) {
    this.trimming = it;
    this.changed();
  }
  close = () => this.asks(null);
  /** Count what a trim of `session`, or of all that are due, would take away. */
  asksToTrim(session: Servo.StoredSize | null) {
    const mine: Trimming = { session, report: null, problem: null, isBusy: false };
    this.asks(mine);
    this.server.ask("storage.trim", { preview: true, ...(session ? { session: session.id } : {}) }).then(
      (report) => this.trimming === mine && this.asks({ ...mine, report }),
      (error: unknown) => this.trimming === mine && this.asks({ ...mine, problem: Problem.of(error) }),
    );
  }
  async trim() {
    const { trimming } = this;
    if (!trimming?.report || trimming.isBusy) return;
    const busy = { ...trimming, problem: null, isBusy: true };
    this.asks(busy);
    let problem: Problem | null = null;
    try {
      const { session } = trimming;
      const { failed = [] } = await this.server.ask("storage.trim", session ? { session: session.id } : {});
      if (failed.length) problem = new Problem(failed.length === 1 ? "One session could not be trimmed" : `${failed.length} sessions could not be trimmed`, failed[0]!.why, "warning");
      this.isOther();
    } catch (error) {
      problem = Problem.of(error);
    }
    await this.read();
    if (this.trimming === busy) this.asks(problem && { ...busy, problem, isBusy: false });
  }
}
