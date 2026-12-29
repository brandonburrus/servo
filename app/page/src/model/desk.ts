import type * as Servo from "servo-protocol";
import { Conversation } from "./conversation";
import type { Host, StoreFile } from "./host";
import { Notices } from "./notices";
import type { Detail } from "./rows";
import { setHome } from "./seen";
import { type Listener, Problem, Server } from "./server";
import { type Lists, heldAs, listsOf, nameOf, rootOf } from "./sidebar";
import { Start } from "./start";
import { Store } from "./store";

/**
 * What the owner set up in the app: the workspaces that they opened here, and the sessions that were
 * started or continued here.
 */
export interface Own {
  roots: string[];
  sessions: string[];
  /** Whether sessions of a terminal are listed too, in these workspaces. */
  showsTerminal: boolean;
  closed: string[];
}

export const ownLists = (own: Own, row: Servo.SessionRow) =>
  own.roots.includes(rootOf(row)) && (own.showsTerminal || own.sessions.includes(row.id));

/** The workspaces, with what Servo knows of them. */
export const ownSpaces = (own: Own, known: Servo.Workspace[]): Servo.Workspace[] =>
  own.roots.map((root) => known.find((it) => it.root === root) ?? { name: nameOf(root), root });

const draftOfNew = (root: string) => `new:${root}`;
/** How many conversations stay in memory when nothing shows them. */
const MOST_KEPT = 6;

/** All that the app knows: the sessions there are, and those it has open. */
export class Desk extends Store implements Listener {
  readonly server: Server;
  readonly notices: Notices;
  lists: Lists = { waiting: [], groups: [] };
  /** Whether what the app kept is read. */
  isRead = false;
  isListed = false;
  problem: Problem | null = null;
  /** What the owner is asked before they can work, while they are asked it. */
  first: Start | null = null;
  /** Hears which project the first start ended in. */
  settled: (root: string) => void = () => {};
  own: Own = { roots: [], sessions: [], showsTerminal: false, closed: [] };

  private rows = new Map<string, Servo.SessionRow>();
  private workspaces: Servo.Workspace[] = [];
  private seen = new Map<string, number>();
  private whole = new Set<string>();
  private drafts: Record<string, string> = {};
  private saving = new Map<StoreFile, ReturnType<typeof setTimeout>>();
  private regrouping: ReturnType<typeof setTimeout> | null = null;
  private listing = 0;
  private holds = false;
  private detail: Detail = { commands: "command", folds: true };
  private conversations = new Map<string, Conversation>();
  private fresh = new Map<string, Conversation>();
  private commands = new Map<string, Servo.SlashState[]>();
  /** The conversation that was shown last is at the end. */
  private recent: Conversation[] = [];

  constructor(readonly host: Host) {
    super();
    this.server = new Server(host);
    this.server.listener = this;
    this.notices = new Notices(this, host);
  }

  async start() {
    const read = async <T>(file: StoreFile, or: T): Promise<T> => {
      try {
        return { ...or, ...(JSON.parse((await this.host.read(file)) ?? "{}") as T) };
      } catch {
        return or;
      }
    };
    this.drafts = await read("drafts", {});
    this.own = await read("workspaces", this.own);
    this.asksFirst();
    void this.notices.start();
    await this.server.start();
  }

  async leave() {
    this.notices.leave();
    await Promise.all([...this.saving.keys()].map((file) => this.save(file)));
    await this.server.leave();
  }

  // The first start

  /** Without any workspace there is nothing to show, so the owner chooses one. */
  private asksFirst() {
    if (!this.own.roots.length) this.first ??= new Start(this);
    this.isRead = true;
    this.changed();
  }

  /** Set up a provider for a session that needs one. */
  setUp(from: Conversation) {
    this.first ??= new Start(this, from);
    this.changed();
  }

  /** The setup is over: with the project at `root`, or for a session that waited, or it was left. */
  hasSetUp(root: string | null, from: Conversation | null) {
    this.first = null;
    if (root) this.settled(root);
    this.changed();
    if (from?.stage.is === "needs") from.again();
  }

  // What the app keeps

  private keep(file: StoreFile) {
    if (!this.saving.has(file)) this.saving.set(file, setTimeout(() => void this.save(file), 300));
  }

  private async save(file: StoreFile) {
    clearTimeout(this.saving.get(file));
    this.saving.delete(file);
    await this.host.write(file, JSON.stringify(file === "drafts" ? this.drafts : this.own));
  }

