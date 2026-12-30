import type * as Servo from "servo-protocol";
import { Problem, type Server } from "../server";
import { type Shot, covered } from "../pictures";
import { Store } from "../store";
import type { Wire } from "./cdp";
import { type Mark, Marks, type Pin, type Tool } from "./marks";
import { siteOf } from "./reading";
import { Sites, addressOf } from "./sites";
import { Misused, type Step, stepOf } from "./step";
import { type Answer, Failed, type Question, type Rules, Tab } from "./tab";
import type { Views } from "./views";

const MOST_TABS = 8;
/** A tab that nobody looks at or uses for so long stops, and after so long it is closed until somebody does. */
const FREEZES_AFTER = 5 * 60_000;
const SLEEPS_AFTER = 30 * 60_000;
/** What changed is kept a moment later, so that a page that goes on by itself is kept once. */
const KEEPS_AFTER = 500;
export const PHONE: [number, number] = [390, 844];

/** What a session is to its browser. */
export interface Around {
  readonly session: string | null;
  readonly root: string;
  readonly handle: string | null;
  /** What the next message says so far. */
  readonly draft: string;
  /** What goes with it changed. */
  marked(): void;
  /** The model has something to show, or needs the owner. */
  shows(isUrgent: boolean): void;
}

/** One command of the model. */
interface Run {
  id: number;
  isStopped: boolean;
  stops: Set<() => void>;
}

/** A tab of the browser beside a session. */
export class Leaf {
  tab: Tab | null = null;
  /** The view that it is in, once it is there. */
  view: string | null = null;
  /** Whose pages its view shows: the project's, or those of one server of the session. */
  profile = "";
  /** Only the owner sees one that they opened, until they share it. */
  isShared: boolean;
  /** What the model asked the owner to do in it. */
  wish: string | null = null;
  hasCrashed = false;
  /** How the proxy calls that profile. */
  folder = "";
  /** The sites that the page wanted to load from and may not. */
  blocked: string[] = [];
  /** Where it was when its view was closed. */
  was = "";
  /** It has no view, and gets one when somebody looks at it or uses it. */
  isAsleep = false;
  /** What its page was called. */
  title = "";
  /** The owner sees it now. */
  isInView = false;
  /** When it was looked at or used last. */
  usedAt = Date.now();
  problem: string | null = null;
  /** What came of asking. */
  answers: ((isTaken: boolean) => void) | null = null;

  constructor(readonly id: string, isShared: boolean) {
    this.isShared = isShared;
  }
  get address() {
    const address = this.tab?.address;
    return address && address !== "about:blank" ? address : this.was;
  }
  get name() {
    return this.tab?.title || this.title || siteOf(this.address) || "New tab";
  }
}

/** The browser beside one session. The model drives it, and the owner sees it and can take it. */
export class Browser extends Store {
  readonly sites = new Sites();
  leaves: Leaf[] = [];
  /** The tab that the owner looks at. */
  shown: Leaf | null = null;
  /** The tab that the model's steps go to. */
  private driven: Leaf | null = null;
  readonly marks = new Marks(() => {
    this.changed();
    this.at.marked();
  });
  /** What the owner marks things on the page with, while they do. */
  tool: Tool | null = null;
  private last = 0;
  private runs = new Map<number, Run>();
  /** The run whose step is at work, which what a page wants belongs to. */
  private now: Run | null = null;
  private turn: Promise<unknown> = Promise.resolve();
  /** The sites that the owner went to, or allowed once. The proxy lets nothing nearby through that nobody named. */
  private been = new Set<string>();
  private admitted = "";

  constructor(private readonly at: Around, private readonly views: Views, private readonly server: () => Server) {
    super();
  }

  protected override changed() {
    super.changed();
    this.pins();
    this.keeps();
    if (!this.isUsed) {
      clearInterval(this.resting);
      this.resting = undefined;
    } else this.resting ??= setInterval(() => void this.rests(), 60_000);
  }

  // Resting, and being there again

  private resting: ReturnType<typeof setInterval> | undefined;
  /** The short names that were given in every tab. */
  private readonly given = { last: 0 };
  private recalling: Promise<void> | null = null;
  private isRecalled = false;
  private keeping: ReturnType<typeof setTimeout> | undefined;
  private kept = "";

