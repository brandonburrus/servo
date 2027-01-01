import type * as Servo from "servo-protocol";
import { flowTitle } from "./flows";
import type { Manage } from "./manage";
import { spelled } from "./seen";
import { Problem, type Server } from "./server";
import { Store } from "./store";
import { capital, moment } from "./words";

/** A suggestion by its project and its ID. */
export interface SuggestionId { cwd: string; id: string }
const keyOf = ({ cwd, id }: SuggestionId) => `${cwd}\n${id}`;

/** A time in seconds since 1970, as `moment` says it. */
export const dayOfSeconds = (at: number, now = new Date()) => (now.getTime() / 1000 - at < 60 ? "Now" : moment(new Date(at * 1000).toISOString(), now));
/** The same after a word, such as `on Dec 30`. */
export const onDay = (at: number, now = new Date()) => {
  const it = dayOfSeconds(at, now);
  return it === "Now" ? "just now" : it === "Yesterday" ? "yesterday" : /M$/u.test(it) ? `at ${it}` : `on ${it}`;
};

/** `12 minutes ago`, while it is not long ago, and then the day. */
export function longAgo(at: number, now = new Date()): string {
  const minutes = Math.floor((now.getTime() / 1000 - at) / 60);
  const many = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"} ago`;
  return minutes < 1 ? "just now" : minutes < 60 ? many(minutes, "minute") : minutes < 24 * 60 ? many(Math.floor(minutes / 60), "hour") : onDay(at, now);
}

/** What a suggestion is called. A workflow has a name as people read it. */
export const suggestionTitle = (it: Servo.Suggested) => (it.kind === "workflow" ? flowTitle(it.title) : spelled(capital(it.title)));

const KINDS: Record<string, string> = { workflow: "workflow", agent: "agent", skill: "skill", permission: "permission", hook: "hook" };
/** What it changes, such as `New line in AGENTS.md`. */
export function kindOf(it: Servo.Suggested): string {
  const place = it.place ? spelled(it.place) : null;
  if (it.kind === "instructions") return `${it.changes ? "Changed line" : it.state === "accepted" ? "Line" : "New line"} in ${place ?? "your instructions"}`;
  if (it.kind === "old_instructions") return `Old line in ${place ?? "your instructions"}`;
  if (it.kind === "outside") return `Correction in ${place ?? "another service"}`;
  const name = KINDS[it.kind];
  return name ? `${it.changes ? "Changed" : "New"} ${name}` : "Suggestion";
}
/** What speaks for it, in a line. */
export const whyOf = (it: Servo.Suggested) =>
  it.by_hand ? "You did this by hand" : it.said ? `“${spelled(it.said)}”` : it.kind === "old_instructions" ? "It may not be needed any more" : spelled(capital(it.about ?? ""));

/** What became of an accepted one, as long as there is something to say. */
export function sinceOf(it: Servo.Suggested, now = Date.now()): { says: string; isBad: boolean } | null {
  const good = (says: string) => ({ says, isBad: false });
  if (it.repeated_at) return { says: `Came up again ${onDay(it.repeated_at, new Date(now))}`, isBad: true };
  if (it.kind === "outside") return good("Sent once you say yes in its session");
  const { read_since: n = 0 } = it;
  if (it.kind === "instructions" && n > 0) return good(`Did not come up again in ${n} ${n === 1 ? "session" : "sessions"}`);
  if (it.made?.branch) return null;
  return now / 1000 - (it.decided_at ?? 0) < 86_400 ? good("Works from your next session") : null;
}

/** What the owner said, with how often they said the same. */
export function quotesOf(all: string[]): { text: string; times: number }[] {
  const times = new Map<string, number>();
  for (const it of all) times.set(it, (times.get(it) ?? 0) + 1);
  return [...times].map(([text, n]) => ({ text, times: n }));
}

/** What Servo learned from finished sessions, and what the owner makes of it. */
export class Reflection extends Store {
  report: Servo.ReflectionReport | null = null;
  problem: Problem | null = null;
  /** Where the next one goes, as the owner chose it last. */
  to: Servo.SuggestionPlace = "new_branch";
  /** Whether a pull request is made right away. */
  pulls = false;
  isSettingUp = false;
  private details = new Map<string, Servo.SuggestionDetail | Problem>();
  private reading = 0;
  /** Those that the owner decided, until Servo has done it and the list says so. */
  private leaving = new Set<string>();
  /** The branches that a pull request is being made for. */
  private making = new Set<string>();
  private wanted = new Map<string, Servo.JsonValue | null>();

  constructor(private readonly server: Server, private readonly roots: () => string[], private readonly manage: () => Manage, private readonly settingsChanged: () => void) {
    super();
  }

  get waiting(): Servo.Suggested[] {
    return (this.report?.suggestions ?? []).filter((it) => it.state === "waits" && !this.leaving.has(keyOf(it)));
  }
  get accepted(): Servo.Suggested[] {
    return (this.report?.suggestions ?? []).filter((it) => it.state === "accepted");
  }
  get count(): number {
    return this.waiting.length + (this.report?.later ?? 0);
  }
  find = (it: SuggestionId) => this.report?.suggestions.find((one) => keyOf(one) === keyOf(it)) ?? null;
  detail = (it: SuggestionId) => this.details.get(keyOf(it)) ?? null;
  isMaking = (branch: string) => this.making.has(branch);

