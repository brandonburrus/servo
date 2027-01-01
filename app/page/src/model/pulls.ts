import type * as Servo from "servo-protocol";
import type ui from "../design/ui.json";
import { Diff, type Picked, languageOf } from "./diff";
import { Faces } from "./faces";
import { spelled } from "./seen";
import { Problem, type Server } from "./server";
import { Store } from "./store";
import { firstOf } from "./tree";
import { sentence } from "./words";

/** The pull requests of a project, as GitHub has them. What others wrote there is only drawn, and never the owner's words. */

export type PullState = "draft" | "open" | "merged" | "closed";
/** In the order that the sidebar can have. */
export const STATES: [PullState, string][] = [["open", "Open"], ["draft", "Draft"], ["merged", "Merged"], ["closed", "Closed"]];

interface Look {
  icon: keyof typeof ui;
  color: string;
  name: string;
}
const LOOKS: Record<PullState, Look> = {
  open: { icon: "git-pull-request", color: "var(--ok)", name: "Open" },
  draft: { icon: "git-pull-request-draft", color: "var(--dim)", name: "Draft" },
  merged: { icon: "git-merge", color: "var(--c3)", name: "Merged" },
  closed: { icon: "git-pull-request-closed", color: "var(--bad)", name: "Closed" },
};
/** What the owner can make of one that is not merged. */
export const TURNS = ["draft", "open", "closed"] as const;
export type Turned = (typeof TURNS)[number];
export const isPending = (state: string) => state === "open" || state === "draft";
/** How a pull request looks wherever it is named. One that auto-merge is on for has a bolt in its icon. */
export function lookOf(state: Servo.PullState, isMerging = false): Look {
  const own = LOOKS[state as PullState] ?? { ...LOOKS.open, color: "var(--dim)", name: "Pull request" };
  return isMerging && isPending(state) ? { ...own, icon: "auto-merge", name: `${own.name}, Auto-Merge is on` } : own;
}

/** The pull request of a branch, as much as a row says of it. */
export interface PullMark {
  number: number;
  state: Servo.PullState;
  url: string;
  title: string;
}

/** What is in view is read again after this long. */
const AGAIN = 60_000;
const isOld = (at: number) => Date.now() - at >= AGAIN;
/** What the sidebar shows is read again after this long. */
const BRANCHES_LAST = 5 * 60_000;

/** How long after a check was asked to run again it is looked at. */
const AFTER = 3000;

export interface Page {
  /** Nothing until it was read once. */
  pull: Servo.Pull | null;
  readAt: number;
  isReading: boolean;
  /** Why GitHub did not answer the last time. */
  problem: string | null;
}

const NO_ANSWER = "GitHub did not answer.";

/** Those of one repository, for all its sessions. */
export class Pulls extends Store {
  /** The open ones, the last to change first. */
  open: Servo.OpenPull[] = [];
  /** How many more there are. */
  hasMore = false;
  openAt = 0;
  isReading = false;
  problem: string | null = null;
  /** Why there is nothing to show, once GitHub or Servo has said so. */
  why: Servo.NoPulls | null = null;
  /** `owner/name`, once Servo has said so. */
  name: string | null = null;
  private isKnown = false;
  private branches: Servo.BranchPull[] = [];
  private branchesAt = 0;
  private pages = new Map<number, Page>();
  /** Counts what was forgotten, so that an answer for another login is not taken. */
  private since = 0;
  readonly faces = new Faces((login) => this.server().ask("pulls.face", { root: this.root, login }));

  constructor(private readonly server: () => Server, readonly root: string, private readonly told: () => void) {
    super();
  }

  /** Whether Servo can see them. An answer that did not come says nothing about that. */
  get isShown(): boolean {
    return this.isKnown && (this.why === null || this.why === "failed");
  }

  private knows(why: Servo.NoPulls | null | undefined) {
    this.why = why ?? null;
    this.isKnown = true;
    if (!this.isShown) {
      this.open = [];
      this.branches = [];
      this.pages.clear();
    }
  }