  /** Whether a page is loaded, and not only remembered. */
  get isUsed() {
    return this.leaves.some((it) => it.tab);
  }

  /** Have the tabs again that the session had when the app was closed. */
  recalls(): Promise<void> {
    const { session } = this.at;
    if (!session) return Promise.resolve();
    return (this.recalling ??= this.server().ask("browser.tabs", { id: session }).then(({ tabs = [], names = 0, opened = 0 }) => {
      this.isRecalled = true;
      this.given.last = Math.max(this.given.last, names);
      const free = tabs.filter((it) => addressOf(it.address) && !this.leaves.some((one) => one.id === it.id)).slice(0, MOST_TABS - this.leaves.length);
      this.last = Math.max(this.last, opened);
      const all = free.map((it) => {
        const leaf = new Leaf(it.id, !!it.is_shared);
        Object.assign(leaf, { was: it.address, title: it.title ?? "", isAsleep: true });
        if (it.is_shown) this.shown ??= leaf;
        if (it.is_driven) this.driven ??= leaf;
        return leaf;
      });
      this.leaves = [...all, ...this.leaves];
      this.shown ??= all[0] ?? null;
      this.changed();
    }, () => {
      // Asked again with the next look at it.
      this.recalling = null;
    }));
  }

  /** Keep where the tabs are, for the next start of the app. */
  private keeps() {
    if (!this.isRecalled) return;
    this.keeping ??= setTimeout(() => {
      this.keeping = undefined;
      const { session } = this.at;
      if (!session) return;
      const tabs = this.leaves.filter((it) => it.address).map((it): Servo.BrowserTab => ({
        id: it.id, address: it.address, title: it.tab?.title || it.title, is_shared: it.isShared, is_driven: it === this.driven, is_shown: it === this.shown,
      }));
      const kept: Servo.BrowserTabs = { tabs, names: this.given.last, opened: this.last };
      const now = JSON.stringify(kept);
      if (now === this.kept) return;
      this.kept = now;
      this.server().ask("browser.keep", { id: session, kept }).catch(() => {
        this.kept = "";
      });
    }, KEEPS_AFTER);
  }

  /** Let the pages rest that nobody looked at or used for a while. */
  async rests(now = Date.now()) {
    await Promise.all(this.leaves.map(async (leaf) => {
      const { tab } = leaf;
      if (!tab) return;
      const isInUse = () => leaf.isInView || !!leaf.wish || leaf.hasCrashed || (!!this.now && leaf === this.driven)
        // The owner signs in, perhaps with something of another app.
        || (leaf.isShared && tab.holder === "owner");
      if (isInUse()) leaf.usedAt = now;
      const idle = now - leaf.usedAt;
      if (idle >= SLEEPS_AFTER && !(await tab.holdsWork())) {
        if (leaf.tab === tab && !isInUse()) this.sleeps(leaf, tab.address);
      } else if (idle >= FREEZES_AFTER) await tab.freezes();
    }));
  }

  private sleeps(leaf: Leaf, address: string) {
    leaf.title = leaf.tab?.title || leaf.title;
    leaf.was = address;
    this.shuts(leaf);
    leaf.tab = null;
    leaf.isAsleep = true;
    this.changed();
  }

  /** The owner sees a tab that was asleep. */
  async stirs(leaf: Leaf) {
    if (!leaf.isAsleep) return;
    await this.goes(leaf.was, leaf);
    // They only looked at it, so what the model had stays the model's.
    if (leaf.isShared) this.giveBack(leaf);
  }

  // Marking

  /** What the owner could mark is on `shown`. */
  get canMark() {
    const { shown } = this;
    return !!shown?.tab && !!shown.address && !shown.hasCrashed && !shown.problem && !shown.wish;
  }
  marksWith(tool: Tool | null) {
    this.tool = tool && this.canMark ? tool : null;
    this.changed();
  }

  /** Have each page show what was marked on it. */
  pins() {
    for (const leaf of this.leaves) {
      if (!leaf.tab) continue;
      const pins: Pin[] = this.marks.pins(leaf.address, this.at.draft);
      const now = JSON.stringify(pins);
      if (now === (this.pinned.get(leaf.tab) ?? "[]")) continue;
      this.pinned.set(leaf.tab, now);
      leaf.tab.pins(pins);
    }
  }
  private pinned = new WeakMap<Tab, string>();