  async read() {
    const mine = (this.reading += 1);
    try {
      const report = await this.server.ask("reflection.read", { cwds: this.roots() });
      if (mine !== this.reading) return;
      this.report = report;
      this.problem = null;
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.reading || problem.code === "gone") return;
      this.problem = problem;
    }
    this.changed();
  }

  async readOne(it: SuggestionId) {
    const detail = await this.server.ask("reflection.suggestion", { cwd: it.cwd, id: it.id }).catch(Problem.of);
    if (detail instanceof Problem && detail.code === "gone") return;
    this.details.set(keyOf(it), detail);
    this.changed();
  }

  goesTo(to: Servo.SuggestionPlace) {
    this.to = to;
    this.changed();
  }
  flipPulls() {
    this.pulls = !this.pulls;
    this.changed();
  }
  /** Where `detail` goes: what the owner chose, as far as it is there. */
  placeOf({ places }: Servo.SuggestionDetail): Servo.SuggestionPlace {
    if (!places) return "open_files";
    return this.to === "last_branch" && !places.last ? "new_branch" : this.to;
  }
  makesPull = (detail: Servo.SuggestionDetail) => this.pulls && !!detail.places?.can_pull && this.placeOf(detail) !== "open_files";

  private decide = (it: SuggestionId, decision: Servo.SuggestionDecision, seen?: string) =>
    this.server.ask("reflection.decide", { cwd: it.cwd, id: it.id, decision, ...(seen ? { seen } : {}) });

  /** It is gone from the list at once, and comes back when Servo could not do it. */
  private async settles(it: SuggestionId, says: string, canUndo: (done: Servo.SuggestionDecided) => boolean, does: () => Promise<Servo.SuggestionDecided>): Promise<Servo.SuggestionDecided | null> {
    const key = keyOf(it);
    this.leaving.add(key);
    this.changed();
    try {
      const done = await does();
      this.details.delete(key);
      this.manage().tell(says, canUndo(done) ? { name: "Undo", does: () => void this.takeBack(it) } : undefined);
      await this.read();
      return done;
    } catch (error) {
      this.manage().fails(error);
      // What the owner had in front of them may be another by now.
      void this.readOne(it);
      return null;
    } finally {
      this.leaving.delete(key);
      this.changed();
    }
  }

  async accept(detail: Servo.SuggestionDetail) {
    const [to, makes] = [this.placeOf(detail), this.makesPull(detail)];
    const it = detail.suggestion;
    const done = await this.settles(it, "Accepted the suggestion", ({ made }) => it.kind !== "outside" && made?.can_undo !== false, () => this.decide(it, { do: "accept", to }, detail.seen));
    if (makes && done?.made?.branch) await this.pull(it.cwd, done.made.branch);
  }
  decline(it: SuggestionId) {
    return this.settles(it, "Declined the suggestion", () => true, () => this.decide(it, { do: "decline" }));
  }
  private async takeBack(it: SuggestionId) {
    try {
      await this.decide(it, { do: "take_back" });
      this.manage().hush();
    } catch (error) {
      this.manage().fails(error);
    }
    await this.read();
  }

  /** Put other words in its place. It answers whether that was done. */
  async edit(detail: Servo.SuggestionDetail, text: string): Promise<boolean> {
    const it = detail.suggestion;
    try {
      await this.decide(it, { do: "edit", text }, detail.seen);
    } catch (error) {
      this.manage().fails(error);
      return false;
    }
    await Promise.all([this.readOne(it), this.read()]);
    return true;
  }

  /** Have Servo push the branch and open a pull request for it. */
  async pull(cwd: string, branch: string) {
    if (this.making.has(branch)) return;
    this.making.add(branch);
    this.changed();
    try {
      await this.server.ask("reflection.pull", { cwd, branch });
      await this.read();
    } catch (error) {
      this.manage().fails(error);
    } finally {
      this.making.delete(branch);
      this.changed();
    }
  }

  /** What the settings are, with what the owner just chose. */
  get settings(): Servo.ReflectionSettings | null {
    const it = this.report?.settings;
    if (!it) return null;
    const own = <T>(key: string, known: T) => (this.wanted.has(key) ? (this.wanted.get(key) as T) : known);
    return {
      auto: own("auto", it.auto), every_minutes: own("every_minutes", it.every_minutes), idle_hours: own("idle_hours", it.idle_hours),
      day_micros: this.wanted.has("day_cost") ? Number(this.wanted.get("day_cost")) * 1e6 : it.day_micros, model: own("model", it.model ?? null),
    };
  }
  async set(key: "auto" | "every_minutes" | "idle_hours" | "day_cost" | "model", value: Servo.JsonValue | null) {
    this.wanted.set(key, value);
    this.changed();
    const path = `reflection.${key}`;
    try {
      await (value === null ? this.server.ask("config.unset", { key: path }) : this.server.ask("config.set", { key: path, value }));
      this.settingsChanged();
      await this.read();
    } catch (error) {
      this.manage().fails(error);
    }
    if (this.wanted.get(key) === value) this.wanted.delete(key);
    this.changed();
  }
  setsUp(is: boolean) {
    this.isSettingUp = is;
    this.changed();
  }
}
