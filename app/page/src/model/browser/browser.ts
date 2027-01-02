import type * as Servo from "servo-protocol";
import { Problem, type Server } from "../server";
import { type Shot, covered } from "../pictures";
import { Store } from "../store";
import type { Wire } from "./cdp";
import { type Mark, Marks, type Pin, type Tool } from "./marks";
import { siteOf } from "./reading";
import { ASKED_FOR, type Download, LARGEST, Writing, nameOf } from "./downloads";
import { Sites, addressOf } from "./sites";
import { Misused, type Step, stepOf } from "./step";
import { type Answer, Failed, type Question, type Rules, Tab } from "./tab";
import type { Views, Wanted } from "./views";
import { sized } from "../words";

const MOST_TABS = 8;
/** A tab that nobody looks at or uses for so long stops, and after so long it is closed until somebody does. */
const FREEZES_AFTER = 5 * 60_000;
const SLEEPS_AFTER = 30 * 60_000;
/** What changed is kept a moment later, so that a page that goes on by itself is kept once. */
const KEEPS_AFTER = 500;
/** So long after Chromium said that a page gives a file it says which. */
const FILE_WITHIN = 3000;
const ABORTED_FOR = 150;
export const PHONE: [number, number] = [390, 844];

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

/** What a session is to its browser. */
export interface Around {
  readonly session: string | null;
  readonly root: string;
  readonly handle: string | null;
  /** What the next message says so far. */
  readonly draft: string;
  /** What goes with it changed. */
  marked(): void;
  /** The model opened its first page, or needs the owner. */
  shows(isUrgent: boolean): void;
}

/** One command of the model. */
interface Run {
  id: number;
  isStopped: boolean;
  stops: Set<() => void>;
  /** The files that pages gave meanwhile, each with what is said of it. */
  files: Promise<string>[];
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
  /** The file that its page gave last. */
  download: Download | null = null;
  readonly writing = new Writing();
  /** Says whether the owner wants the file that the page gave by itself. */
  wantsFile: ((isWanted: boolean) => void) | null = null;
  /** The owner's own files come one after the other. */
  getting: Promise<void> = Promise.resolve();
  /** The one that the owner stopped last. */
  stopped = 0;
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
  /** What the model opened first, as it was then. */
  first: { leaf: Leaf; address: string; name: string; icon: Blob | null } | null = null;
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
    const { first } = this;
    // Its icon comes a moment after the page.
    if (first && !first.icon && siteOf(first.leaf.address) === siteOf(first.address)) first.icon = first.leaf.tab?.icon ?? null;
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
        || (leaf.isShared && tab.holder === "owner")
        // The file would stop with its page.
        || leaf.download?.is === "asks" || leaf.download?.is === "loading";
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

  // The settings

  /** The owner took back that Servo may open `site` for the project, whose pages are in `folder`. */
  forgets(site: string, project: string, folder: string) {
    if (this.at.root !== project && !this.leaves.some((it) => it.folder === folder)) return;
    this.sites.forgets(site);
    this.been.delete(site);
    void this.admitAll();
    this.changed();
  }
  /** What the pages in `folder` saved is deleted, so they begin again elsewhere once somebody looks at them. */
  restarts(folder: string) {
    for (const it of this.leaves) if (it.view && it.folder === folder) this.sleeps(it, it.address);
    this.admitted = "";
  }
  /** What `host` saved in `folder` is deleted, which its open pages show only once they load again. */
  reloads(folder: string, host: string) {
    for (const { folder: own, address, tab } of this.leaves) {
      if (own !== folder || !tab || !siteOf(address)) continue;
      const { hostname } = new URL(address);
      if (hostname === host || hostname.endsWith(`.${host}`)) void tab.walk("reload").catch(() => {});
    }
  }

  /** The owner turned the browser off. Its tabs come back with it. */
  isOff() {
    const { handle } = this.at;
    this.isLeft();
    for (const it of this.leaves) {
      if (it.view) this.sleeps(it, it.address);
      it.answers?.(false);
    }
    this.views.letGo(this);
    if (handle) this.server().callIn(handle, "browser.offer", { is_withdrawn: true }, () => {});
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
    const run: Run = { id, isStopped: false, stops: new Set(), files: [] };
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
      const wasUsed = this.leaves.some((it) => it.isShared && it.address);
      const leaf = isNew ? this.adds(true) : this.driven!;
      this.driven = leaf;
      this.looksAt(leaf);
      try {
        const tab = await this.tabOf(leaf, address);
        const said = await this.withFiles(run, tab, () => tab.run({ ...step, address }, isStopped));
        if (!this.first && !wasUsed && leaf.address) {
          this.first = { leaf, address: leaf.address, name: leaf.name, icon: null };
          this.at.shows(false);
        }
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
      return this.withFiles(run, tab, () => tab.run({ ...step, files }, isStopped));
    }
    return this.withFiles(run, tab, () => tab.run(step, isStopped));
  }

