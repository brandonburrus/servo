import type * as Servo from "servo-protocol";
import type { Host } from "./host";
import { Problem, type Server } from "./server";
import { Store } from "./store";

/** One workspace that has its repository on GitHub. */
export interface Repository {
  root: string;
  /** `owner/name`. */
  name: string;
  state: "shown" | "hidden" | "unread";
}

const OVER: Record<string, [string, string]> = {
  expired: ["The code ran out", "Sign in again for a new one."],
  denied: ["GitHub was told not to sign in", "Sign in again if that was a mistake."],
  unreachable: ["GitHub did not answer", "Look at your connection, and sign in again."],
  not_kept: ["The sign-in could not be kept in your keychain", "Unlock it, and sign in again."],
};

/** Signing in to GitHub, for the settings and the first start. */
export class GitHub extends Store {
  standing: Servo.GitHubStanding | null = null;
  /** What the owner enters on GitHub, while they are asked to. */
  code: Servo.GitHubCode | null = null;
  /** GitHub was opened, so the rest happens there. */
  isWaiting = false;
  isBusy = false;
  problem: Problem | null = null;
  /** Those of the workspaces that were asked about last. */
  repositories: Repository[] = [];
  private roots: string[] = [];
  private reading = 0;

  constructor(private readonly server: Server, private readonly host: Host, private readonly changes: () => void = () => {}) {
    super();
  }

  get isSignedIn() {
    return this.standing !== null && this.standing.via !== "none";
  }

  /** Read who is signed in, and which repositories of `roots` can be seen with that. */
  async read(roots = this.roots) {
    this.roots = roots;
    const mine = (this.reading += 1);
    try {
      const standing = await this.server.ask("github.status", {});
      const found = standing.via === "none" ? [] : await Promise.all(roots.map((root) => this.look(root)));
      if (mine !== this.reading) return;
      this.standing = standing;
      this.repositories = found.flatMap((it) => it ?? []);
      this.changed();
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.reading || problem.code === "gone") return;
      this.problem = problem;
      this.changed();
    }
  }
  private async look(root: string): Promise<Repository | null> {
    try {
      // This Servo may not know the folder yet.
      await this.server.ask("folders.open", { path: root });
      const { repository, why } = await this.server.ask("workspaces.pulls", { root });
      return repository ? { root, name: repository, state: !why ? "shown" : why === "not_visible" ? "hidden" : "unread" } : null;
    } catch {
      return null;
    }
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

  signIn = () =>
    this.does(async () => {
      this.isWaiting = false;
      const mine = (this.asking = {});
      try {
        const code = await this.server.ask("github.sign_in", {});
        if (this.asking === mine) this.code = code;
      } catch (error) {
        // One that was cancelled has nothing to say.
        if (this.asking === mine) throw error;
      } finally {
        if (this.asking === mine) this.asking = null;
      }
    });
  /** Stands for the sign-in whose code is on its way. */
  private asking: object | null = null;
  /** Copy the code, and open the page that asks for it. */
  open = () => {
    if (!this.code) return;
    void navigator.clipboard?.writeText(this.code.code).catch(() => {});
    this.host.openLink(this.code.url);
    this.isWaiting = true;
    this.changed();
  };
  cancel = () => {
    if (!this.code && !this.asking) return;
    this.code = null;
    this.asking = null;
    this.isWaiting = false;
    this.server.call("github.cancel", {}, () => {});
    this.changed();
  };
  signOut = () =>
    this.does(async () => {
      await this.server.ask("github.sign_out", {});
      await this.read();
      this.changes();
    });
  /** Pick on GitHub which repositories Servo may see. */
  choose = () => {
    if (this.standing) this.host.openLink(this.standing.choose_url);
  };

  /** A sign-in is over. */
  told({ failed, reason }: Servo.GitHubSignedIn) {
    this.code = null;
    this.isWaiting = false;
    if (failed) {
      const [message, hint] = OVER[failed] ?? ["The sign-in did not work", "Try it once more."];
      this.problem = new Problem(message, reason ? `${reason} ${hint}` : hint);
      return this.changed();
    }
    this.problem = null;
    this.changed();
    void this.read();
    this.changes();
  }
}
