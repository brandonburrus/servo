import type * as Servo from "servo-protocol";
import { Problem, type Server } from "./server";
import { Store } from "./store";

const parentOf = (path: string) => path.slice(0, path.lastIndexOf("/")) || "/";
const baseOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);

/** Choosing a folder of the computer that Servo runs on, where the page can't show its dialog. */
export class Folders extends Store {
  /** What the button does with the folder, while the owner is asked. */
  act: "Open" | "Save" | null = null;
  path = "";
  list: Servo.ListedFolder[] = [];
  hasMore = false;
  isReading = false;
  problem: Problem | null = null;

  private home = "";
  private done: ((path: string | null) => void) | null = null;
  private reads = 0;

  constructor(private readonly server: Server) {
    super();
  }

  /** The folder that the owner chooses, or nothing when they don't. */
  async ask(act: "Open" | "Save" = "Open"): Promise<string | null> {
    this.close();
    const { user_home } = await this.server.ready();
    this.home = user_home ?? "/";
    this.act = act;
    this.list = [];
    void this.go(this.home);
    return new Promise((done) => (this.done = done));
  }

  /** Look into `path`, which may begin with `~`. What was shown stays when that isn't possible. */
  async go(path: string) {
    const mine = (this.reads += 1);
    const typed = path.trim().replace(/^~(?=\/|$)/, this.home);
    const whole = typed.length > 1 ? typed.replace(/\/+$/, "") || "/" : typed;
    this.isReading = true;
    this.problem = null;
    this.changed();
    try {
      const { folders, more } = await this.server.ask("folders.list", { path: whole });
      if (mine !== this.reads) return;
      this.path = whole;
      this.list = folders;
      this.hasMore = !!more;
    } catch (error) {
      if (mine !== this.reads) return;
      this.problem = Problem.of(error);
    }
    this.isReading = false;
    this.changed();
  }

  /** The folders above, from the home folder on when it is in there, and the one that is shown. */
  get trail(): { name: string; path: string }[] {
    const trail = [];
    for (let path = this.path; path; path = parentOf(path)) {
      trail.unshift({ name: path === "/" ? "/" : baseOf(path), path });
      if (path === "/" || path === this.home) break;
    }
    return trail;
  }

  choose() {
    this.ends(this.path || null);
  }
  close() {
    this.ends(null);
  }
  private ends(path: string | null) {
    const { done } = this;
    this.done = null;
    this.act = null;
    this.reads += 1;
    this.changed();
    done?.(path);
  }
}