  /** What the sidebar shows, unless that was read just now. */
  readBranches(again = false, refresh = false) {
    if (!again && !refresh && Date.now() - this.branchesAt < BRANCHES_LAST) return;
    this.branchesAt = Date.now();
    const mine = this.since;
    this.server().call("workspaces.pulls", { root: this.root, ...(refresh ? { refresh } : {}) }, (it) => {
      if (mine !== this.since) return;
      // It is asked again at the next chance, and nothing is said about it here.
      if (it instanceof Problem) return void (this.branchesAt = 0);
      this.name = it.repository ?? this.name;
      this.knows(it.why);
      if (!it.why) this.branches = it.pulls;
      this.says();
    });
  }

  readOpen(refresh = false) {
    if (this.isReading) return;
    this.isReading = true;
    this.changed();
    const mine = this.since;
    this.server().call("pulls.list", { root: this.root, ...(refresh ? { refresh } : {}) }, (it) => {
      if (mine !== this.since) return;
      this.isReading = false;
      if (it instanceof Problem || it.why === "failed") {
        // What was there stays, with its age.
        this.problem = it instanceof Problem ? it.message : sentence(it.reason ?? NO_ANSWER);
        if (!(it instanceof Problem)) this.knows(it.why);
        return this.says();
      }
      this.name = it.repository ?? this.name;
      this.knows(it.why);
      this.problem = null;
      this.open = it.pulls;
      this.hasMore = !!it.more;
      this.openAt = Date.now();
      this.says();
    });
  }

  page(number: number): Page {
    return this.pages.get(number) ?? { pull: null, readAt: 0, isReading: false, problem: null };
  }
  private turns(number: number, change: Partial<Page>) {
    this.pages.set(number, { ...this.page(number), ...change });
    this.says();
  }
  read(number: number, refresh = false) {
    if (!this.page(number).isReading) void this.reads(number, refresh);
  }
  /** Counts what was read, so that an older answer never takes the place of a newer one. */
  private reading = 0;
  private lastOf = new Map<number, number>();
  private async reads(number: number, refresh: boolean) {
    this.turns(number, { isReading: true });
    const mine = this.since;
    const turn = (this.reading += 1);
    this.lastOf.set(number, turn);
    await new Promise<void>((done) => this.server().call("pulls.read", { root: this.root, number, ...(refresh ? { refresh } : {}) }, (it) => {
      done();
      if (mine !== this.since || this.lastOf.get(number) !== turn) return;
      if (it instanceof Problem) return this.turns(number, { isReading: false, problem: it.message });
      const { pull } = it;
      if (!pull) return this.turns(number, { isReading: false, problem: it.why === "not_visible" ? `Servo can’t see #${number}.` : sentence(it.reason ?? NO_ANSWER) });
      this.turns(number, { isReading: false, problem: null, pull, readAt: Date.now() });
    }));
  }

  /** What the owner can choose from for a pull request, as GitHub has it now. */
  async choices(): Promise<Servo.PullChoices> {
    const it = await this.server().ask("pulls.choices", { root: this.root });
    if (it.why) throw new Problem(it.reason ?? (it.why === "signed_out" ? "This needs a sign-in to GitHub" : NO_ANSWER));
    return it;
  }
  /** Change one on GitHub, and read what it is after that. */
  async change(number: number, what: Omit<Servo.ChangePull, "root" | "number">) {
    await this.server().ask("pulls.change", { root: this.root, number, ...what });
    await this.reads(number, true);
  }
  /** Make one a draft, open, or closed. The list and the branches say so too. */
  async turn(number: number, state: Turned) {
    await this.change(number, { state });
    this.readOpen(true);
    this.readBranches(true, true);
  }
  log = (job: number) => this.server().ask("pulls.log", { root: this.root, job });
  /** Have a check run again. */
  async rerun(number: number, job: number) {
    await this.server().ask("pulls.rerun", { root: this.root, job });
    // GitHub needs a moment until it says so.
    setTimeout(() => void this.reads(number, true), AFTER);
  }