  /** What on the open page can be called something with `typed` in it. */
  async named(typed: string): Promise<Mark[]> {
    const { shown } = this;
    if (!shown?.tab || !this.canMark) return [];
    const { address } = shown;
    const marked = typed ? [] : this.marks.of(this.at.draft).filter((it) => it.kind === "element" && it.address === address);
    const things = (await shown.tab.things(typed, 8)) ?? [];
    return this.marks.offer([...marked.flatMap((it) => it.thing ?? []), ...things.filter((it) => !marked.some((one) => one.thing?.selector === it.selector))], address);
  }

  // The session

  /** Let the commands of the session use it. */
  offer(handle: string) {
    this.server().callIn(handle, "browser.offer", {}, () => {});
  }

  knows(state: Servo.State) {
    if (!this.sites.knows(state)) return;
    // What is open may reach more now, or less.
    void this.admitAll();
    this.changed();
  }

  /** The session is not open any more, so nobody waits for what its commands do. */
  isLeft() {
    for (const id of [...this.runs.keys()]) this.cancel(id);
  }

  /** The proxy is another one, which knows none of the passwords. */
  wasLost() {
    this.isLeft();
    this.admitted = "";
    this.views.letGo(this);
    for (const it of this.leaves) {
      it.was = it.address;
      if (it.isAsleep) continue;
      this.shuts(it);
      it.tab = null;
    }
    this.changed();
  }

  /** The session is gone, and the browser with it. */
  end() {
    for (const it of [...this.leaves]) this.close(it);
    this.isLeft();
    this.views.letGo(this);
  }

  /** The proxy kept a page of the profile `folder` from a site. */
  wasRefused({ profile, site, why }: Servo.BrowserRefused) {
    for (const it of this.leaves) if (it.folder === profile && it.profile && why === "not_allowed" && !it.blocked.includes(site)) it.blocked = [...it.blocked, site];
    this.changed();
  }
  /** Let the pages of the tab's server load from the site that they wanted first, and send there what they hold. */
  async lets(leaf: Leaf) {
    const [site] = leaf.blocked;
    if (!site) return;
    leaf.blocked = leaf.blocked.slice(1);
    this.loads.set(leaf.profile, [...(this.loads.get(leaf.profile) ?? []), site]);
    await this.admitAll();
    await this.steps("reload");
  }
  /** What the pages of each server of the session may load from, beside that server. */
  private loads = new Map<string, string[]>();

  // The model's commands

  /** Drawing needs a window, which a test may not have. */
  covers = (shot: Shot): Promise<string> => covered(shot, "image/jpeg");

  run({ run: id, args, cwd }: Servo.RunBrowser): Promise<Servo.BrowserDone> {
    const run: Run = { id, isStopped: false, stops: new Set() };
    this.runs.set(id, run);
    const does = async (): Promise<Servo.BrowserDone> => {
      try {
        await this.recalls();
        const step = stepOf(args);
        // The owner may take as long as they want, and the next step says that they have it.
        if (step.do === "picture") {
          const { shot, said } = await this.inTurn(run, async () => (await this.driving()).shows(step));
          return { exit: 0, stdout: `${said}\n`, stderr: "", picture: await this.covers(shot) };
        }
        const said = step.do === "hand-over" ? await this.handOver(step.why, run) : await this.inTurn(run, () => this.does(step, cwd));
        return { exit: 0, stdout: `${said}\n`, stderr: "" };
      } catch (error) {
        const message = (error as Error).message.replace(/^\w/, (it) => it.toLowerCase());
        return { exit: error instanceof Misused ? 2 : 1, stdout: "", stderr: `error: ${message}\n` };
      } finally {
        this.runs.delete(id);
      }
    };
    return does();
  }

  cancel(id: number) {
    const run = this.runs.get(id);
    if (!run) return;
    run.isStopped = true;
    for (const stop of run.stops) stop();
  }

