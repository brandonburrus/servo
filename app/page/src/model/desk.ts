import type * as Servo from "servo-protocol";
import { Attention } from "./attention";
import { Automations } from "./automations";
import type { Browser } from "./browser/browser";
import { Views } from "./browser/views";
import { Conversation } from "./conversation";
import { Dictation } from "./dictation";
import { Edits } from "./edits";
import type { KeptPanel, KeptTabs } from "./files";
import { commandOf } from "./commands";
import { Flows } from "./flows";
import { Listed } from "./listed";
import { Memories } from "./memories";
import { Reflection } from "./reflection";
import type { Host, StoreFile } from "./host";
import { Notices } from "./notices";
import { Prompts } from "./prompts";
import { Pulls } from "./pulls";
import type { Detail } from "./rows";
import { setHome } from "./seen";
import { type Listener, Problem, Server, within } from "./server";
import { CHATS, CHATS_SPACE, type Item, type Lists, FOOT, type FootPage, NO_CHATS, VIEW, type Own, type View, byUse, heldAs, isAgent, itemOf, listsOf, nameOf, ownLists, ownSpaces, rootOf, wordsOf } from "./sidebar";
import { Manage } from "./manage";
import { Start } from "./start";
import { Store } from "./store";
import type { Terminal } from "./terminals";

/** A session that `/handoff` began, and when. `words` is what was typed for it, once that is known. */
export interface Handoff {
  id: string;
  title: string;
  at: string;
  words: string;
}

/** What stands for the section with the projects among those that are closed. A project has a whole path. */
export const PROJECTS = "projects";

/** The open files of so many sessions are kept. */
const TABS_OF = 300;
const draftOfNew = (root: string) => `new:${root}`;
/** How many conversations stay in memory when nothing shows them. */
const MOST_KEPT = 6;
/** So long saving the owner's files may hold up the end of the app, in milliseconds. */
const SAVES = 5000;
const A_MINUTE = 60_000;

/** All that the app knows: the sessions there are, and those it has open. */
export class Desk extends Store implements Listener {
  readonly server: Server;
  readonly notices: Notices;
  readonly prompts: Prompts;
  readonly dictation: Dictation;
  /** What the owner does with sessions beside working in them. */
  readonly manage: Manage;
  /** What starts by itself. */
  readonly automations: Automations;
  readonly attention: Attention;
  readonly flows: Flows;
  readonly reflection: Reflection;
  readonly memories: Memories;
  /** The browser of the app, where it has one. */
  readonly views: Views | null;
  lists: Lists = { waiting: [], pinned: [], chats: NO_CHATS, groups: [], sections: [] };
  /** Whether what the app kept is read. */
  isRead = false;
  isListed = false;
  problem: Problem | null = null;
  /** What the owner is asked before they can work, while they are asked it. */
  first: Start | null = null;
  /** The folders that the app was asked to open and has not yet, as by `servo app`. */
  handed: string[] = [];
  /** Hears which project the first start ended in, or `CHATS`. */
  settled: (root: string) => void = () => {};
  own: Own = { roots: [], sessions: [], closed: [] };
  /** Whether sessions of a terminal are listed too, as the settings say. */
  showsTerminal = false;

  /** Whose sign-in reaches GitHub, once Servo has said so. */
  github: Servo.GitHubStanding | null = null;
  private repositories = new Map<string, Pulls>();
  private rows = new Map<string, Servo.SessionRow>();
  private workspaces: Servo.Workspace[] = [];
  private seen = new Map<string, number>();
  /** The models that were found in each folder the last time. */
  readonly offers = new Map<string, Servo.ModelOffers>();
  private whole = new Set<string>();
  private drafts: Record<string, string> = {};
  /** What the owner typed into files of a project and did not save. */
  readonly edits = new Edits(() => this.server, () => this.keep("edits"));
  /** The open files of each session, the one that was changed last at the end. */
  private tabs: Record<string, KeptPanel> = {};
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
  /** Those with a message that has not reached Servo. One that never opened is in no other list. */
  private unsent = new Set<Conversation>();
  /** Every one there is, shown or not. */
  private get everyone() {
    return new Set([...this.conversations.values(), ...this.fresh.values(), ...this.recent, ...this.unsent]);
  }

  readonly listed: Listed;