  /** When each was last asked for ahead, so that GitHub is left alone for a while also where it did not answer. */
  private askedAt = new Map<number | "open", number>();
  private mayAsk(it: number | "open", readAt: number): boolean {
    if (!isOld(readAt) || !isOld(this.askedAt.get(it) ?? 0)) return false;
    this.askedAt.set(it, Date.now());
    return true;
  }
  /** Read the list and the one that would be shown before somebody looks, unless that was done just now. */
  ahead(number: number | null) {
    if (!this.isShown) return;
    if (this.mayAsk("open", this.openAt)) this.readOpen();
    if (number !== null) this.readAhead(number);
  }
  readAhead(number: number) {
    if (this.mayAsk(number, this.page(number).readAt)) this.read(number);
  }

  /** What is known of one without asking, by whatever was read last. */
  mark(number: number): PullMark | null {
    const all = [this.open, this.branches].flatMap((some) => some.filter((it) => it.number === number));
    const page = this.pages.get(number);
    if (page?.pull && (!all.length || page.readAt > Math.max(this.openAt, this.branchesAt))) return page.pull.summary;
    return all[0] ?? null;
  }
  /** Read one that is in view, and read it again for as long as `goesOn` says that it can still change. */
  follow(number: number, goesOn: () => boolean): () => void {
    const look = () => {
      if (!document.hidden && this.isShown && (!this.page(number).pull || goesOn())) this.readAhead(number);
    };
    look();
    const timer = setInterval(look, AGAIN / 4);
    return () => clearInterval(timer);
  }

  /** Keep the list, or one of them, up to date for as long as it is in view. */
  watch(number: number | null): () => void {
    const look = () => {
      if (document.hidden) return;
      if (number === null) {
        if (isOld(this.openAt)) this.readOpen();
      } else if (isOld(this.page(number).readAt)) this.read(number);
    };
    look();
    const timer = setInterval(look, AGAIN / 4);
    document.addEventListener("visibilitychange", look);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", look);
    };
  }

  /** Another login may see something else, or nothing. */
  forget() {
    this.since += 1;
    this.isReading = false;
    this.isKnown = false;
    this.why = this.problem = this.name = null;
    this.open = [];
    this.branches = [];
    this.branchesAt = this.openAt = 0;
    this.pages.clear();
    this.askedAt.clear();
    this.faces.forget();
    this.says();
  }

  private says() {
    this.changed();
    this.told();
  }

  /** The one of a session that `worked` on these branches, the last one last. */
  ofWork(worked: readonly string[] | undefined): PullMark | null {
    for (const branch of [...(worked ?? [])].reverse()) {
      const it = this.of(branch);
      if (it) return it;
    }
    return null;
  }

  /** How many checks of an open one failed, as far as that was read. */
  failedOf(number: number): number {
    const page = this.pages.get(number);
    const listed = this.open.find((it) => it.number === number);
    const it = page?.pull && (!listed || page.readAt > this.openAt) ? page.pull.summary : listed;
    return it?.checks.failed ?? 0;
  }

  /** The newest one of `branch`, by whatever was read last. */
  of(branch: string | null): PullMark | null {
    if (!branch) return null;
    const listed = this.open.filter((it) => it.branch === branch && !it.fork);
    const known = this.branches.filter((it) => it.branch === branch);
    const newest = [...listed, ...known].reduce<PullMark | null>((best, it) => (!best || it.number > best.number ? it : best), null);
    const page = newest && this.pages.get(newest.number);
    // All of one is read more often than the others.
    return page?.pull && page.readAt > Math.max(this.openAt, this.branchesAt) ? page.pull.summary : newest;
  }
}

/** The parts of a pull request. */
export type Part = "overview" | "files" | "artifacts" | "comments" | "checks" | "commits";

/** What the panel of one session shows of them. */
export class PullsView extends Store {
  /** The one that is shown. Until the owner chose, that is the session's own. `null` is the list. */
  private chosen: number | null | undefined = undefined;
  part: Part = "overview";
  path: string | null = null;
  picked: Picked | null = null;
  readonly shut = new Set<string>();
  /** The lines of several commits that are open, by the first of them. */
  readonly rolls = new Set<string>();
  isNewestFirst = true;
  private made: { of: Servo.PullFile; diff: Diff } | null = null;