  /** One step after the other, as each says what the page is like after it. */
  private inTurn<T>(run: Run, act: () => Promise<T>): Promise<T> {
    const mine = this.turn.then(async () => {
      if (run.isStopped) throw new Failed("The command was stopped.");
      this.now = run;
      try {
        return await act();
      } finally {
        this.now = null;
      }
    });
    this.turn = mine.catch(() => {});
    return mine;
  }

  private async does(step: Step, cwd: string): Promise<string> {
    const run = this.now!;
    const isStopped = () => run.isStopped;
    if (step.do === "tabs") return this.list();
    if (step.do === "close") return this.closeFor(step.tab);
    if (step.do === "open") {
      const address = addressOf(step.address);
      if (!address) throw new Failed(`The browser opens only web pages, and not ${step.address.slice(0, 80)}.`);
      const isNew = step.isNew || !this.driven;
      const leaf = isNew ? this.adds(true) : this.driven!;
      this.driven = leaf;
      this.looksAt(leaf);
      try {
        const tab = await this.tabOf(leaf, address);
        const said = await tab.run({ ...step, address }, isStopped);
        return this.leaves.length > 1 ? `${said}\nThis is the tab ${leaf.id}.` : said;
      } catch (error) {
        // Nothing came of it, so no empty tab stays behind.
        if (isNew && !leaf.address && leaf.tab?.holder !== "owner") this.close(leaf);
        throw error;
      }
    }
    const tab = await this.driving();
    if (step.do === "upload") {
      const files = step.files.map((it) => (it.startsWith("/") ? it : `${cwd}/${it}`));
      return tab.run({ ...step, files }, isStopped);
    }
    return tab.run(step, isStopped);
  }

  /** The tab that the model uses. */
  private async driving(): Promise<Tab> {
    const leaf = this.driven;
    if (leaf?.isAsleep) {
      const { was } = leaf;
      try {
        await (await this.tabOf(leaf, was)).run({ do: "open", address: was, isNew: false }, () => !!this.now?.isStopped);
      } catch (error) {
        this.sleeps(leaf, was);
        throw error;
      }
    }
    if (leaf) leaf.usedAt = Date.now();
    await leaf?.tab?.wakes();
    if (!leaf?.tab) throw new Failed(leaf?.was ? `The page was closed when Servo started again. Open it once more: ${leaf.was}` : "No page is open. Open one with `browser open <address>`.");
    if (leaf.hasCrashed) throw new Failed("The page crashed. Load it again with `browser reload`.");
    return leaf.tab;
  }

  private list(): string {
    const all = this.leaves.filter((it) => it.isShared);
    if (!all.length) return "No page is open.";
    return all.map((it) => `${it.id}${it === this.driven ? " (this one)" : ""}: ${it.name} ${it.address}`).join("\n");
  }

  private closeFor(id: string | undefined): string {
    const leaf = id ? this.leaves.find((it) => it.isShared && it.id === id) : this.driven;
    if (!leaf) throw new Failed(id ? `There is no tab ${id}. \`browser tabs\` lists them.` : "No page is open.");
    if (leaf.tab?.holder === "owner") throw new Failed("The owner has this tab now.");
    this.close(leaf);
    return `Closed ${leaf.id}.${this.driven ? ` Now in ${this.list()}` : ""}`;
  }

  private async handOver(why: string, run: Run): Promise<string> {
    const leaf = this.driven;
    if (!leaf?.tab) throw new Failed("No page is open. Open the one that the owner should see first.");
    const { tab } = leaf;
    if (tab.holder !== "owner") {
      leaf.wish = why;
      this.shown = leaf;
      this.at.shows(true);
      this.changed();
      const isTaken = await new Promise<boolean>((done) => {
        leaf.answers = done;
        run.stops.add(() => done(false));
      });
      leaf.answers = null;
      leaf.wish = null;
      this.changed();
      if (run.isStopped) throw new Failed("The command was stopped.");
      if (!isTaken) throw new Failed("The owner said no.");
    }
    await Promise.race([tab.givenBack(), new Promise<void>((done) => run.stops.add(done))]);
    if (run.isStopped) throw new Failed("The command was stopped.");
    return `The owner gave it back.\nNow at ${leaf.address}`;
  }

  // Sites

