import type * as Servo from "servo-protocol";
import type { Conversation } from "./conversation";
import type { Desk } from "./desk";
import type { OwnApp } from "./host";
import { Problem } from "./server";
import { Store } from "./store";
import type { Follower, Terminal } from "./terminals";

/** Where a project has the scripts that it shares from here. */
export const SHARED = ".servo/scripts.json";

/** Something that the owner can run in a project. */
export interface Script {
  id: string;
  name: string;
  command: string;
  /** What it does, or the command. */
  does: string;
  /** The file of the project that names it. One that was added here has none. */
  from: string | null;
  /** The folder that it runs in, from the top of the project on. */
  folder: string;
  /** Whether everybody has one that was added here, or only the owner. */
  isShared?: boolean;
}

/** What the owner has for one project, on this computer alone. */
interface OfProject {
  pins?: string[];
  own?: { name: string; command: string }[];
  /** The one that ran last. */
  last?: string;
}
/** What the app keeps about scripts and other apps. */
export interface KeptLaunch {
  projects?: Record<string, OfProject>;
  /** The app that a folder was opened in last, and those that the owner added, by their paths. */
  app?: string;
  apps?: string[];
}

/** What is the same in every session. */
export class Launcher extends Store {
  kept: KeptLaunch = {};
  /** The apps of this computer that open a folder. `null` until they were looked for. */
  apps: OwnApp[] | null = null;
  private looking: Promise<void> | null = null;

  constructor(private readonly desk: Pick<Desk, "host" | "manage">, private readonly keep: () => void) {
    super();
  }

  load(kept: KeptLaunch) {
    this.kept = kept;
    this.changed();
  }
  private keeps(change: KeptLaunch) {
    this.kept = { ...this.kept, ...change };
    this.keep();
    this.changed();
  }
  of = (root: string): OfProject => this.kept.projects?.[root] ?? {};
  set(root: string, change: OfProject) {
    this.keeps({ projects: { ...this.kept.projects, [root]: { ...this.of(root), ...change } } });
  }

  /** Whether folders can be opened in other apps here. */
  get canOpen() {
    return !!this.desk.host.apps;
  }
  /** The app that was used last, as long as it is there. */
  get last() {
    return this.apps?.find((it) => it.path === this.kept.app) ?? null;
  }
  /** Look for the apps. They are read once, and again when their menu opens. */
  look(again = false): Promise<void> {
    const { apps } = this.desk.host;
    if (!apps || (this.apps && !again)) return Promise.resolve();
    return (this.looking ??= apps.list(this.kept.apps ?? []).then((found) => {
      this.apps = found;
      this.changed();
    }, () => {}).finally(() => (this.looking = null)));
  }
  opens(app: OwnApp, folder: string) {
    this.keeps({ app: app.path });
    this.open(app.path, folder);
  }
  /** The Finder is not remembered, as it is no app to work in. */
  shows = (folder: string) => this.open("Finder", folder);
  private open(app: string, folder: string) {
    this.desk.host.apps!.open(app, folder).catch((error: unknown) => this.desk.manage.tell(Problem.of(error).message));
  }
  /** Have the owner choose an app, and open `folder` in it. */
  async adds(folder: string) {
    const app = await this.desk.host.apps!.choose();
    if (!app) return;
    this.keeps({ apps: [...(this.kept.apps ?? []).filter((it) => it !== app.path), app.path] });
    if (!this.apps?.some((it) => it.path === app.path)) this.apps = [...(this.apps ?? []), app];
    this.opens(app, folder);
  }
}

/** So long after the first words of a server that say where it is, all of them are there, in milliseconds. */
const SETTLES = 100;
/** How long to wait between two looks at whether it answers: at first, and at most. */
const LOOKS = [250, 3_000] as const;
/** A server that does not answer so long after it said where it is has no page to open. */
const GIVES_UP = 120_000;
/** One that goes on so long after Control-C is asked again. */
const ASKS_AGAIN = 4_000;
/** So much of what was printed can still have the start of an address in it. */
const TAIL = 2_000;
/** So much is kept while an address settles. */
const MOST = 64_000;

