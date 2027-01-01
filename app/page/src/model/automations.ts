import type * as Servo from "servo-protocol";
import { areDrawn } from "./ask";
import { spelled } from "./seen";
import { Problem, type Server } from "./server";
import { Store } from "./store";
import { capital, sentence } from "./words";

/** What the owner is asked about an automation. */
export type Asking =
  /** Whether to run it although a limit of the day is reached. */
  | { is: "full"; name: string; why: string; problem: Problem | null; isBusy: boolean }
  /** Whether it may be on, with all that it does. `offer` is null until Servo has read it. */
  | { is: "look"; name: string; offer: Servo.AutomationOffer | null; problem: Problem | null; isBusy: boolean }
  | { is: "remove"; name: string; problem: Problem | null; isBusy: boolean };

/** What a look at what an automation would start for came to. */
export interface Trial {
  isBusy: boolean;
  trial?: Servo.AutomationTrial;
  problem?: Problem;
}

/** What a new automation is filled in with. */
export interface Draft {
  task: string;
  by: "time" | "github" | "git" | "files";
  repeats: "hour" | "day" | "weekdays" | "monday" | "once";
  /** On a clock of 24 hours, such as `09:00`. */
  time: string;
  event: Servo.NewAutomationEvent;
  label: string;
  isMine: boolean;
  branch: string;
  files: string;
  root: string;
  hasWorktree: boolean;
  cost: string;
}
export const DRAFT: Draft = { task: "", by: "time", repeats: "weekdays", time: "09:00", event: "ci_failed", label: "", isMine: true, branch: "main", files: "", root: "", hasWorktree: false, cost: "$2" };

/** The next time that it is `time`, for one that runs once. */
export function onceAt(time: string, now = new Date()): Date | null {
  const [, hours, minutes] = /^(\d\d):(\d\d)$/u.exec(time) ?? [];
  if (!hours) return null;
  const at = new Date(now);
  at.setHours(Number(hours), Number(minutes), 0, 0);
  if (at <= now) at.setDate(at.getDate() + 1);
  return at;
}
const two = (count: number) => String(count).padStart(2, "0");

/** What starts it, or nothing while something is missing. */
export function startOf(it: Draft, now = new Date()): Servo.NewAutomationStart | null {
  if (it.by === "git") return it.branch.trim() ? { is: "git", branch: it.branch.trim() } : null;
  if (it.by === "files") {
    const paths = it.files.split(/[,\n]/u).map((one) => one.trim()).filter(Boolean);
    return paths.length ? { is: "files", paths } : null;
  }
  if (it.by === "github") {
    const label = it.label.trim();
    if (it.event === "labeled" && !label) return null;
    // A review is always asked of the owner.
    return { is: "github", event: it.event, ...(it.event === "labeled" ? { label } : {}), ...(it.isMine && it.event !== "review_requested" ? { mine: true } : {}) };
  }
  if (it.repeats === "hour") return { is: "every", every: "1h" };
  const at = onceAt(it.time, now);
  if (!at) return null;
  if (it.repeats === "once") return { is: "once", at: `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}T${it.time}` };
  return { is: "cron", line: `${at.getMinutes()} ${at.getHours()} * * ${{ day: "*", weekdays: "1-5", monday: "1" }[it.repeats]}` };
}
/** In millionths of a dollar, or nothing when it is no amount. */
export function costOf(text: string): number | null {
  const [, sum] = /^\$?\s*(\d+(?:[.,]\d{1,2})?)$/u.exec(text.trim()) ?? [];
  const cost = sum ? Math.round(Number(sum.replace(",", ".")) * 1e6) : 0;
  return cost > 0 ? cost : null;
}
/** What Servo is asked to write, or nothing while something is missing. */
export function askedOf(it: Draft): Omit<Servo.CreateAutomation, "turn_on"> | null {
  const [start, cost, task] = [startOf(it), costOf(it.cost), it.task.trim()];
  return start && cost && task && it.root ? { task, cwd: it.root, start, cost_micros: cost, ...(it.hasWorktree ? { worktree: true } : {}) } : null;
}

/** So often a page that is open is read again, in milliseconds. */
const AGAIN = 5000;

export const titleOf = (it: Servo.OwnAutomation) => spelled(sentence(it.about || it.name));
/** Whether its script or its file is not what the owner said yes to. */
export const isChanged = (it: Servo.OwnAutomation) => it.state === "changed";

const NAMES = { needs: "Needs you", on: "On", off: "Off" } as const;
export interface Group { id: keyof typeof NAMES; name: string; all: Servo.OwnAutomation[] }

/** The automations of the owner. */
export class Automations extends Store {
  all: Servo.OwnAutomations | null = null;
  problem: Problem | null = null;
  asking: Asking | null = null;
  /** What went wrong with one, until something else is done with it. */
  private refusals = new Map<string, Problem>();
  private details = new Map<string, Servo.AutomationDetail | Problem>();
  private offers = new Map<string, Servo.AutomationOffer | Problem>();
  private trials = new Map<string, Trial>();
  private reading = 0;
  private views = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  /** The one whose page is open. */
  private open: string | null = null;