  constructor(readonly host: Host) {
    super();
    this.server = new Server(host);
    this.server.listener = this;
    this.notices = new Notices(this, host);
    this.prompts = new Prompts(this.server);
    this.manage = new Manage(this);
    this.dictation = new Dictation(this.server, host, (text) => this.manage.tell(text));
    this.automations = new Automations(this.server, (text, session) =>
      this.manage.tell(text, session ? { name: "Open", does: () => { this.manage.hush(); this.manage.opens(session); } } : undefined));
    this.attention = new Attention(() => this.server, this.host.updates);
    this.flows = new Flows(this.server, () => this.own.roots);
    this.reflection = new Reflection(this.server, () => this.own.roots, () => this.manage, () => this.takeSettings());
    this.memories = new Memories(this.server, () => this.own.roots, () => this.manage);
    this.listed = new Listed(this.server, () => this.changed());
    this.views = host.chromium ? new Views(host.chromium, () => this.server) : null;
  }

  /** Whether there is nothing to show yet: no sessions, no first start, and no reason why. */
  get isLoading() {
    return !this.first && this.server.state.is !== "failed" && !(this.isRead && (this.isListed || this.problem));
  }

  /** Wait until there is something to show, or a reason why not. */
  loaded(): Promise<void> {
    return new Promise((done) => {
      if (!this.isLoading) return done();
      const leave = this.subscribe(() => {
        if (this.isLoading) return;
        leave();
        done();
      });
    });
  }

  async start() {
    const read = async <T>(file: StoreFile, or: T): Promise<T> => {
      try {
        return { ...or, ...(JSON.parse((await this.host.read(file)) ?? "{}") as T) };
      } catch {
        return or;
      }
    };
    // All at once, since the window has nothing to show until then.
    const [drafts, edits, tabs, own, look] = await Promise.all([
      read("drafts", {}), read("edits", {}), read("tabs", {}), read("workspaces", this.own),
      this.host.look((it) => {
        this.withTerminal(!!it.terminal);
        this.withBrowser(it.browser !== false);
      }),
    ]);
    this.drafts = drafts;
    this.edits.load(edits);
    // Once there were only the files, by themselves.
    this.tabs = Object.fromEntries(Object.entries(tabs as Record<string, KeptPanel | KeptTabs>).map(([id, it]) => [id, "root" in it ? { files: it } : it]));
    this.own = own;
    this.showsTerminal = look.terminal ?? false;
    this.withBrowser(look.browser !== false);
    this.dictation.isKnown = !!look.hears;
    await this.readHanded();
    this.asksFirst();
    void this.notices.start();
    await this.server.start();
  }

  /** Whether sessions have a browser. */
  hasBrowser = true;
  private withBrowser(is: boolean) {
    if (is === this.hasBrowser) return;
    this.hasBrowser = is;
    for (const it of this.conversations.values()) it.hasBrowser(is);
    this.lends();
  }
  /** Have sessions that the app does not have open know whether it opens them for a command of their browser. */
  private lends() {
    if (this.server.state.is !== "ready" || !this.views) return;
    // An older Servo knows no such call, and only open sessions have a browser.
    this.server.call("browser.lend", { on: this.hasBrowser }, () => {});
  }
  get browsers(): Browser[] {
    return [...this.conversations.values()].flatMap((it) => it.browser ?? []);
  }

  async readHanded() {
    const more = await this.host.opened?.().catch(() => []);
    if (!more?.length) return;
    this.hands(more);
  }
  /** Start in `folders`, as soon as the app can. */
  hands(folders: string[]) {
    this.handed.push(...folders);
    this.changed();
  }

  async leave() {
    this.notices.leave();
    clearInterval(this.sweep);
    // What could not be saved is kept with the rest, for the next start.
    await within(SAVES, this.edits.save());
    await this.saveAll();
    await this.server.leave();
    // A message that was not sent comes back as a draft meanwhile.
    await this.saveAll();
  }

  // The first start

  /** Without any workspace or chat there is nothing to show, so the owner chooses. */
  private asksFirst() {
    if (!this.own.roots.length && !this.own.chats) this.first ??= new Start(this);
    this.isRead = true;
    this.changed();
  }

  /** Whether a model was looked for since the app started. The owner can leave the question. */
  private hasLooked = false;
  /** With workspaces and no model, such as after the config was cleared, only the model is set up. */
  private async asksModel() {
    if (this.hasLooked) return;
    const found = await this.server.ask("providers.list", {}).catch(() => null);
    if (!found || this.hasLooked) return;
    this.hasLooked = true;
    if (!found.needs_setup) return;
    this.first ??= new Start(this, "model");
    this.changed();
  }

  /** Set up a provider for a session that needs one. */
  setUp(from: Conversation) {
    this.first ??= new Start(this, from);
    this.changed();
  }

  /** The setup is over: with the project at `root` or with `CHATS`, or for a session that waited, or it was left. */
  hasSetUp(root: string | null, from: Conversation | null) {
    this.first = null;
    if (root === CHATS) this.owns({ chats: true });
    if (root) this.settled(root);
    this.changed();
    if (from?.stage.is === "needs") from.again();
  }