  // Downloads

  /** Do a step, and wait for the files that the page gives because of it. */
  private async withFiles(run: Run, tab: Tab, act: () => Promise<string>): Promise<string> {
    const before = tab.files;
    const did = await act().then((said) => ({ said }), (problem: Error) => ({ problem }));
    // An address that is a file fails right before Chromium says that there is one.
    if ("problem" in did && did.problem.message.includes("ERR_ABORTED")) await sleep(ABORTED_FOR);
    // It says so a moment before it says which.
    for (const until = Date.now() + FILE_WITHIN; run.files.length < tab.files - before && Date.now() < until; ) await sleep(20);
    if (!run.files.length) {
      if ("problem" in did) throw did.problem;
      return did.said;
    }
    const all = await Promise.allSettled(run.files);
    const wrong = all.flatMap((it) => (it.status === "rejected" ? [(it.reason as Error).message] : []));
    // An address that is a file opens no page, so that the step failed says nothing.
    const said = [...all.flatMap((it) => (it.status === "fulfilled" ? [it.value] : [])), ..."said" in did ? [did.said] : []];
    if (wrong.length) throw new Failed([...wrong, ...said].join("\n"));
    return said.join("\n");
  }

  /** A page wants to give a file. In the model's tab only a step of the model can ask for one. */
  private gives(leaf: Leaf, view: string, wanted: Wanted) {
    const run = this.now;
    const { tab } = leaf;
    if (tab && (!leaf.isShared || tab.holder === "owner")) return this.givesOwner(leaf, tab, view, wanted);
    if (!run || run.isStopped || !tab || leaf !== this.driven) {
      this.views.take(view, wanted.id, false);
      if (tab?.holder === "servo") tab.say(`The page wanted to give the file ${JSON.stringify(nameOf(wanted))} by itself, and did not`);
      return;
    }
    // One question after the other.
    const before = run.files.at(-1) ?? Promise.resolve("");
    const file = before.catch(() => "").then(() => this.takes(leaf, tab, view, wanted, run));
    file.catch(() => {});
    run.files.push(file);
  }

  private async takes(leaf: Leaf, tab: Tab, view: string, wanted: Wanted, run: Run): Promise<string> {
    const name = nameOf(wanted);
    const { id, address, size } = wanted;
    const stop = () => this.views.take(view, id, false);
    const shows = (it: Partial<Download> | null) => {
      leaf.download = it && { id, name, size, got: 0, is: "loading", ...leaf.download?.id === id ? leaf.download : {}, ...it };
      this.changed();
    };
    const tooLarge = () => {
      shows({ is: "large" });
      return new Failed(`${JSON.stringify(name)} is larger than ${sized(LARGEST)}, so it was not downloaded.`);
    };
    if ((size ?? 0) > LARGEST) {
      stop();
      throw tooLarge();
    }
    run.stops.add(stop);
    const answer = await tab.asksFor(this.asks({ kind: "download", address, name, size }, run)).catch((error: unknown) => {
      stop();
      throw error;
    });
    if (!answer.allow || run.isStopped) {
      stop();
      throw new Failed(answer.allow ? "The command was stopped." : `${JSON.stringify(name)} was not downloaded: ${answer.reason}`);
    }
    shows({});
    let isLarge = false;
    const written = leaf.writing.follow(id, (it) => {
      if (isLarge) return;
      isLarge = it.got > LARGEST;
      if (isLarge) stop();
      else shows({ got: it.got, size: it.size ?? size });
    });
    this.views.take(view, id, true);
    const file = await written;
    if (isLarge) throw tooLarge();
    const { session } = this.at;
    if (!file || !session) {
      shows(null);
      throw new Failed(run.isStopped ? "The command was stopped." : `${JSON.stringify(name)} was not downloaded: the download was stopped`);
    }
    try {
      const { path } = await this.server().ask("browser.take", { id: session, file, name });
      shows({ is: "done", path, size: leaf.download?.got ?? size });
      return `Downloaded ${JSON.stringify(name)}, ${sized(leaf.download?.got ?? 0)}, to ${path}`;
    } catch (error) {
      shows(null);
      throw error;
    }
  }

  /** A page gives a file while the owner has it. One that comes by itself is asked about, and only one at a time. */
  private givesOwner(leaf: Leaf, tab: Tab, view: string, wanted: Wanted) {
    const isAskedFor = tab.wasTouched(ASKED_FOR);
    const { is } = leaf.download ?? {};
    if (!isAskedFor && (is === "asks" || is === "loading")) return this.views.take(view, wanted.id, false);
    // What they want now goes before what nobody asked for.
    if (isAskedFor) leaf.wantsFile?.(false);
    leaf.getting = leaf.getting.then(() => this.gets(leaf, view, wanted, isAskedFor)).catch(() => {});
  }

