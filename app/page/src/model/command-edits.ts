import type * as Servo from "servo-protocol";
import { type Shown, readLines } from "./changes";
import type { Asks } from "./undo";
import type { Edit } from "./words";

/** What one command changed in the files. */
export type Edited = Servo.ChangeSet;

const sum = (files: Servo.ChangedFile[]): Servo.LineCounts =>
  files.reduce((all, { counts }) => ({ added: all.added + (counts?.added ?? 0), removed: all.removed + (counts?.removed ?? 0) }), { added: 0, removed: 0 });

/** What `sets` changed together, oldest first, or null when nothing did. */
export function editOf(sets: readonly Edited[]): Edit | null {
  const files = sets.flatMap((it) => it.files);
  if (!files.length) return null;
  // A file counts once, as what became of it: one that was made and then edited is new.
  const did = new Map<string, Servo.ChangeStatus>();
  for (const { path, status, renamed_from: from } of files) {
    const before = did.get(path) ?? (from ? did.get(from) : undefined);
    if (from) did.delete(from);
    const isGone = status === "deleted";
    did.set(path, before === "added" ? (isGone ? "modified" : "added") : before && before !== status && !isGone ? "modified" : status);
  }
  const all = [...did.values()];
  const only = (status: Servo.ChangeStatus) => all.every((it) => it === status);
  return { kind: only("added") ? "new" : only("deleted") ? "gone" : "edit", files: all.length, counts: sum(files) };
}

/** The calls of commands in `blocks` that can have changed a file. */
export const callsIn = (blocks: readonly Servo.Block[]): string[] =>
  blocks.flatMap((it) => (it.kind === "command" && it.state === "done" && it.call_id && it.ran !== "refused" ? [it.call_id] : []));

const keyOf = (set: Edited, file: Servo.ChangedFile) => JSON.stringify([set.view, file.path]);

/** What the commands of a conversation changed, which is asked for once for each. */
export class CommandEdits {
  private known = new Set<string>();
  private next: string[] = [];
  private isAsking = false;
  private lines = new Map<string, Promise<Shown>>();

  /** `found` hears of each command that changed anything. */
  constructor(private readonly asks: Asks, private readonly found: (sets: Edited[]) => void) {}

  look(calls: readonly string[]) {
    const more = calls.filter((it) => !this.known.has(it));
    for (const it of more) this.known.add(it);
    this.next.push(...more);
    void this.ask();
  }

  private async ask() {
    if (this.isAsking || !this.next.length) return;
    this.isAsking = true;
    const calls = this.next;
    this.next = [];
    try {
      const { sets } = await this.asks.ask("changes.commands", { calls });
      if (sets.length) this.found(sets);
    } catch {
      // Nobody can tell without checkpoints, and a session that went away is asked again when it is back.
      for (const it of calls) this.known.delete(it);
    }
    this.isAsking = false;
    void this.ask();
  }

  /** The lines of one file. They stay the same, since what a command did is over. */
  linesOf(set: Edited, file: Servo.ChangedFile): Promise<Shown> {
    const key = keyOf(set, file);
    const had = this.lines.get(key);
    if (had) return had;
    const read = readLines(this.asks, set, file).then((it) => {
      if (it.is === "failed") this.lines.delete(key);
      return it;
    });
    this.lines.set(key, read);
    return read;
  }
}