/** One script that runs or ran, in the terminal that it has. */
export class Run implements Follower {
  is: "starting" | "running" | "done" | "failed" = "starting";
  code: number | null = null;
  /** Where its server is, once that answers. */
  address: string | null = null;
  /** The owner ended it, so that it did not fail. */
  isStopped = false;
  private said = "";
  private readonly text = new TextDecoder();
  private settling: ReturnType<typeof setTimeout> | undefined;
  private isSought = true;

  constructor(readonly script: Script, readonly terminal: Terminal, private readonly heard: (is: "changed" | "gone") => void, private readonly found: (address: string) => void) {}

  get isLive() {
    return this.is === "starting" || this.is === "running";
  }
  begins() {
    // The owner went on to something else there.
    if (this.is !== "starting") return this.leaves();
    this.is = "running";
    this.heard("changed");
  }
  ends(code: number | null) {
    if (!this.isLive) return;
    clearTimeout(this.settling);
    // That is how a shell says that it was Control-C.
    if (this.isStopped || code === 130) return this.leaves();
    this.is = code ? "failed" : "done";
    this.code = code;
    this.heard("changed");
  }
  leaves() {
    clearTimeout(this.settling);
    this.terminal.follower = null;
    this.heard("gone");
  }
  shows(bytes: Uint8Array) {
    if (this.is !== "running" || !this.isSought) return;
    if (this.said.length < MOST) this.said += this.text.decode(bytes, { stream: true });
    if (this.settling !== undefined) return;
    if (!addressIn(this.said)) return void (this.said = this.said.slice(-TAIL));
    this.settling = setTimeout(() => {
      const address = addressIn(this.said);
      if (!address || this.is !== "running") return;
      this.isSought = false;
      this.said = "";
      this.found(address);
    }, SETTLES);
  }
  isAt(address: string) {
    this.address = address;
    this.heard("changed");
  }
}