  private rules(leaf: Leaf): Rules {
    return {
      isOwn: (address) => this.sites.own(address) !== null,
      isAllowed: (address) => this.sites.isAllowed(address),
      ask: (question) => this.asks(question),
      names: this.given,
      isElsewhere: (address) => this.profileOf(address) !== leaf.profile,
      elsewhere: async (address) => {
        // The owner went there, or the model may.
        await this.names(address);
        return this.profileOf(address) === leaf.profile ? null : this.opens(leaf, address);
      },
    };
  }

  private async asks(question: Question): Promise<Answer> {
    const { address } = question;
    const run = this.now;
    if (!run || !this.at.handle) {
      return { allow: false, reason: `the page went to ${siteOf(address)} by itself. Open it with \`browser open\` if you need it` };
    }
    const site = siteOf(address);
    const wants: Servo.GrantRequest =
      question.kind === "site" ? { type: "site", address, site }
      : question.kind === "eval" ? { type: "script", script: question.script, site }
      : { type: "upload", files: question.files, site };
    const answer = await this.server().askIn(this.at.handle, "browser.ask", { run: run.id, wants });
    if (answer.decision === "deny") return { allow: false, reason: answer.reason ?? "the owner said no" };
    if (question.kind === "site") await this.names(address);
    return { allow: true, once: answer.decision === "once", ...(answer.files?.length ? { files: answer.files } : {}) };
  }

  /** The server of the session that has its pages apart, or nothing for the project's. */
  private profileOf(address: string): string {
    return this.sites.own(address) ?? "";
  }

  private async names(address: string) {
    const site = siteOf(address);
    if (!site || this.sites.own(address) || this.been.has(site)) return;
    this.been.add(site);
    await this.admitAll();
  }

  private need(profile: string): Servo.AdmitBrowser {
    const { root: project, session } = this.at;
    const { sites } = this;
    const ports = sites.ports.map(({ port, pid }) => ({ port, pid }));
    return profile
      ? { project, session, server: profile, allow: this.loads.get(profile) ?? [], deny: sites.denied, ports: ports.filter((it) => profile === `localhost:${it.port}`) }
      : { project, allow: [...new Set([...sites.allowed, ...this.been])], deny: sites.denied };
  }

  /** Say what the open tabs may reach, when that changed. */
  private async admitAll() {
    const all = [...new Set(this.leaves.filter((it) => it.view).map((it) => it.profile))].map((it) => this.need(it));
    const now = JSON.stringify(all);
    if (now === this.admitted) return;
    this.admitted = now;
    await Promise.all(all.map((it) => this.views.admit(this, it))).catch(() => {
      this.admitted = "";
    });
  }

  // Tabs

  private adds(isShared: boolean): Leaf {
    if (this.leaves.length >= MOST_TABS) throw new Failed(`At most ${MOST_TABS} tabs are open at once. Close one first.`);
    const leaf = new Leaf(`t${(this.last += 1)}`, isShared);
    this.leaves = [...this.leaves, leaf];
    this.changed();
    return leaf;
  }

  /** Show what the model does, unless the owner is busy in another tab. */
  private looksAt(leaf: Leaf) {
    const { shown } = this;
    if (!shown || shown.isShared && shown.tab?.holder !== "owner" || !shown.address && !shown.isShared) this.shown = leaf;
    this.at.shows(false);
    this.changed();
  }

  /** Its view for the pages of `address`. One that it had is gone. */
  private async opens(leaf: Leaf, address: string): Promise<Wire> {
    const profile = this.profileOf(address);
    const admitted = await this.views.admit(this, this.need(profile));
    const { view, wire } = await this.views.open(admitted, {
      touched: () => leaf.view === view && this.touched(leaf),
      wants: (it) => leaf.view === view && this.wants(leaf, it),
      crashed: () => {
        if (leaf.view !== view) return;
        leaf.hasCrashed = true;
        this.changed();
      },
    });
    if (!this.leaves.includes(leaf)) {
      this.views.close(view);
      throw new Failed("The tab was closed.");
    }
    if (leaf.view) this.views.close(leaf.view);
    leaf.view = view;
    leaf.profile = profile;
    leaf.folder = admitted.profile;
    leaf.blocked = [];
    leaf.hasCrashed = false;
    this.changed();
    return wire;
  }