  draftOf = (key: string) => this.drafts[key] ?? "";

  keepDraft(key: string, text: string) {
    if (this.draftOf(key) === text) return;
    if (text) this.drafts[key] = text;
    else delete this.drafts[key];
    this.keep("drafts");
  }

  private owns(own: Partial<Own>) {
    this.own = { ...this.own, ...own };
    this.keep("workspaces");
    this.regroup();
  }

  // Listing

  isReady() {
    if (this.server.state.is === "ready") setHome(this.server.state.welcome.home);
    this.notices.takeOver();
    void this.list();
    this.readSettings();
    for (const it of this.recent) {
      if (it.viewers > 0) it.look();
      // What was on its way is sent again, in the same words and once.
      it.pump();
    }
  }

  lost() {
    this.listing += 1;
    for (const it of this.recent) it.wasLost();
  }

  /** Read what the owner set for apps, which they may have changed since. */
  readSettings() {
    this.server.call("config.app", {}, (it) => {
      // An older Servo has none.
      if (it instanceof Problem) return;
      this.detail = {
        commands: it.bash_verbosity, folds: it.transcript_verbosity !== "full",
      };
      for (const one of this.recent) one.transcript.detail = this.detail;
    });
  }

  /** The owner changed Servo's settings here, so what is open takes them over, after its turn if it works. */
  takeSettings() {
    this.readSettings();
    for (const one of this.recent)
      if (one.handle) this.server.callIn(one.handle, "apply", {}, () => {});
    this.changes += 1;
    this.changed();
  }
  /** Counts how often the settings changed, for what was read from them. */
  changes = 0;

  private async list() {
    const mine = (this.listing += 1);
    try {
      const spaces = this.server.ask("workspaces.list", {});
      spaces.catch(() => {});
      const running = (await this.server.ask("sessions.watch", {})).sessions;
      const all = new Map<string, Servo.SessionRow>();
      let after: string | null = null;
      do {
        const page: Servo.SessionList = await this.server.ask("sessions.list", { after });
        if (mine !== this.listing) return;
        for (const row of page.sessions) all.set(row.id, row);
        after = page.more ? (page.sessions.at(-1)?.id ?? null) : null;
        // The first page is what the owner looks at, so it doesn't wait.
        if (!this.isListed && after !== null) {
          this.rows = new Map([...this.rows, ...all]);
          this.regroup();
        }
      } while (after !== null);
      const { workspaces } = await spaces;
      if (mine !== this.listing) return;
      this.rows = all;
      for (const row of running) this.put(row);
      this.workspaces = workspaces;
      this.problem = null;
      this.isListed = true;
      this.regroup();
    } catch (error) {
      const problem = Problem.of(error);
      if (problem.code === "gone" || mine !== this.listing) return;
      this.problem = problem;
      this.changed();
    }
  }

  /** Whether the row is known. One that is not has to be listed. */
  private put(running: Servo.RunningRow): boolean {
    const row = this.rows.get(running.id);
    if (!row) return false;
    this.rows.set(running.id, {
      ...row, running: running.running, title: running.title ?? row.title ?? null, cwd: running.cwd,
      root: running.root ?? row.root ?? null,
    });
    return true;
  }

  private sessionsChanged(change: Servo.SessionsChanged) {
    const isAllKnown = change.changed.map((it) => this.put(it)).every(Boolean);
    for (const id of change.removed) {
      const row = this.rows.get(id);
      if (!row) continue;
      // It was used until now.
      const since = row.running?.since ?? "";
      const updated_at = row.updated_at > since ? row.updated_at : since;
      this.rows.set(id, { ...row, updated_at, running: null });
    }
    if (isAllKnown) this.regroupSoon();
    else void this.list();
    for (const row of change.changed) {
      const shown = this.conversations.get(row.id);
      if (!shown) continue;
      if (row.title) shown.named(row.title);
      // It was started elsewhere, such as in a terminal.
      if (shown.viewers > 0 && shown.stage.is === "stored") shown.look();
    }
  }

  private regroupSoon() {
    this.regrouping ??= setTimeout(() => this.regroup(), 100);
  }

