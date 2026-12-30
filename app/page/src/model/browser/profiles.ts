import type * as Servo from "servo-protocol";
import type { PanelHost } from "../quick";
import { Problem, type Server } from "../server";
import { Store } from "../store";

/** What the settings ask of the main window, where Chromium's pages are. `profile` is where the project's are. */
export type Forgets = { is: "browser"; n: number; project: string; profile: string } & (
  | { does: "forget"; site: string }
  | { does: "clear-site"; site: string }
  | { does: "clear" }
);
export interface Forgot {
  is: "browser-did";
  n: number;
  problem?: { message: string; hint?: string | undefined };
}
type Does = Forgets extends infer Each ? Each extends Forgets ? Omit<Each, "is" | "n" | "project" | "profile"> : never : never;

/** Chromium writes down within this time which cookies there are, in milliseconds. */
const WRITES_WITHIN = 40_000;
/** The main window is always there, and answers unless something is wrong with it. */
const ANSWERS_WITHIN = 20_000;

/** What the browser holds of each project, as the settings show it. */
export class Profiles extends Store {
  /** `null` until Servo said it. */
  all: Servo.BrowserProject[] | null = null;
  /** Why something was not deleted, by the project. */
  problems = new Map<string, Problem>();
  /** The project that is cleared now. */
  clearing: string | null = null;
  private last = 0;
  private waiting = new Map<number, (problem: Problem | null) => void>();
  /** The hosts without cookies any more, and until when Servo may still read them. */
  private cleared = new Map<string, number>();
  private roots: string[] = [];
  private reading = 0;

  constructor(private readonly server: Server, private readonly panel: PanelHost, private readonly said: () => void) {
    super();
    panel.told((it) => {
      const { is, n, problem } = it as Forgot;
      if (is === "browser-did") this.waiting.get(n)?.(problem ? new Problem(problem.message, problem.hint) : null);
    });
  }

  protected override changed() {
    super.changed();
    this.said();
  }

  /** Read it again, for the projects at `roots`. */
  async read(roots = this.roots) {
    this.roots = roots;
    const mine = (this.reading += 1);
    try {
      const { projects } = await this.server.ask("browser.projects", { projects: roots });
      if (mine !== this.reading) return;
      this.all = projects;
    } catch {
      // What was there stays, and the next look may do better.
      this.all ??= [];
    }
    this.changed();
  }

  of = (project: string) => this.all?.find((it) => it.project === project);

  /** The hosts that have cookies. */
  cookies = ({ project, cookies = [] }: Servo.BrowserProject) =>
    cookies.filter((it) => (this.cleared.get(`${project} ${it}`) ?? 0) < Date.now());

  /** Have Servo ask again before it opens `site`. */
  forget(of: Servo.BrowserProject, site: string) {
    this.changes(of, { sites: (of.sites ?? []).filter((it) => it.site !== site) });
    return this.does(of, { does: "forget", site });
  }

  /** Delete the cookies of `site` and what else it saved. */
  clearSite(of: Servo.BrowserProject, site: string) {
    const key = `${of.project} ${site}`;
    this.cleared.set(key, Date.now() + WRITES_WITHIN);
    this.changed();
    return this.does(of, { does: "clear-site", site }, () => this.cleared.delete(key));
  }

  /** Delete all that pages saved for the project. */
  async clear(of: Servo.BrowserProject): Promise<boolean> {
    this.clearing = of.project;
    this.changed();
    const isDone = await this.does(of, { does: "clear" });
    this.clearing = null;
    this.changed();
    return isDone;
  }

  private changes(of: Servo.BrowserProject, change: Partial<Servo.BrowserProject>) {
    this.all = (this.all ?? []).map((it) => (it.project === of.project ? { ...it, ...change } : it));
    this.changed();
  }

  private async does({ project, profile }: Servo.BrowserProject, what: Does, undo = () => {}): Promise<boolean> {
    const n = (this.last += 1);
    this.problems.delete(project);
    const problem = await new Promise<Problem | null>((done) => {
      this.waiting.set(n, done);
      setTimeout(() => done(new Problem("Servo’s window did not answer", "Quit Servo and open it again.")), ANSWERS_WITHIN);
      this.panel.tell({ is: "browser", n, project, profile, ...what } as Forgets);
    });
    this.waiting.delete(n);
    if (problem) {
      undo();
      this.problems.set(project, problem);
      this.changed();
    }
    await this.read();
    return !problem;
  }
}
