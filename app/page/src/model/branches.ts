import type * as Servo from "servo-protocol";
import { Problem } from "./server";
import { Store } from "./store";

type Ask = (method: "workspaces.branches" | "workspaces.switch", params: object) => Promise<Servo.Branches>;

/** Where the folder of a session stands in its repository, and the branches that there are. */
export class Branches extends Store {
  /** What Servo said last. Nothing before that. */
  now: Servo.Branches | null = null;
  /** Why that is not known. */
  problem: Problem | null = null;
  /** What goes on, which takes a moment in a large project. */
  doing: string | null = null;
  private reading = 0;
  private folder: string | null = null;

  constructor(private readonly ask: Ask, private readonly cwd: () => string | null) {
    super();
  }

  /** Read where it stands, unless it has no folder that could have a repository, and with `counts` also how many files have changes. */
  async read(counts = false): Promise<Servo.Branches | null> {
    const mine = (this.reading += 1);
    const folder = this.cwd();
    if (folder !== this.folder) {
      // What another folder had says nothing of this one.
      this.now = null;
      this.folder = folder;
    }
    if (folder === null) {
      this.problem = null;
      this.changed();
      return null;
    }
    try {
      const now = await this.ask("workspaces.branches", { folder, changes: counts });
      if (mine !== this.reading) return this.now;
      const isSame = this.now?.current === now.current && this.now?.root === now.root;
      this.now = { ...now, changed: now.changed ?? (isSame ? this.now?.changed : null) ?? null };
      this.problem = null;
    } catch (error) {
      if (mine !== this.reading) return this.now;
      const problem = Problem.of(error);
      if (problem.code !== "gone") this.problem = problem;
    }
    this.changed();
    return this.now;
  }

  /** Have the folder on `branch`, which is made first when it is `isNew`. It fails when Servo refuses. */
  switchTo(branch: string, isNew = false): Promise<void> {
    return this.during(`Switching to ${branch}`, async () => {
      const now = await this.ask("workspaces.switch", { folder: this.cwd(), branch, new: isNew });
      this.reading += 1;
      this.now = now;
    });
  }

  /** Show `what` for as long as `work` takes. One thing goes on at a time. */
  async during(what: string, work: () => Promise<void>): Promise<void> {
    if (this.doing) return;
    this.doing = what;
    this.changed();
    try {
      await work();
    } finally {
      this.doing = null;
      this.changed();
    }
  }
}