  private regroup() {
    if (this.regrouping) clearTimeout(this.regrouping);
    this.regrouping = null;
    const inView = new Set<string>();
    for (const [id, it] of this.conversations) if (it.viewers > 0) inView.add(id);
    const next = listsOf(
      [...this.rows.values()].filter((row) => ownLists(this.own, row)),
      ownSpaces(this.own, this.workspaces),
      {
        seen: this.seen, inView, whole: this.whole,
        held: this.holds ? new Set(this.lists.waiting.map((it) => it.id)) : undefined,
      },
    );
    this.lists = this.holds ? heldAs(next, this.lists) : next;
    this.changed();
    this.notices.look();
  }

  /** While the pointer is over the sidebar, nothing in it moves. */
  holdOrder(holds: boolean) {
    if (this.holds === holds) return;
    this.holds = holds;
    if (!holds) this.regroup();
  }

  toggleWhole(root: string) {
    if (!this.whole.delete(root)) this.whole.add(root);
    this.regroup();
  }
  isWhole = (root: string) => this.whole.has(root);

  isOpen = (root: string) => !this.own.closed.includes(root);
  toggleOpen(root: string) {
    const { closed } = this.own;
    this.owns({
      closed: this.isOpen(root) ? [...closed, root] : closed.filter((it) => it !== root),
    });
  }

  toggleTerminal() {
    this.owns({ showsTerminal: !this.own.showsTerminal });
  }

  get all() {
    return [...this.rows.values()];
  }
  row = (id: string) => this.rows.get(id);
  isOwn = (row: Servo.SessionRow) => ownLists(this.own, row);
  /** Whether this window shows the session. */
  isShown = (id: string) => (this.conversations.get(id)?.viewers ?? 0) > 0;
  /** Whether the app counts as one of those that have the session open. */
  hasOpen = (id: string) => this.conversations.get(id)?.handle != null;

  isRunning = (id: string) => this.rows.get(id)?.running != null;
  nameOf = (root: string) => this.workspaces.find((it) => it.root === root)?.name ?? nameOf(root);

  /** Take a folder that the owner chose. It gives back the project it belongs to. */
  async add(folder: string): Promise<string> {
    const { root } = await this.server.ask("folders.open", { path: folder });
    if (!this.own.roots.includes(root)) this.owns({ roots: [...this.own.roots, root] });
    return root;
  }

  /** Take a workspace out of the sidebar. Nothing of it is deleted. */
  remove(root: string) {
    this.owns({ roots: this.own.roots.filter((it) => it !== root) });
    this.asksFirst();
  }

  /** The session goes on here, so it is the app's from now on, wherever it was started. */
  takes(id: string) {
    if (this.own.sessions.includes(id)) return;
    this.own = { ...this.own, sessions: [...this.own.sessions, id] };
    this.keep("workspaces");
    this.regroupSoon();
  }

  // Conversations

  conversation(id: string): Conversation | null {
    const known = this.conversations.get(id);
    if (known) return known;
    const row = this.rows.get(id);
    if (!row) return null;
    const it = Conversation.stored(row, this);
    this.conversations.set(id, it);
    return it;
  }

  /** Do what a command does in the app itself, or have Servo run it. The window sets this. */
  runs = (at: Conversation, name: string, args: string) => void at.slash.run(name, args);
  /** Show the session that `at` goes on in. */
  shown: (next: Conversation, at: Conversation) => void = () => {};

  /** The session that a command changes to, once it is open. */
  async switches(at: Conversation, to: Servo.SwitchTo): Promise<Conversation> {
    let next: Conversation | null | undefined;
    if (to.type === "stored") {
      const find = () => [...this.rows.keys()].find((id) => id.startsWith(to.id));
      if (!find()) await this.list();
      const id = find();
      next = id ? this.conversation(id) : null;
    } else {
      const cwd = to.cwd ?? at.cwd;
      const { root } = cwd === at.cwd ? at : await this.server.ask("folders.open", { path: cwd });
      next = Conversation.begun(root, cwd, to.worktree ?? null, this);
    }
    if (!next) throw new Problem("That session is not there any more");
    await next.open();
    if (next.session) this.takes(next.session);
    this.shown(next, at);
    void this.list();
    return next;
  }

  /** The session that is being written for the project at `root`. */
  newConversation(root: string): Conversation {
    const known = this.fresh.get(root);
    if (known?.isNew) return known;
    const it = Conversation.fresh(root, this);
    this.fresh.set(root, it);
    return it;
  }