  /** `started` hears of the session of a run that was started here. */
  constructor(private readonly server: Server, private readonly tell: (text: string, session?: string) => void) {
    super();
  }

  detail = (name: string) => this.details.get(name) ?? null;
  offer = (name: string) => this.offers.get(name) ?? null;
  trial = (name: string) => this.trials.get(name) ?? null;
  refusal = (name: string) => this.refusals.get(name);
  find = (name: string) => this.all?.automations.find((it) => it.name === name);

  get needing(): number {
    return this.all?.automations.filter((it) => it.needs_you).length ?? 0;
  }
  get groups(): Group[] {
    const { automations = [] } = this.all ?? {};
    const of = (id: Group["id"], all: Servo.OwnAutomation[]): Group => ({ id, name: NAMES[id], all });
    return [
      of("needs", automations.filter((it) => it.needs_you)),
      of("on", automations.filter((it) => !it.needs_you && it.state === "on")),
      of("off", automations.filter((it) => !it.needs_you && it.state !== "on")),
    ].filter((it) => it.all.length);
  }

  private origins = new Map<string, Servo.AutomationOf | null>();
  /** Which automation started `session`, once that was read. */
  known = (session: string) => this.origins.get(session) ?? null;
  /** Read which automation started `session`. That never changes. */
  origin(session: string) {
    if (this.origins.has(session)) return;
    this.origins.set(session, null);
    this.server.ask("automations.of", { session }).then(
      (it) => {
        this.origins.set(session, it);
        this.changed();
      },
      // The session is as good without it, and the next look asks again.
      () => this.origins.delete(session),
    );
  }

  /** The page of all of them is in view, or that of `name`. It is read again while it is. */
  view(name: string | null): () => void {
    this.views += 1;
    this.open = name;
    const again = async () => {
      clearTimeout(this.timer);
      if (!document.hidden) await this.read();
      if (this.views) this.timer = setTimeout(() => void again(), AGAIN);
    };
    void again();
    return () => {
      this.views -= 1;
      if (!this.views) clearTimeout(this.timer);
    };
  }

  /** Something happened to one of them. */
  touch() {
    this.touched ??= setTimeout(() => {
      this.touched = undefined;
      void this.read();
    }, 300);
  }
  private touched: ReturnType<typeof setTimeout> | undefined;

  async read() {
    const mine = (this.reading += 1);
    const { open } = this;
    const [all, detail] = await Promise.all([
      this.server.ask("automations.list", {}).catch(Problem.of),
      open ? this.server.ask("automations.read", { name: open }).catch(Problem.of) : null,
    ]);
    if (mine !== this.reading) return;
    if (!(all instanceof Problem)) {
      this.all = all;
      this.problem = null;
    } else if (all.code !== "gone") this.problem = all;
    if (open && detail && !(detail instanceof Problem && detail.code === "gone")) {
      this.details.set(open, detail);
      if (!(detail instanceof Problem) && isChanged(detail.automation)) this.readsOffer(open);
      else this.offers.delete(open);
    }
    this.changed();
  }
  private readsOffer(name: string) {
    this.server.ask("automations.look", { name }).catch(Problem.of).then((offer) => {
      if (this.open !== name) return;
      this.offers.set(name, offer);
      this.changed();
    });
  }

  /** Turn one on or off. It shows at once, and goes back when Servo refuses. One that changed, or that Servo turned off, is looked at first. */
  async set(name: string, on: boolean) {
    const was = this.find(name);
    if (on && (!was?.is_approved || was.why)) return this.looksAt(name);
    this.refusals.delete(name);
    this.reading += 1;
    this.marks(name, on ? "on" : "off");
    try {
      if (on) await this.server.ask("automations.turn_on", { name });
      else await this.server.ask("automations.turn_off", { name });
    } catch (error) {
      this.refusals.set(name, Problem.of(error));
    }
    await this.read();
  }
  private marks(name: string, state: Servo.OwnAutomationState) {
    const mark = (it: Servo.OwnAutomation) => (it.name === name ? { ...it, state } : it);
    if (this.all) this.all = { ...this.all, automations: this.all.automations.map(mark) };
    const detail = this.details.get(name);
    if (detail && !(detail instanceof Problem)) this.details.set(name, { ...detail, automation: mark(detail.automation) });
    this.changed();
  }

  private starting = new Set<string>();
  isStarting = (name: string) => this.starting.has(name);
  /** Start a run now. A limit of the day that is reached is asked about. */
  async run(name: string, past = false) {
    if (this.starting.has(name)) return;
    this.refusals.delete(name);
    this.starting.add(name);
    this.changed();
    let problem: Problem | null = null;
    try {
      const came = await this.server.ask("automations.run", { name, ...(past ? { past_limits: true } : {}) });
      // The owner may be asked about another one by now.
      if (came.is === "full" && (!this.asking || this.isAsked("full", name))) this.asks({ is: "full", name, why: came.why, problem: null, isBusy: false });
      else if (came.is === "full") problem = new Problem(came.why);
      else {
        if (this.isAsked("full", name)) this.asking = null;
        this.tell(`${titleOf(this.find(name) ?? { name } as Servo.OwnAutomation)} is running`, "session" in came ? came.session : undefined);
      }
    } catch (error) {
      problem = Problem.of(error);
    }
    this.starting.delete(name);
    if (problem && this.asking && this.isAsked("full", name)) this.asking = { ...this.asking, problem, isBusy: false };
    else if (problem) this.refusals.set(name, problem);
    await this.read();
  }