  // What the app keeps

  /** Write what is not written yet. A host that keeps it in the page does so before this returns. */
  saveAll() {
    return Promise.all([...this.saving.keys()].map((file) => this.save(file)));
  }

  private keep(file: StoreFile) {
    if (!this.saving.has(file)) this.saving.set(file, setTimeout(() => void this.save(file), 300));
  }

  private async save(file: StoreFile) {
    clearTimeout(this.saving.get(file));
    this.saving.delete(file);
    const writes = () => this.host.write(file, JSON.stringify({ drafts: this.drafts, edits: this.edits.unsaved, tabs: this.tabs, workspaces: this.own }[file]));
    // Two at once could end the other way around, with the older one kept.
    const now = this.writing.get(file)?.then(writes) ?? writes();
    const over = now.catch(() => {}).then(() => {
      if (this.writing.get(file) === over) this.writing.delete(file);
    });
    this.writing.set(file, over);
    await now;
  }
  private writing = new Map<StoreFile, Promise<void>>();

  tabsOf = (session: string): KeptPanel => this.tabs[session] ?? {};

  /** Keep what `change` says, and the rest as it is. Null forgets all of it. */
  keepTabs(session: string, change: { [Part in keyof KeptPanel]: KeptPanel[Part] | null } | null) {
    const was = this.tabsOf(session);
    const all = Object.entries({ ...was, ...change }).filter(([, it]) => it);
    const tabs = change && all.length ? (Object.fromEntries(all) as KeptPanel) : null;
    if (JSON.stringify(was) === JSON.stringify(tabs ?? {})) return;
    const { [session]: _, ...others } = this.tabs;
    this.tabs = Object.fromEntries([...Object.entries(others), ...(tabs ? [[session, tabs] as const] : [])].slice(-TABS_OF));
    this.keep("tabs");
  }

  draftOf = (key: string) => this.drafts[key] ?? "";

  keepDraft(key: string, text: string) {
    if (this.draftOf(key) === text) return;
    // The sidebar marks a session that has one.
    const isNews = !this.draftOf(key).trim() !== !text.trim();
    if (text) this.drafts[key] = text;
    else delete this.drafts[key];
    this.keep("drafts");
    if (isNews) this.changed();
  }

  /** Another tab of the same browser changed what is kept for all of them. */
  sharesOwn(own: Own) {
    this.own = own;
    this.regroup();
  }

  private owns(own: Partial<Own>) {
    this.own = { ...this.own, ...own };
    this.keep("workspaces");
    this.regroup();
  }

  // Listing

  isReady() {
    if (this.server.state.is === "ready") setHome(this.server.state.welcome.user_home ?? "");
    this.notices.takeOver();
    this.lends();
    // The owner chose these before. Servo only knows those that a session worked in.
    // Their pull requests are asked for once each is known.
    for (const path of this.own.roots) this.server.call("folders.open", { path }, () => this.pullsOf(path).readBranches(true));
    this.prompts.read();
    this.dictation.read();
    this.readGitHub();
    void this.list();
    this.readSettings();
    this.readWidgets();
    void this.automations.read();
    this.attention.begin();
    this.sweeps();
    for (const it of this.everyone) {
      if (it.viewers > 0) it.look();
      // What was on its way is sent again, in the same words and once.
      it.pump();
    }
  }

  lost() {
    this.listing += 1;
    clearInterval(this.sweep);
    this.dictation.lost();
    // Also the ones that nobody looks at. What was open has no handle any more, and the next Servo gives the same ones again.
    for (const it of this.everyone) it.wasLost();
  }