  shows(it: Conversation) {
    it.viewers += 1;
    it.transcript.detail = this.detail;
    this.recent = [...this.recent.filter((one) => one !== it), it];
    it.look();
    this.sees(it);
  }

  leaves(it: Conversation) {
    it.viewers -= 1;
    this.sees(it);
    it.closeIfIdle();
    const left = this.recent.filter(
      (one) => one.viewers === 0 && one.stage.is !== "open" && one.stage.is !== "opening" && !one.holdsFiles,
    );
    for (const old of left.slice(0, -MOST_KEPT)) {
      this.recent = this.recent.filter((one) => one !== old);
      if (old.session) this.conversations.delete(old.session);
    }
  }

  private sees(it: Conversation) {
    if (!it.session) return;
    this.seen.set(it.session, Date.now());
    this.regroupSoon();
    this.views();
  }

  /** Tell each open session whether the owner has it in view, which decides if they are to be told of it. */
  views() {
    for (const [id, it] of this.conversations) it.isInView(this.notices.sees(id));
  }

  /** Do something in a session that the owner is not in front of. */
  async within<T>(id: string, run: (handle: string) => Promise<T>): Promise<T> {
    const open = this.conversations.get(id)?.handle;
    if (open) return run(open);
    const opening = await this.server.ask("sessions.open", { id, as: "preview" });
    if (!("opened" in opening)) throw new Problem("Open the session first");
    const { handle } = opening.opened;
    try {
      return await run(handle);
    } finally {
      this.server.call("sessions.close", { handle }, () => {});
    }
  }

  opened(it: Conversation, id: string) {
    if (it.session === null) {
      for (const [root, one] of this.fresh) if (one === it) this.fresh.delete(root);
      this.takes(id);
      it.moves(id, null);
      it.forgetMove();
    }
    this.conversations.set(id, it);
  }

  moved(it: Conversation, from: string | null, to: string) {
    if (from && this.conversations.get(from) === it) this.conversations.delete(from);
    this.conversations.set(to, it);
    if (from && this.own.sessions.includes(from)) this.takes(to);
  }

  /** What can be run in it. Before it is open, that is what its project had last. */
  commandsFor = (it: Conversation) => it.commands ?? this.commands.get(it.root) ?? null;
  learns(root: string, commands: Servo.SlashState[]) {
    this.commands.set(root, commands);
  }

  draftKey = (it: Conversation) => it.session ?? draftOfNew(it.root);

  private as = (handle: string) => [...this.conversations.values()].find((it) => it.handle === handle);

  asked(method: string, params: unknown, answer: (reply: object | Problem) => void): boolean {
    if (!method.startsWith("session.")) return false;
    const { handle, params: asked } = params as Servo.InSession<unknown>;
    return this.as(handle)?.asked(method.slice("session.".length), asked, answer) ?? false;
  }

  told(method: string, params: unknown) {
    const { as } = this;
    if (method.startsWith("session.")) {
      const { handle, params: said } = params as Servo.InSession<unknown>;
      return as(handle)?.told(method.slice("session.".length), said);
    }
    switch (method) {
      case "sessions.changed": return this.sessionsChanged(params as Servo.SessionsChanged);
      case "sessions.moved": {
        const moved = params as Servo.SessionMoved;
        return as(moved.handle)?.wasMoved(moved);
      }
      case "sessions.ended": {
        const ended = params as Servo.SessionEnded;
        return as(ended.handle)?.hasEnded(ended);
      }
      case "workspaces.changed":
        return this.server.call("workspaces.list", {}, (it) => {
          if (it instanceof Problem) return;
          this.workspaces = it.workspaces;
          this.regroup();
        });
      // The app asks for none of the others yet.
      default:
    }
  }

  // Quitting

  /** The sessions that work and that only this app shows. */
  get working(): { id: string; name: string }[] {
    return [...this.rows.values()]
      .filter((row) => {
        const now = row.running;
        if (!now || now.state === "idle") return false;
        const isOpenHere = this.conversations.get(row.id)?.handle != null;
        return (isOpenHere || ownLists(this.own, row)) && now.surfaces <= (isOpenHere ? 1 : 0);
      })
      .map((row) => ({ id: row.id, name: row.title ?? "New session" }))
      .sort((a, b) => a.name.localeCompare(b.name));
  }

  async stop(ids: string[]) {
    await Promise.allSettled(ids.map((id) => this.server.ask("sessions.stop", { id })));
  }
}