/** The address of a server on this computer that a program printed first, as a browser takes it. */
export function addressIn(said: string): string | null {
  const plain = said.replace(/\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b\[[\d;?]*[ -/]*[@-~]/g, "");
  const found = /\bhttps?:\/\/(localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\])(:\d{1,5})?(?![\w:@-]|\.\w)(\/[^\s"'<>\\)\]}]*)?/.exec(plain);
  if (!found) return null;
  const [all, host] = found;
  // Those stand for every address of this computer.
  const own = host === "0.0.0.0" || host === "[::]" ? all.replace(host, "localhost") : all;
  return own.replace(/[.,;:]+$/, "");
}
/** An address as it is said: without what each one begins with. */
export const spokenAddress = (address: string) => address.replace(/^https?:\/\//, "").replace(/\/$/, "");

/** The scripts of the project that a session works in, and those that run beside it. */
export class Launch extends Store {
  /** What the files of the project name. `null` until they were read. */
  private found: Servo.Script[] | null = null;
  problem: Problem | null = null;
  /** The top of the folder that it works in: a worktree, or the project itself. */
  place: string | null = null;
  runs = new Map<string, Run>();
  /** The menu that is open: the scripts, or the other apps. */
  open: "scripts" | "apps" | null = null;
  /** The dialog for one that is added here, or changed. */
  dialog: Script | null = null;
  /** Whether other apps get the worktree, or the project's own folder. */
  isTree = true;
  private reading = 0;
  /** The folder that it was read for. */
  private readFor: string | null = null;
  /** The terminal that each script had last. */
  private readonly had = new Map<string, Terminal>();

  constructor(private readonly at: Conversation, private readonly desk: Desk) {
    super();
  }
  get launcher() {
    return this.desk.launcher;
  }
  /** Whether there are scripts at all: in a project, where a terminal of the owner's can run them. */
  get isThere() {
    return !this.at.isChat && !!this.at.terminals;
  }
  private get own() {
    return this.launcher.of(this.at.root);
  }
  get isRead() {
    return this.found !== null || this.problem !== null;
  }

  get scripts(): Script[] {
    const own = (this.own.own ?? []).map(({ name, command }): Script => ({ id: `own ${name}`, name, command, does: command, from: null, folder: "", isShared: false }));
    const found = (this.found ?? []).map(({ name, command, does, file, folder = "" }): Script =>
      ({ id: `${file} ${name}`, name, command, does, from: file === SHARED ? null : file, folder, ...(file === SHARED ? { isShared: true } : {}) }));
    return [...own, ...found];
  }
  get pins(): string[] {
    return this.own.pins ?? [];
  }
  /** What the button runs: the last one, or before that the first that is pinned. */
  get chosen(): Script | null {
    const { scripts } = this;
    const of = (id: string | undefined) => scripts.find((it) => it.id === id);
    return of(this.own.last) ?? this.pins.map(of).find(Boolean) ?? null;
  }

  /** What a press of the button does. */
  get verb(): string {
    const { chosen } = this;
    return chosen ? `${this.isLive(chosen.id) ? "Stop" : "Run"} ${chosen.name}` : "Run a script…";
  }

  async read() {
    if (!this.isThere) return;
    const mine = (this.reading += 1);
    if (this.readFor !== this.at.cwd) {
      // Nothing of the folder before may run in this one, or be written there.
      this.readFor = this.at.cwd;
      this.found = this.place = this.problem = null;
      this.changed();
    }
    try {
      const { root } = (await this.at.branches.read()) ?? { root: this.at.cwd };
      const { scripts } = await this.desk.server.ask("scripts.list", { root });
      if (mine !== this.reading) return;
      this.place = root;
      this.found = scripts;
      this.problem = null;
    } catch (error) {
      if (mine !== this.reading) return;
      const problem = Problem.of(error);
      if (problem.code !== "gone") this.problem = problem;
    }
    this.changed();
  }

  shows(menu: "scripts" | "apps" | null) {
    this.open = menu;
    if (menu === "scripts") void this.read();
    if (menu === "apps") void this.launcher.look(true);
    this.changed();
  }
  asks(script: Script | null) {
    this.open = null;
    this.dialog = script;
    this.changed();
  }
  pin(id: string) {
    const { pins } = this;
    this.launcher.set(this.at.root, { pins: pins.includes(id) ? pins.filter((it) => it !== id) : [...pins, id] });
    this.changed();
  }

  // Running

  runOf = (terminal: Terminal) => [...this.runs.values()].find((run) => run.terminal === terminal);
  isLive = (id: string) => this.runs.get(id)?.isLive ?? false;

  /** Run or stop the one that the button has, or show all of them. */
  press() {
    const { chosen } = this;
    if (!chosen) return this.shows(this.open ? null : "scripts");
    if (this.isLive(chosen.id)) this.stop(chosen.id);
    else this.start(chosen);
  }

  start(script: Script) {
    const { terminals } = this.at;
    const top = this.place ?? this.at.cwd;
    if (!terminals || this.isLive(script.id)) return;
    const folder = script.folder ? `${top}/${script.folder}` : top;
    const before = this.had.get(script.id);
    if (before?.isClean && before.folder === folder && terminals.all.includes(before)) terminals.pick(before);
    else {
      terminals.plus(folder);
      terminals.shown!.rename(script.name);
    }
    const terminal = terminals.shown!;
    const run: Run = new Run(script, terminal, (is) => {
      if (this.runs.get(script.id) !== run) return;
      if (is === "gone") this.runs.delete(script.id);
      this.changed();
    }, (address) => void this.waitsFor(run, address));
    terminal.follower = run;
    this.had.set(script.id, terminal);
    this.runs.set(script.id, run);
    this.open = null;
    this.launcher.set(this.at.root, { last: script.id });
    terminal.runsNow(script.command);
    this.at.showPanel(true, "Terminal");
    this.changed();
  }

  /** Open the page of a server once it has one, if the owner still looks at what it prints. */
  private async waitsFor(run: Run, address: string) {
    const until = Date.now() + GIVES_UP;
    for (let wait: number = LOOKS[0]; run.is === "running" && Date.now() < until; wait = Math.min(wait * 2, LOOKS[1])) {
      const { answers, page } = await this.desk.server.ask("scripts.try", { address }).catch(() => ({ answers: false, page: false }));
      if (run.is !== "running") return;
      if (answers) {
        run.isAt(address);
        const isSeen = this.at.viewers > 0 && this.at.isPanelOpen && this.at.panelTab === "Terminal" && this.at.terminals?.shown === run.terminal;
        if (page && isSeen && this.at.browser) this.opens(address);
        return;
      }
      await new Promise((done) => setTimeout(done, wait));
    }
  }

  stop(id: string) {
    const run = this.runs.get(id);
    if (!run?.isLive) return;
    run.isStopped = true;
    const isBegun = run.is === "running";
    run.terminal.stops();
    if (!isBegun) return run.leaves();
    setTimeout(() => run.is === "running" && this.runs.get(id) === run && run.terminal.write("\x03"), ASKS_AGAIN);
  }
  page(id: string) {
    const address = this.runs.get(id)?.address;
    if (!address) return;
    this.open = null;
    this.changed();
    this.opens(address);
  }
  private opens(address: string) {
    const { browser } = this.at;
    if (!browser) return this.desk.host.openLink(address);
    this.at.showPanel(true, "Browser");
    const { origin } = new URL(address);
    const known = browser.leaves.find((it) => it.address.startsWith(`${origin}/`));
    if (known) browser.pick(known);
    void browser.goes(address, known ?? browser.plus());
  }
  /** Show what it prints. */
  log(id: string) {
    const run = this.runs.get(id);
    if (!run) return;
    this.open = null;
    this.at.terminals!.pick(run.terminal);
    this.at.showPanel(true, "Terminal");
    this.changed();
  }
  /** Put the question why it failed in the message field, with what it printed. */
  asksWhy(script: Script) {
    const said = this.runs.get(script.id)?.terminal.drawn?.last;
    this.at.puts(`Find out why “${script.name}” fails, and fix it`);
    if (said) this.at.attachText(said);
    this.at.toField?.();
  }

  // The ones that are added here

  /** Keep `script` in place of `was`. It fails with a [`Problem`] when it can't. */
  async keeps(script: Script, was: Script | null) {
    const name = script.name.trim();
    const command = script.command.trim();
    const { root } = this.at;
    const own = this.own.own ?? [];
    const wasOwn = was && !was.isShared ? was.name : null;
    if (!script.isShared && own.some((it) => it.name === name && it.name !== wasOwn)) throw new Problem(`There is a script called ${name} already`);
    const next = { name, command };
    if (script.isShared || was?.isShared) {
      await this.desk.server.ask("scripts.set", {
        root: this.place ?? this.at.cwd, was: was?.isShared ? was.name : null, script: script.isShared ? next : null,
      });
      await this.read();
    }
    const id = script.isShared ? `${SHARED} ${name}` : `own ${name}`;
    // How the one before went says nothing about this one.
    if (was) this.runs.get(was.id)?.leaves();
    const moved = (it: string) => (it === was?.id ? id : it);
    this.launcher.set(root, {
      own: script.isShared ? own.filter((it) => it.name !== wasOwn)
        : wasOwn === null ? [...own, next] : own.map((it) => (it.name === wasOwn ? next : it)),
      pins: this.pins.map(moved), ...(this.own.last ? { last: moved(this.own.last) } : {}),
    });
    this.dialog = null;
    this.changed();
  }
  async drops(script: Script) {
    if (script.isShared) {
      await this.desk.server.ask("scripts.set", { root: this.place ?? this.at.cwd, was: script.name });
      await this.read();
    }
    this.launcher.set(this.at.root, {
      own: (this.own.own ?? []).filter((it) => script.isShared || it.name !== script.name), pins: this.pins.filter((it) => it !== script.id),
    });
    this.dialog = null;
    this.changed();
  }

  // Other apps

  /** Whether it works in a worktree, apart from the project's own folder. */
  get hasTree() {
    return !!this.place && this.place !== this.at.root;
  }
  get folder() {
    return this.isTree ? (this.place ?? this.at.cwd) : this.at.root;
  }
  /** Open the folder in the app that was used last, or show all of them. */
  async opensIn() {
    if (!this.launcher.canOpen || this.at.isChat) return;
    await this.launcher.look();
    const { last } = this.launcher;
    if (last) this.launcher.opens(last, this.folder);
    else this.shows("apps");
  }
  inTree(is: boolean) {
    this.isTree = is;
    this.changed();
  }
}
export const fresh = (): Script => ({ id: "", name: "", command: "", does: "", from: null, folder: "", isShared: false });