  at(own: PullMark | null): number | null {
    return this.chosen === undefined ? (own?.number ?? null) : this.chosen;
  }
  show(number: number | null, part: Part = "overview") {
    this.chosen = number;
    this.part = part;
    this.path = null;
    this.picked = null;
    this.shut.clear();
    this.changed();
  }
  toPart(part: Part, path: string | null = this.path) {
    this.part = part;
    this.choose(path);
  }
  choose(path: string | null) {
    if (path !== this.path) this.picked = null;
    this.path = path;
    this.changed();
  }
  pick(picked: Picked | null) {
    this.picked = picked;
    this.changed();
  }
  fold(folder: string) {
    if (!this.shut.delete(folder)) this.shut.add(folder);
    this.changed();
  }
  roll(id: string) {
    if (!this.rolls.delete(id)) this.rolls.add(id);
    this.changed();
  }
  turnAround() {
    this.isNewestFirst = !this.isNewestFirst;
    this.changed();
  }
  /** The file that is shown: the one that was chosen, or the first. */
  fileOf(pull: Servo.Pull): Servo.PullFile | null {
    const paths = pull.files.map((it) => it.path);
    const path = this.path !== null && paths.includes(this.path) ? this.path : firstOf(paths);
    return pull.files.find((it) => it.path === path) ?? null;
  }
  diffOf(file: Servo.PullFile): Diff | null {
    if (!file.patch) return null;
    if (this.made?.of !== file) this.made = { of: file, diff: new Diff(hunksOf(file.patch.text), languageOf(file.path)) };
    return this.made.diff;
  }
}

/** The hunks of a unified diff, without the head of the file. */
export function hunksOf(patch: string): Servo.Hunk[] {
  const hunks: Servo.Hunk[] = [];
  for (const line of patch.split("\n")) {
    const head = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@ ?(.*)$/.exec(line);
    if (head) {
      hunks.push({ before: Number(head[1]), after: Number(head[2]), under: head[3]!, lines: [] });
      continue;
    }
    const side = line[0] === "+" ? "after" : line[0] === "-" ? "before" : line[0] === " " ? "both" : null;
    // "\ No newline at end of file" is no line of it.
    if (side) hunks.at(-1)?.lines.push({ side, text: line.slice(1) });
  }
  return hunks;
}

// What one of them says

/** `ok` is good, `bad` stands in the way, `live` goes on, and `wait` is for somebody to do. */
export type Tone = "ok" | "bad" | "live" | "wait";

/** The checks in one mark, and nothing without any. */
export const toneOf = ({ failed, running, passed }: Servo.PullChecks): Tone | null =>
  failed ? "bad" : running ? "live" : passed ? "ok" : null;
export const countOf = ({ failed, running, passed }: Servo.PullChecks) => ({ all: failed + running + passed, done: failed + passed });
export const checkTone = (state: Servo.CheckState): Tone => (state === "failed" ? "bad" : state === "passed" ? "ok" : state === "running" ? "live" : "wait");

export const plural = (n: number, one: string) => `${n.toLocaleString()} ${n === 1 ? one : `${one}s`}`;

/** What a card says over the checks that failed or still run. */
export function checksSay(of: Servo.PullChecks): string {
  const { all, done } = countOf(of);
  return of.running ? `${done} of ${all} checks done` : of.failed ? `${of.failed} of ${plural(all, "check")} failed` : all === 1 ? "The check passed" : `All ${all} checks passed`;
}

/** How long a check took, or has run until now. */
export function timeOf({ started_at, ended_at }: Servo.PullCheck, now = Date.now()): number | null {
  const from = Date.parse(started_at ?? "");
  const to = ended_at ? Date.parse(ended_at) : now;
  return Number.isFinite(from) && to >= from ? to - from : null;
}

export interface Person {
  who: string;
  says: string;
  tone: Tone | null;
}
/** Everybody who reviewed it or was asked to, each once. */
export function peopleOf(pull: Servo.Pull): Person[] {
  const people = new Map<string, Person>();
  for (const it of pull.reviews) {
    if (!it.author || it.author === pull.summary.author) continue;
    const [says, tone] =
      it.state === "approved" ? ["approved", "ok" as const] : it.state === "changes_requested" ? ["asked for changes", "bad" as const] : ["commented", null];
    people.set(it.author, { who: it.author, says, tone });
  }
  // Asked once more, so what they said before does not count any longer.
  for (const who of pull.asked) people.set(who, { who, says: "was asked for a review", tone: "wait" });
  return [...people.values()];
}