  /** Have a file for the owner. The model is not told of it. */
  private async gets(leaf: Leaf, view: string, wanted: Wanted, isAskedFor: boolean) {
    const { id, size } = wanted;
    const name = nameOf(wanted);
    const shows = (it: Partial<Download> | null) => {
      leaf.download = it && { id, name, size, got: 0, is: "loading", isOwners: true, ...leaf.download?.id === id ? leaf.download : {}, ...it };
      this.changed();
    };
    if (!isAskedFor) {
      if (leaf.view !== view) return;
      const isWanted = await new Promise<boolean>((done) => {
        leaf.wantsFile = done;
        shows({ is: "asks" });
      });
      leaf.wantsFile = null;
      if (!isWanted) {
        this.views.take(view, id, false);
        return shows(null);
      }
    }
    if (leaf.view !== view) return;
    shows({ is: "loading" });
    const written = leaf.writing.follow(id, (it) => shows({ got: it.got, size: it.size ?? size }));
    this.views.take(view, id, true);
    const file = await written;
    if (!file) return shows(leaf.stopped === id ? null : { is: "failed", why: "The download stopped" });
    try {
      const { path } = await this.server().ask("browser.take", { file, name });
      shows({ is: "done", path, size: leaf.download?.got || size });
    } catch (error) {
      shows({ is: "failed", why: Problem.of(error).message });
    }
  }

  /** The owner stops what is loading, or has seen how it ended. */
  dropsDownload(leaf: Leaf) {
    const { download, view } = leaf;
    if (download?.is === "asks") return leaf.wantsFile?.(false);
    if (download?.is === "loading" && view) {
      leaf.stopped = download.id;
      return this.views.take(view, download.id, false);
    }
    leaf.download = null;
    this.changed();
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
      isInView: () => leaf.isInView,
      isElsewhere: (address) => this.profileOf(address) !== leaf.profile,
      elsewhere: async (address) => {
        // Where the owner or the model went is let through already, and what a page leads to is not for that.
        return this.profileOf(address) === leaf.profile ? null : this.opens(leaf, address);
      },
    };
  }

  private async asks(question: Question, run = this.now): Promise<Answer> {
    const { address } = question;
    if (!run || !this.at.handle) {
      return { allow: false, reason: `the page went to ${siteOf(address)} by itself. Open it with \`browser open\` if you need it` };
    }
    const site = siteOf(address);
    const wants: Servo.GrantRequest =
      question.kind === "site" ? { type: "site", address, site }
      : question.kind === "eval" ? { type: "script", script: question.script, site }
      : question.kind === "download" ? { type: "download", address, name: question.name, site, ...(question.size === null ? {} : { size: question.size }) }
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
    this.changed();
  }

  /** Its view for the pages of `address`. One that it had is gone. */
  private async opens(leaf: Leaf, address: string): Promise<Wire> {
    const profile = this.profileOf(address);
    const admitted = await this.views.admit(this, this.need(profile));
    const { view, wire } = await this.views.open(admitted, {
      touched: () => leaf.view === view && this.touched(leaf),
      wants: (address, isByClick) => leaf.view === view && this.wants(leaf, address, isByClick),
      gives: (it) => (leaf.view === view ? this.gives(leaf, view, it) : this.views.take(view, it.id, false)),
      writes: (it) => leaf.view === view && leaf.writing.hears(it),
      crashed: () => {
        if (leaf.view !== view) return;
        leaf.hasCrashed = true;
        this.changed();
      },
      closed: () => leaf.view === view && this.close(leaf),
    });
    if (!this.leaves.includes(leaf)) {
      this.views.close(view);
      throw new Failed("The tab was closed.");
    }
    leaf.wantsFile?.(false);
    leaf.writing.end();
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

  private wants(from: Leaf, address: string, isByClick: boolean) {
    const isOwners = from.tab?.holder === "owner" && isByClick;
    if (!addressOf(address)) return;
    // The model hears of it with its step, and opens it when it wants to.
    if (!isOwners) return from.tab?.say(`The page wants a new tab for ${address.slice(0, 200)}`);
    void this.goes(address, this.plus(from.isShared), false);
  }

  private touched(leaf: Leaf) {
    leaf.tab?.touch();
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

  /** Go to what the owner typed, or where a page leads after their click, which lets no more through. */
  async goes(typed: string, leaf: Leaf | null = this.shown ?? this.plus(), isTyped = true) {
    if (!leaf) return;
    const address = addressOf(typed);
    leaf.problem = address ? null : "That is not an address";
    this.changed();
    if (!address) return;
    try {
      if (isTyped) await this.names(address);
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
    leaf.wantsFile?.(false);
    leaf.writing.end();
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