  private async tabOf(leaf: Leaf, address: string): Promise<Tab> {
    if (leaf.tab) return leaf.tab;
    const tab = new Tab(await this.opens(leaf, address), this.rules(leaf), () => this.changed());
    await tab.start();
    // Where it was stays its address until the new view is there too.
    leaf.tab = tab;
    leaf.isAsleep = false;
    leaf.usedAt = Date.now();
    return tab;
  }

  private wants(from: Leaf, address: string) {
    const isOwners = from.tab?.holder === "owner";
    if (!addressOf(address)) return;
    // The model hears of it with its step, and opens it when it wants to.
    if (!isOwners) return from.tab?.say(`The page wants a new tab for ${address.slice(0, 200)}`);
    void this.goes(address, this.plus(from.isShared));
  }

  private touched(leaf: Leaf) {
    if (leaf.isShared) this.take(leaf);
  }

  // The owner

  pick(leaf: Leaf) {
    this.shown = leaf;
    this.tool = null;
    this.changed();
  }

  /** A tab of the owner's own. */
  plus(isShared = false): Leaf | null {
    try {
      const leaf = this.adds(isShared);
      this.shown = leaf;
      this.changed();
      return leaf;
    } catch {
      return null;
    }
  }

  /** Go to what the owner typed. */
  async goes(typed: string, leaf: Leaf | null = this.shown ?? this.plus()) {
    if (!leaf) return;
    const address = addressOf(typed);
    leaf.problem = address ? null : "That is not an address";
    this.changed();
    if (!address) return;
    try {
      await this.names(address);
      const tab = await this.tabOf(leaf, address);
      const wrong = await tab.visit(address);
      if (wrong && !wrong.includes("ERR_ABORTED")) leaf.problem = `${siteOf(address)} did not open: ${wrong.replace("net::", "")}`;
    } catch (error) {
      leaf.problem = Problem.of(error).message;
    }
    this.changed();
  }

  async steps(to: "back" | "forward" | "reload") {
    const leaf = this.shown;
    if (!leaf?.tab) return leaf?.was ? this.goes(leaf.was, leaf) : undefined;
    leaf.hasCrashed = false;
    leaf.problem = null;
    await leaf.tab.walk(to).catch(() => {});
    this.changed();
  }

  take(leaf: Leaf) {
    leaf.tab?.take();
    leaf.answers?.(true);
    this.changed();
  }
  refuse(leaf: Leaf) {
    leaf.answers?.(false);
  }
  giveBack(leaf: Leaf) {
    leaf.tab?.giveBack();
    this.changed();
  }
  /** A message to the session gives everything back. */
  giveAllBack() {
    for (const it of this.leaves) if (it.isShared && it.tab?.holder === "owner" && !it.wish) this.giveBack(it);
  }
  /** Let the model see and use a tab that the owner opened. */
  share(leaf: Leaf) {
    leaf.isShared = true;
    this.driven = leaf;
    this.giveBack(leaf);
  }

  close(leaf: Leaf) {
    const at = this.leaves.indexOf(leaf);
    if (at < 0) return;
    this.leaves = this.leaves.filter((it) => it !== leaf);
    this.shuts(leaf);
    if (this.shown === leaf) this.shown = this.leaves[at] ?? this.leaves.at(-1) ?? null;
    if (this.driven === leaf) this.driven = this.leaves.findLast((it) => it.isShared) ?? null;
    this.changed();
  }
  private shuts(leaf: Leaf) {
    leaf.answers?.(false);
    leaf.tab?.end();
    if (leaf.view) this.views.close(leaf.view);
    leaf.view = null;
  }

  async flipPhone(leaf: Leaf) {
    await leaf.tab?.size(leaf.tab.sized ? null : PHONE).catch(() => {});
    this.changed();
  }

  /** Forget the cookies and sign-ins of the pages that the tab shows, and load it again. */
  async clears(leaf: Leaf) {
    await leaf.tab?.forget().catch(() => {});
    await this.steps("reload");
  }

  place(leaf: Leaf, place: { x: number; y: number; width: number; height: number; is_shown: boolean }) {
    if (leaf.isInView !== place.is_shown) leaf.usedAt = Date.now();
    leaf.isInView = place.is_shown;
    if (place.is_shown) void leaf.tab?.wakes();
    if (leaf.view) this.views.place(leaf.view, place);
  }
}