  /** Read what the owner set for apps, which they may have changed since. */
  /** Whether any widget is on. Sessions in view are open then, since widgets only run in those. */
  hasWidgets = false;
  readWidgets() {
    this.server.call("widgets.list", {}, (it) => {
      this.hasWidgets = !(it instanceof Problem) && it.unavailable == null && it.widgets.some((one) => one.state === "on");
      for (const one of this.recent) one.opensForBeside();
    });
  }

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
    this.readWidgets();
    this.readGitHub();
    this.dictation.read();
    for (const one of this.conversations.values())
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
      const model = this.asksModel();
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
      // No session is shown first and then the question, unless the answer takes long.
      await Promise.race([model, new Promise((done) => setTimeout(done, 500))]);
      if (mine !== this.listing) return;
      // The archived ones are listed apart, when the owner wants to see them.
      for (const row of this.rows.values()) if (row.archived && !all.has(row.id)) all.set(row.id, row);
      for (const row of all.values()) row.title = this.titleNow(row);
      const before = this.rows;
      this.rows = all;
      for (const row of running) this.put(row);
      // All that this listing saw is not told as a change any more. The first one comes with the first reading.
      if (this.isListed) this.readsAfter(before);
      // One may have been named while it was read.
      for (const it of this.conversations.values()) if (it.handle && it.title) this.marksTitle(it);
      for (const it of this.conversations.values()) this.startedFrom(it);
      for (const id of this.conversations.keys()) this.follows(id);
      this.workspaces = workspaces;
      this.problem = null;
      this.isListed = true;
      this.regroup();
      if (this.view.archived) void this.listArchived();
    } catch (error) {
      const problem = Problem.of(error);
      if (problem.code === "gone" || mine !== this.listing) return;
      this.problem = problem;
      this.changed();
    }
  }

  private async listArchived() {
    const all = new Map<string, Servo.SessionRow>();
    let after: string | null = null;
    try {
      do {
        const page: Servo.SessionList = await this.server.ask("sessions.list", { after, archived: true });
        for (const row of page.sessions) all.set(row.id, row);
        after = page.more ? (page.sessions.at(-1)?.id ?? null) : null;
      } while (after !== null);
    } catch {
      // They are listed again with the others.
      return;
    }
    for (const row of [...this.rows.values()]) if (row.archived && !all.has(row.id)) this.rows.delete(row.id);
    for (const [id, row] of all) if (!this.rows.get(id)?.running) this.rows.set(id, row);
    this.regroup();
  }

  /** Have Servo write down which pull request a session was started from, now that it is stored. */
  private startedFrom(it: Conversation) {
    const { session: id, fromPull: branch } = it;
    const row = id && this.rows.get(id);
    if (!row || !branch) return;
    if (row.worked?.includes(branch)) return void (it.fromPull = null);
    // Its row shows it at once. It is said again with the next list when that did not work.
    this.rows.set(id, { ...row, worked: [branch, ...(row.worked ?? [])] });
    this.server.call("sessions.started_from", { id, branch }, () => {});
  }

  /** Whether the row is known. One that is not has to be listed. */
  private put(running: Servo.RunningRow): boolean {
    const row = this.rows.get(running.id);
    if (!row) return false;
    // An open session says its new name about a second before the list has it.
    const open = this.conversations.get(running.id);
    this.rows.set(running.id, {
      ...row, running: running.running, title: (open?.handle ? open.title : null) ?? this.titleNow(running) ?? row.title ?? null, cwd: running.cwd,
      root: running.root ?? row.root ?? null, worked: running.worked ?? [], chat: !!running.chat,
      // Going on in one brings it back, and what it came to before is no news any more.
      archived: false, ended: null,
    });
    this.follows(running.id);
    return true;
  }

  /** The names that sessions got here, for as long as Servo's lists can still say the one from before. */
  private renamed = new Map<string, { was: string; is: string; until: number }>();
  private renames({ id, title: was }: Servo.SessionRow, is: string | null | undefined) {
    if (was && is && was !== is) this.renamed.set(id, { was, is, until: Date.now() + 5_000 });
  }
  /** What a list calls it, or its newer name. An open session tells that itself, and one that was just closed can't. */
  private titleNow({ id, title = null }: { id: string; title?: string | null }): string | null {
    const it = this.renamed.get(id);
    return it && it.was === title && Date.now() < it.until ? it.is : title;
  }

  /** Another window can have made the chat `id` a project. */
  private follows(id: string) {
    const [it, row] = [this.conversations.get(id), this.rows.get(id)];
    if (it?.isChat && row && !row.chat) it.becomes(rootOf(row), row.cwd);
  }

  private sessionsChanged(change: Servo.SessionsChanged) {
    const before = new Map(this.rows);
    // One can end before the list had it, such as a short one of a terminal. The list sees that then,
    // and whether a chat ended because another window made it a project.
    const isAllKnown = change.changed.map((it) => this.put(it)).every(Boolean) && change.removed.every((id) => this.rows.has(id) && !this.rows.get(id)!.chat);
    for (const id of change.removed) {
      const row = this.rows.get(id);
      if (!row) continue;
      // It was used until now.
      const since = row.running?.since ?? "";
      const updated_at = row.updated_at > since ? row.updated_at : since;
      // What it came to is told until the owner has seen it.
      const event = row.running?.event;
      const isSeen = !event || Date.parse(event.at) <= (this.seen.get(id) ?? -Infinity) || this.isShown(id);
      this.rows.set(id, { ...row, updated_at, running: null, ended: isSeen ? null : event });
    }
    const chats = change.removed.filter((id) => this.rows.get(id)?.chat);
    const wanting = change.changed.filter((it) => it.running.wants_browser).map((it) => it.id);
    const opens = () => wanting.forEach((id) => this.conversation(id)?.opensForBrowser());
    if (isAllKnown) this.regroupSoon();
    else void this.list().then(() => { this.looksAgain(chats); opens(); });
    opens();
    this.readsAfter(before);
    // A run that began, ended, or asks changes what its automation says.
    if ([...change.changed.map((it) => it.id), ...change.removed].some((id) => this.rows.get(id)?.source === "automation")) this.automations.touch();
    for (const row of change.changed) {
      const shown = this.conversations.get(row.id);
      if (!shown) continue;
      const title = this.titleNow(row);
      if (title && !(shown.handle && shown.title)) shown.named(title);
      // It was started elsewhere, such as in a terminal.
      if (shown.viewers > 0 && shown.stage.is === "stored") shown.look();
    }
  }

  /**
   * List again while an ended chat of `ids` still counts as one. Another window stops a chat before it
   * makes it a project, so a list in between has it as it was, and nothing tells of the move after that.
   */
  private looksAgain(ids: string[], waits = [1_000, 2_000, 4_000, 8_000]) {
    const left = ids.filter((id) => this.rows.get(id)?.chat && !this.rows.get(id)!.running);
    const [wait, ...others] = waits;
    if (!left.length || wait === undefined) return;
    setTimeout(() => void this.list().then(() => this.looksAgain(left, others)), wait);
  }

  /** Read the pull requests of each project where a turn is over since `before`. It may have opened one, or changed one. */
  private readsAfter(before: ReadonlyMap<string, Servo.SessionRow>) {
    const isOver = (row: Servo.SessionRow) => !!row.worked?.length && row.running?.state === "idle" && before.get(row.id)?.running?.state !== "idle";
    const roots = new Set([...this.rows.values()].filter(isOver).map(rootOf));
    for (const root of roots) if (root !== CHATS) this.pullsOf(root).readBranches(true, true);
  }

  /** An open session has another name. */
  named(it: Conversation) {
    if (this.marksTitle(it)) this.regroup();
  }
  private marksTitle(it: Conversation): boolean {
    const row = it.session && this.rows.get(it.session);
    if (!row || row.title === it.title) return false;
    this.renames(row, it.title);
    this.rows.set(row.id, { ...row, title: it.title });
    return true;
  }

  private regroupSoon() {
    this.regrouping ??= setTimeout(() => this.regroup(), 100);
  }

  private regroup() {
    if (this.regrouping) clearTimeout(this.regrouping);
    this.regrouping = null;
    const next = listsOf(
      [...this.rows.values()].filter(this.isOwn),
      ownSpaces(this.own, this.workspaces),
      {
        ...this.known, view: this.view, whole: this.whole, sought: this.sought,
        held: this.holds ? new Set(this.lists.waiting.map((it) => it.id)) : undefined,
      },
    );
    this.lists = this.holds ? heldAs(next, this.lists) : next;
    this.changed();
    this.notices.look();
  }

  private get known() {
    const inView = new Set([...this.conversations.keys()].filter(this.isShown));
    return { seen: this.seen, inView, own: new Set(this.own.sessions), pullOf: this.pullIn };
  }

  /** How the sidebar is. */
  get view(): View {
    return { ...VIEW, ...this.own.view };
  }
  arrange(change: Partial<View>) {
    this.owns({ view: { ...this.own.view, ...change } });
    if (change.archived) void this.listArchived();
  }

  /** What is typed into the search of the sidebar, which then has only what fits. */
  sought = "";
  get isSought() {
    return wordsOf(this.sought).length > 0;
  }
  seek(text: string) {
    this.sought = text;
    // The owner asked for another list, so it doesn't wait for the pointer to leave.
    const { holds } = this;
    this.holds = false;
    this.regroup();
    this.holds = holds;
  }

  /** Whether `page` has a row at the bottom of the sidebar. */
  isInFoot = (page: FootPage) => this.own.foot?.includes(page) ?? false;
  /** Give it one, or put it back into the menu. */
  toggleFoot(page: FootPage) {
    this.owns({ foot: FOOT.filter((it) => this.isInFoot(it) !== (it === page)) });
  }

  /** Every session that the app shows, the latest first, whatever the sidebar is filtered by. */
  items(): Item[] {
    const { known, view } = this;
    return [...this.rows.values()]
      .filter((row) => !isAgent(row) && this.isOwn(row) && (!row.archived || view.archived))
      .map((row) => itemOf(row, known)).sort(byUse);
  }
  item(id: string): Item | null {
    const row = this.rows.get(id);
    return row ? itemOf(row, this.known) : null;
  }
  row = (id: string) => this.rows.get(id);
  handedOffFrom(id: string): Handoff[] {
    const all = [...this.rows.values()].filter((it) => it.handed_off_from === id);
    return all.sort((a, b) => a.created_at.localeCompare(b.created_at))
      .map((it) => ({ id: it.id, title: itemOf(it, this.known).name, at: it.created_at, words: this.wordsFor(it) }));
  }
  /** What was typed after `/handoff` for the session `row`, which its first message has. It is read once that is there. */
  private wordsFor({ id, updated_at }: Servo.SessionRow): string {
    const known = this.handedWords.get(id);
    if (known && (known.isRead || known.at === updated_at)) return known.words;
    this.handedWords.set(id, { at: updated_at, words: "", isRead: false });
    this.server.call("sessions.read", { id, after: "0.0", limit: 20 }, (it) => {
      const first = it instanceof Problem ? null : it.blocks.find((block) => block.kind === "user");
      if (first?.kind !== "user") return;
      this.handedWords.set(id, { at: updated_at, words: first.handed_off ?? "", isRead: true });
      if (first.handed_off) this.changed();
    });
    return "";
  }
  private handedWords = new Map<string, { at: string; words: string; isRead: boolean }>();
  /** The branches there are to filter by. */
  get branches(): string[] {
    return [...new Set(this.items().flatMap((it) => it.branch ?? []))].sort((a, b) => a.localeCompare(b));
  }

  /** Say what is different about a session before Servo lists it again. */
  marks(id: string, change: Partial<Servo.SessionRow>) {
    if (typeof change.title === "string") this.conversations.get(id)?.named(change.title);
    const row = this.rows.get(id);
    if (!row) return;
    if (change.title !== undefined) this.renames(row, change.title);
    this.rows.set(id, { ...row, ...change });
    this.regroup();
  }
  /** It is deleted. */
  drops(id: string) {
    this.rows.delete(id);
    const it = this.conversations.get(id);
    it?.browser?.end();
    it?.terminals?.end();
    this.conversations.delete(id);
    this.recent = this.recent.filter((one) => one !== it);
    if (it) this.sends(it, false);
    this.keepDraft(id, "");
    this.keepTabs(id, null);
    if (this.own.sessions.includes(id)) this.owns({ sessions: this.own.sessions.filter((one) => one !== id) });
    else this.regroup();
  }
  /** Put the card of a session away that stopped, also while the order is held. */
  putAway(id: string) {
    this.lists = { ...this.lists, waiting: this.lists.waiting.filter((it) => it.id !== id) };
    this.read(id);
    this.regroup();
  }
  /** The owner has seen what it came to. */
  read(id: string) {
    this.seen.set(id, Date.now());
    const row = this.rows.get(id);
    if (row?.ended) this.rows.set(id, { ...row, ended: null });
    this.server.call("sessions.seen", { id }, () => {});
    this.regroupSoon();
  }
  /** The sessions here that have a workflow at work. */
  get flowing(): Conversation[] {
    return [...this.conversations.values()].filter((it) => !!it.session && !!it.activity?.workflow);
  }
  /** The conversation of the session, if it is open here. */
  openHere = (id: string) => {
    const it = this.conversations.get(id);
    return it?.handle ? it : null;
  };

  /** What the owner calls a workspace, and how it looks. */
  space = (root: string): Servo.Workspace =>
    root === CHATS ? CHATS_SPACE : (this.workspaces.find((it) => it.root === root) ?? { name: nameOf(root), root });
  /** Change that. An empty text is what it is by itself. */
  async dress(root: string, change: { name?: string; icon?: string; color?: string }) {
    const before = this.workspaces;
    const now = this.space(root);
    const next = {
      ...now, ...change, name: change.name === undefined ? now.name : change.name.trim() || nameOf(root),
    };
    this.workspaces = [...before.filter((it) => it.root !== root), next];
    this.regroup();
    try {
      await this.server.ask("workspaces.set", { root, ...change });
    } catch (error) {
      this.workspaces = before;
      this.regroup();
      throw error;
    }
  }

  /** Whether the list stays as it is, because the pointer is over it. */
  get isHeld() {
    return this.holds;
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

  /** Whether the sessions of a project are shown, or with `PROJECTS` the projects themselves. */
  isOpen = (root: string) => !this.own.closed.includes(root);
  toggleOpen(root: string) {
    const { closed } = this.own;
    this.owns({
      closed: this.isOpen(root) ? [...closed, root] : closed.filter((it) => it !== root),
    });
  }

  // Pull requests

  /** Those of the project at `root`, for all of its sessions. */
  pullsOf(root: string): Pulls {
    let it = this.repositories.get(root);
    if (!it) this.repositories.set(root, (it = new Pulls(() => this.server, root, () => this.regroupSoon())));
    return it;
  }
  /** Those of the repository `name`, when it is a project here whose pull requests Servo can see. */
  pullsIn(name: string): Pulls | null {
    const isIt = (it: Pulls) => it.isShown && it.name?.toLowerCase() === name.toLowerCase();
    return [...this.repositories.values()].find(isIt) ?? null;
  }
  /** The name that GitHub knows the owner by. */
  get me() {
    return this.github?.login ?? null;
  }
  /** Read those of every workspace again where that was long ago. */
  readPulls(again = false) {
    if (this.server.state.is !== "ready") return;
    for (const root of this.own.roots) this.pullsOf(root).readBranches(again);
  }
  /** The owner may have signed in or out, or picked other repositories. */
  readGitHub() {
    this.server.call("github.status", {}, (it) => {
      // An older Servo has none.
      if (it instanceof Problem) return;
      const was = this.github;
      this.github = it;
      if (was && (was.via !== it.via || was.login !== it.login)) this.githubChanged();
      this.changed();
    });
  }
  private githubChanged() {
    for (const it of this.repositories.values()) it.forget();
    this.readPulls(true);
    // Servo takes an answer without a sign-in for a few seconds more.
    clearTimeout(this.asksAgain);
    this.asksAgain = setTimeout(() => this.readPulls(true), 16_000);
  }
  private asksAgain: ReturnType<typeof setTimeout> | undefined;
  /** What auto-merge does for a session is another. */
  mergeChanged() {
    this.regroupSoon();
  }
  private pullIn = (row: Servo.SessionRow): Item["pull"] => {
    const it = this.repositories.get(rootOf(row))?.ofWork(row.worked);
    return it ? { ...it, isMerging: !!this.conversations.get(row.id)?.mergeOf(it.number)?.on } : null;
  };

  private withTerminal(shows: boolean) {
    if (shows === this.showsTerminal) return;
    this.showsTerminal = shows;
    this.regroup();
  }

  get all() {
    return [...this.rows.values()];
  }
  isOwn = (row: Servo.SessionRow) => ownLists(this.own, row, this.showsTerminal);
  /** Whether this window shows the session. */
  isShown = (id: string) => (this.conversations.get(id)?.viewers ?? 0) > 0;
  /** Whether the app counts as one of those that have the session open. */
  hasOpen = (id: string) => this.conversations.get(id)?.handle != null;
  leftAt = (id: string) => this.conversations.get(id)?.leftAt ?? -Infinity;

  isRunning = (id: string) => this.rows.get(id)?.running != null;
  nameOf = (root: string) => this.space(root).name;

  /** Fold every workspace and the chats, or open them all when none is open. */
  toggleAll() {
    this.owns({ closed: this.areClosed ? [] : [...this.own.roots, CHATS] });
  }
  get areClosed() {
    return !this.isOpen(CHATS) && (!this.isOpen(PROJECTS) || this.own.roots.every((root) => !this.isOpen(root)));
  }

  /** Take a folder that the owner chose. It gives back the project it belongs to. */
  async add(folder: string): Promise<string> {
    const { root } = await this.server.ask("folders.open", { path: folder });
    if (!this.own.roots.includes(root)) this.owns({ roots: [...this.own.roots, root] });
    this.pullsOf(root).readBranches();
    return root;
  }

  /** The chat `id` was made a project in the folder `path`, and goes on there. */
  async madeProject(id: string, path: string) {
    const root = await this.add(path);
    this.marks(id, { chat: false, root, cwd: root });
    this.conversations.get(id)?.becomes(root, root);
    void this.list();
  }

  /** The next new project goes into the same folder. */
  keepsProjectsIn(folder: string) {
    this.owns({ projects: folder });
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
  /** Show the session, as a click on its name does. The window sets this. */
  goes: (id: string) => void = () => {};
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
    } else if (to.type === "aside") {
      // Servo starts it by itself, and the list then has it.
      throw new Problem("That session is not there any more");
    } else {
      const cwd = to.cwd ?? at.cwd;
      const { root } = cwd === at.cwd ? at : await this.server.ask("folders.open", { path: cwd });
      next = Conversation.begun(root, root === CHATS ? "" : cwd, to.worktree ?? null, this);
      next.isFor(to);
    }
    if (!next) throw new Problem("That session is not there any more");
    await next.open();
    if (next.session) this.takes(next.session);
    if (to.type === "new" && to.first) next.begins(to.first);
    this.shown(next, at);
    void this.list();
    return next;
  }

  /** A new session in the project at `root`, for what `what` says. */
  beginsFor(root: string, what: Servo.NewSession): Conversation {
    const at = Conversation.begun(root, root, null, this);
    at.isFor(what);
    return at;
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
      (one) => one.viewers === 0 && one.stage.is !== "open" && one.stage.is !== "opening" && !one.holdsFiles && !one.isSending && !one.browser?.isUsed && !one.terminals?.all.length,
    );
    for (const old of left.slice(0, -MOST_KEPT)) {
      this.recent = this.recent.filter((one) => one !== old);
      if (old.session) this.conversations.delete(old.session);
    }
  }

  /** Nothing of `it` is stored, so nobody can come back to it. */
  forgets(it: Conversation, session: string) {
    if (this.conversations.get(session) === it) this.conversations.delete(session);
    this.recent = this.recent.filter((one) => one !== it);
  }

  private sweep: ReturnType<typeof setInterval> | undefined;
  /** Look every minute for sessions that were left open. */
  private sweeps() {
    clearInterval(this.sweep);
    this.sweep = setInterval(() => this.closesLeft(), A_MINUTE);
  }
  closesLeft() {
    for (const it of this.everyone) it.closeIfLeft();
  }

  private sees(it: Conversation) {
    if (!it.session) return;
    if (this.rows.get(it.session)?.ended) return this.read(it.session);
    this.seen.set(it.session, Date.now());
    this.regroupSoon();
    this.tellsWhoIsSeen();
  }

  /** Tell each open session whether the owner has it in view, which decides if they are to be told of it. */
  tellsWhoIsSeen() {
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

  /** It has a message to send, or has none any more. */
  sends(it: Conversation, is: boolean) {
    if (is) this.unsent.add(it);
    else this.unsent.delete(it);
  }

  opened(it: Conversation, id: string) {
    if (it.session === null) {
      for (const [root, one] of this.fresh) if (one === it) this.fresh.delete(root);
      this.takes(id);
      if (it.isChat && !this.own.chats) this.owns({ chats: true });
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

  /** What can be run in it, as its session says, or the last one of its project. */
  private saidFor = (it: Conversation) => it.commands ?? this.commands.get(it.root) ?? null;
  /** The same, and before it is open also what the files of its folder have by now. */
  commandsFor(it: Conversation): Servo.SlashState[] | null {
    const said = this.saidFor(it);
    const found = it.commands ? null : it.listed?.commands;
    if (!found) return said;
    return [...said ?? [], ...found.filter((one) => !commandOf(said, one.name))];
  }
  /** Whether that is all there is. */
  saysAllFor = (it: Conversation) => this.saidFor(it) !== null;
  learns(root: string, commands: Servo.SlashState[]) {
    this.commands.set(root, commands);
  }

  draftKey = (it: Conversation): string =>
    it.inside ? `${this.draftKey(it.inside.of)}/${it.inside.id}` : (it.session ?? draftOfNew(it.root));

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
    if (method.startsWith("voice.")) return this.dictation.told(method, params);
    switch (method) {
      case "sessions.changed": return this.sessionsChanged(params as Servo.SessionsChanged);
      case "sessions.moved": {
        const moved = params as Servo.SessionMoved;
        const it = as(moved.handle);
        it?.wasMoved(moved);
        // Its row says whether it is a project now.
        if (it?.isChat) void this.list();
        return;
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
      case "files.changed": {
        for (const it of this.recent) it.files.hears(params as Servo.FilesChanged);
        return;
      }
      case "github.signed_in":
        this.first?.github.told(params as Servo.GitHubSignedIn);
        return this.readGitHub();
      case "browser.refused":
        for (const it of this.conversations.values()) it.browser?.wasRefused(params as Servo.BrowserRefused);
        return;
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
        return (isOpenHere || this.isOwn(row)) && now.surfaces <= (isOpenHere ? 1 : 0);
      })
      .map((row) => ({ id: row.id, name: row.title ?? (row.chat ? "New chat" : "New session") }))
      .sort((a, b) => a.name.localeCompare(b.name));
  }

  /** The terminals in which something runs. */
  get running(): Terminal[] {
    const all = new Set([...this.conversations.values(), ...this.fresh.values()]);
    return [...all].flatMap((it) => it.terminals?.running ?? []);
  }

  async stop(ids: string[]) {
    await Promise.allSettled(ids.map((id) => this.server.ask("sessions.stop", { id })));
  }
}