/** One thing that a merge depends on. */
export interface Gate {
  id: "review" | "checks" | "state";
  tone: Tone;
  title: string;
  text: string;
}
export const named = (who: string, me: string | null) => (me && who.toLowerCase() === me.toLowerCase() ? "you" : spelled(who));
/** The same at the beginning of a line. */
export const nameIn = (who: string, me: string | null) => (named(who, me) === "you" ? "You" : spelled(who));
const list = (names: string[]) => (names.length < 3 ? names.join(" and ") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`);

export function gatesOf(pull: Servo.Pull, me: string | null): Gate[] {
  const { summary, review } = pull;
  if (!isPending(summary.state)) return [];
  const people = peopleOf(pull);
  const of = (tone: Tone) => people.filter((it) => it.tone === tone).map((it) => named(it.who, me));
  const [no, yes, waits] = [of("bad"), of("ok"), of("wait")];
  const gate = (id: Gate["id"], tone: Tone, title: string, text: string): Gate => ({ id, tone, title, text });
  const gates = [
    no.length || review === "changes_requested" ? gate("review", "bad", "Changes requested", [no.length ? `By ${list(no)}.` : "", waits.length ? `Waiting for ${list(waits)}.` : ""].filter(Boolean).join(" "))
    : waits.length ? gate("review", "wait", "Waiting for a review", `From ${list(waits)}.`)
    : review === "required" ? gate("review", "wait", "Needs a review", yes.length ? `${list(yes)} approved, and the repository asks for more.` : "Nobody was asked for one yet.")
    : yes.length || review === "approved" ? gate("review", "ok", "Approved", yes.length ? `By ${list(yes)}.` : "")
    : gate("review", "wait", "No review", "Nobody was asked for one."),
  ];
  const { failed, running, passed } = summary.checks;
  const tone = toneOf(summary.checks);
  if (tone) {
    const { all, done } = countOf(summary.checks);
    const title = failed ? `${plural(failed, "check")} failed` : running ? `${done} of ${all} checks done` : "All checks passed";
    const parts = [failed && `${failed} failed`, running && `${running} running`, passed && `${passed} passed`].filter(Boolean);
    gates.push(gate("checks", tone, title, parts.join(", ")));
  }
  if (summary.state === "draft") gates.push(gate("state", "wait", "Still a draft", "Nobody can merge it until it is marked as ready."));
  const base = spelled(summary.base);
  if (pull.conflicts) gates.push(gate("state", "bad", `Conflicts with ${base}`, "They have to be settled before it can be merged."));
  else if (summary.state === "open")
    gates.push(pull.conflicts === false ? gate("state", "ok", `No conflicts with ${base}`, "Its changes fit as they are.") : gate("state", "live", `Looking for conflicts with ${base}`, "GitHub has not said yet."));
  return gates;
}

/** A comment on lines of the code, with the replies to it. */
export interface Thread {
  id: string;
  place: Servo.CommentPlace;
  first: Servo.PullComment;
  replies: Servo.PullComment[];
}
export const isOpen = (it: Thread) => !it.place.resolved;

export function threadsOf(pull: Servo.Pull): Thread[] {
  const threads = new Map<string, Thread>();
  for (const it of pull.comments) {
    if (!it.place) continue;
    const known = threads.get(it.place.thread);
    if (known) known.replies.push(it);
    else threads.set(it.place.thread, { id: it.place.thread, place: it.place, first: it, replies: [] });
  }
  return [...threads.values()];
}

/** One thing that happened, or several commits in a row by one person. */
export type Happened = { id: string; at: number; who: string | null } & (
  | { is: "commits"; commits: Servo.PullCommit[] }
  | { is: "review"; state: Servo.ReviewState; text: string; isCut: boolean; threads: Thread[] }
  | { is: "comment"; text: string; isCut: boolean }
  | { is: "opened" | "merged" | "closed" }
);

/** All that happened, the oldest first. */
export function activityOf(pull: Servo.Pull): Happened[] {
  const { summary } = pull;
  const when = (at: string | null | undefined) => Date.parse(at ?? "") || 0;
  const all: Happened[] = [];
  all.push({ id: "opened", at: when(pull.created_at), who: summary.author ?? null, is: "opened" });
  for (const it of pull.commits) all.push({ id: it.id, at: when(it.at), who: it.author ?? null, is: "commits", commits: [it] });
  const threads = threadsOf(pull);
  const shown = new Set<Thread>();
  for (const it of pull.reviews) {
    const own = threads.filter((one) => one.first.review === it.id);
    own.forEach((one) => shown.add(one));
    // One that only answers others has nothing of its own to say.
    if (it.state === "commented" && !it.text.text.trim() && !own.length) continue;
    all.push({ id: `review ${it.id}`, at: when(it.at), who: it.author ?? null, is: "review", state: it.state, text: it.text.text, isCut: !!it.text.cut, threads: own });
  }
  // GitHub names the last review of each person, and comments of the ones before stand for themselves.
  const older = new Map<string, Thread[]>();
  for (const it of threads) if (!shown.has(it)) older.set(it.first.review ?? it.id, [...(older.get(it.first.review ?? it.id) ?? []), it]);
  for (const [id, own] of older)
    all.push({ id: `threads ${id}`, at: when(own[0]!.first.at), who: own[0]!.first.author ?? null, is: "review", state: "commented", text: "", isCut: false, threads: own });
  pull.comments.forEach((it, n) => {
    if (!it.place) all.push({ id: `comment ${n}`, at: when(it.at), who: it.author ?? null, is: "comment", text: it.text.text, isCut: !!it.text.cut });
  });
  if (summary.state === "merged") all.push({ id: "merged", at: when(pull.closed_at) || Infinity, who: pull.merged_by ?? null, is: "merged" });
  // GitHub does not say who closed one.
  if (summary.state === "closed") all.push({ id: "closed", at: when(pull.closed_at) || Infinity, who: null, is: "closed" });
  const sorted = all.map((it, n) => ({ it, n })).sort((a, b) => a.it.at - b.it.at || a.n - b.n).map(({ it }) => it);
  const rolled: Happened[] = [];
  for (const it of sorted) {
    const last = rolled.at(-1);
    if (it.is === "commits" && last?.is === "commits" && last.who === it.who) rolled[rolled.length - 1] = { ...last, at: it.at, commits: [...last.commits, ...it.commits] };
    else rolled.push(it);
  }
  return rolled;
}

/** The last lines of the code that a comment is about, with their numbers in the newer file, or in the older one for lines that are gone. */
export function codeOf({ code, start, end }: Servo.CommentPlace, most = 3): { n: number | null; side: string; text: string; isIt: boolean }[] {
  const lines = code.replace(/\n$/, "").split("\n").filter((it) => !it.startsWith("\\"));
  if (!code) return [];
  const last = lines.at(-1)!;
  const isOld = last.startsWith("-");
  let n = end ?? start ?? null;
  const from = start ?? end ?? null;
  return lines.slice(-most).reverse().map((it) => {
    const side = it[0] ?? " ";
    const counts = side === " " || (side === "-") === isOld;
    const own = counts ? n : null;
    if (counts && n !== null) n -= 1;
    return { n: own, side, text: it.slice(1), isIt: own !== null && from !== null && own >= from };
  }).reverse();
}

/** Where a comment stands in `diff`: at its line, or at the nearest one with the same words when the file went on. */
export function lineOf(diff: Diff, { place }: Thread): number | null {
  const line = place.end ?? place.start;
  const last = codeOf(place, 1)[0];
  if (line == null || !last) return null;
  const isOld = last.side === "-";
  const fits = diff.lines.filter((it) => (isOld ? it.side === "before" : it.side !== "before") && it.text.replace(/\r$/, "") === last.text.replace(/\r$/, ""));
  const off = (it: (typeof fits)[number]) => Math.abs((isOld ? it.old : it.n) - line);
  return fits.reduce<(typeof fits)[number] | null>((best, it) => (!best || off(it) < off(best) ? it : best), null)?.at ?? null;
}