  /** Look once what it would start for. Nothing starts. */
  async tries(name: string) {
    if (this.trials.get(name)?.isBusy) return;
    const puts = (it: Trial) => {
      this.trials.set(name, it);
      this.changed();
    };
    puts({ ...this.trials.get(name), isBusy: true });
    // What was seen of a script that changed is what may run.
    const offer = this.offers.get(name);
    const digest = offer && !(offer instanceof Problem) ? { digest: offer.digest } : {};
    try {
      puts({ isBusy: false, trial: await this.server.ask("automations.test", { name, ...digest }) });
    } catch (error) {
      puts({ isBusy: false, problem: Problem.of(error) });
    }
  }

  // Asking

  private isAsked = (is: Asking["is"], name: string) => this.asking?.is === is && this.asking.name === name;
  private asks(it: Asking | null) {
    this.asking = it;
    this.changed();
  }
  close() {
    this.asks(null);
  }
  /** Show all that one does, before it is on. */
  looksAt(name: string) {
    const mine: Asking = { is: "look", name, offer: null, problem: null, isBusy: false };
    this.refusals.delete(name);
    this.asks(mine);
    this.server.ask("automations.look", { name }).then(
      (offer) => this.asking === mine && this.asks({ ...mine, offer }),
      (error: unknown) => this.asking === mine && this.asks({ ...mine, problem: Problem.of(error) }),
    );
  }
  asksToRemove(name: string) {
    this.asks({ is: "remove", name, problem: null, isBusy: false });
  }

  /** Turn on what the owner has seen, on the sheet or on its page. */
  async turnOn(name: string) {
    const { asking } = this;
    const isSheet = this.isAsked("look", name);
    const offer = isSheet && asking?.is === "look" ? asking.offer : this.offers.get(name);
    if (!offer || offer instanceof Problem || !areDrawn(offer.page.sections) || this.turning.has(name)) return;
    this.turning.add(name);
    this.refusals.delete(name);
    if (isSheet && asking) this.asks({ ...asking, isBusy: true, problem: null });
    let problem: Problem | null = null;
    try {
      const { says } = await this.server.ask("automations.turn_on", { name, digest: offer.digest });
      this.tell(`${capital(says)}`);
      this.trials.delete(name);
    } catch (error) {
      problem = Problem.of(error);
    }
    this.turning.delete(name);
    await this.read();
    if (this.asking && this.isAsked("look", name)) this.asks(problem ? { ...this.asking, problem, isBusy: false } : null);
    else if (problem) {
      this.refusals.set(name, problem);
      this.changed();
    }
  }
  private turning = new Set<string>();

  /** What the form for a new one begins with, while it is open. */
  form: Partial<Draft> | null = null;
  /** What keeps the one that is filled in from being saved. */
  formProblem: Problem | null = null;
  isSaving = false;
  fills(draft: Partial<Draft> | null) {
    this.form = draft;
    this.formProblem = null;
    this.changed();
  }
  /** Save what was filled in. It answers the name of the new one. */
  async create(asked: Omit<Servo.CreateAutomation, "turn_on">, on: boolean): Promise<string | null> {
    const { form } = this;
    if (this.isSaving || !form) return null;
    this.isSaving = true;
    this.formProblem = null;
    this.changed();
    let made: Servo.AutomationCreated | null = null;
    try {
      made = await this.server.ask("automations.create", { ...asked, ...(on ? { turn_on: true } : {}) });
    } catch (error) {
      if (this.form === form) this.formProblem = Problem.of(error);
      else this.tell(`The automation was not saved: ${Problem.of(error).message}`);
    }
    this.isSaving = false;
    if (!made) {
      this.changed();
      return null;
    }
    if (made.trouble) this.refusals.set(made.name, new Problem(made.trouble));
    else this.tell(made.says ? capital(made.says) : "Saved. It is off until you turn it on");
    const isOpen = this.form === form;
    if (isOpen) this.form = null;
    await this.read();
    return isOpen ? made.name : null;
  }

  /** Delete the one that is asked about. It answers whether it is gone. */
  async remove(): Promise<boolean> {
    const { asking } = this;
    if (asking?.is !== "remove" || asking.isBusy) return false;
    this.asks({ ...asking, problem: null, isBusy: true });
    try {
      await this.server.ask("automations.remove", { name: asking.name });
    } catch (error) {
      this.asks({ ...asking, problem: Problem.of(error), isBusy: false });
      return false;
    }
    this.open = null;
    this.details.delete(asking.name);
    this.asks(null);
    await this.read();
    return true;
  }
}
