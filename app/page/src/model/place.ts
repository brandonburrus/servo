import { Conversation, type Tab } from "./conversation";
import type { Desk } from "./desk";
import { Hall } from "./hall";
import { Inspector } from "./inspector";
import { runsHere } from "./own";
import { NewProject } from "./project";
import type * as Servo from "servo-protocol";
import { Problem } from "./server";
import { CHATS, itemsOf } from "./sidebar";
import { type SuggestionId, suggestionTitle } from "./reflection";
import { type From, fromPull } from "./starts";
import { Store } from "./store";

/** A page of its own, or of one thing on it. `cwd` is the project that has the workflow or the suggestion. */
export type Page =
  | { is: "automations"; name?: string } | { is: "workflows"; name?: string; cwd?: string }
  | { is: "reflection"; one?: SuggestionId } | { is: "memory" } | { is: "usage" };

/**
 * `agent` is the one of the session that was entered, and `inspect` the one whose steps the inspector shows, or nothing
 * for those of the session. A page with all sessions is known by its number, since it goes on as it was left.
 */
type Spot = { page: Page } | { root: string } | { session: string; agent?: string; inspect?: string } | { hall: number };
/** How many sessions stay read for the inspector. Servo keeps eight open for all of the app. */
const INSPECTED = 3;
const same = (a: Spot | null, b: Spot | null) => JSON.stringify(a) === JSON.stringify(b);

/** What the window shows, and what it showed before. */
export class Place extends Store {
  conversation: Conversation | null = null;
  /** The agent of it that was entered, whose conversation stands in its place. */
  agent: Conversation | null = null;
  areJobsOpen = false;
  /** The page with all sessions, which is in the place of a conversation. */
  hall: Hall | null = null;
  /** The page of automations or workflows, which is there too. */
  page: Page | null = null;
  /** What shows each step of the session, in the place of its conversation. */
  inspector: Inspector | null = null;
  private inspectors: Inspector[] = [];
  /** Goes to where a search found something in a conversation, by the number of its event. */
  finds: (at: Conversation, seq: number, text: string) => void = () => {};
  /** Show a file of the project at `root`: beside the conversation, and without one in the owner's editor. */
  showsFile(root: string, path: string) {
    const at = this.conversation;
    if (at?.root !== root) return this.desk.host.edit(`${root}/${path}`);
    this.leaveInspector();
    at.files.reveal(path);
    at.showPanel(true, "Files");
  }
  /** Changes when the field should get the keyboard, or the card. */
  fieldCalls = 0;
  cardCalls = 0;
  endCalls = 0;
  /** The menu under the field that a command opens. */
  menu: { kind: "Model" | "Effort"; calls: number } | null = null;
  /** Changes when the menu of the branch button should open. */
  branchCalls = 0;
  /** The new project that the owner is asked about. */
  project: NewProject | null = null;
  /** The project that the chat in view is about to become. */
  chatProject: NewProject | null = null;
  quits: () => void = () => {};
  /** End the app and start it again. */
  restarts: () => void = () => {};
  private past: Spot[] = [];
  private at = -1;
  private halls: Hall[] = [];
  /** The workspace that was in view last. */
  private last: string | null = null;
  /** The same, without the chats. */
  private lastFolder: string | null = null;

  constructor(readonly desk: Desk) {
    super();
    desk.settled = (root) => this.new(root);
    desk.shown = (next, at) => {
      if (this.conversation === at && next.session) this.open(next.session);
    };
    desk.manage.leaves = (ids) => this.leave(ids);
    desk.manage.opens = (id) => this.open(id);
    desk.runs = (at, name, args) => {
      if (!runsHere(this, at, name, args)) void at.slash.run(name, args);
    };
  }

  private get spot(): Spot | null {
    const it = this.conversation;
    if (this.page) return { page: this.page };
    if (this.hall) return { hall: this.halls.indexOf(this.hall) };
    if (!it?.session) return it && { root: it.root };
    return { session: it.session, ...(this.agent ? { agent: this.agent.inside!.id } : {}), ...(this.inspector ? { inspect: this.inspector.level } : {}) };
  }

  /** What is in view: the conversation, or that of its agent. */
  get view(): Conversation | null {
    return this.agent ?? this.conversation;
  }

  /** Enter an agent of the session that is in view, or go back to the session. */
  enter(agent: string | null) {
    const session = this.conversation?.session;
    if (session) this.go({ session, ...(agent ? { agent } : {}) });
  }

  /** Look through what the session did, as it is now, or at what its command `call` did. An agent that is in view is looked at itself. */
  inspect(isForCost = false, call: string | null = null) {
    const it = this.conversation;
    if (!it?.session || it.isBlank) return it?.slash.sayOf(isForCost ? "cost" : "inspect", "Nothing has happened here yet");
    const { session } = it;
    const isIn = !!this.inspector;
    if (!isIn) {
      const next = this.reads(it, call === null ? (this.agent?.title ?? null) : null);
      this.go({ session, ...(this.agent ? { agent: this.agent.inside!.id } : {}), inspect: next.level });
    }
    if (isForCost) this.inspector?.lookAtCost();
    if (call !== null) this.inspector?.leadTo(call);
  }
  /** Look through what the session `id` did, whatever is in view. Back leads to what was. */
  inspectSession(id: string) {
    const it = this.desk.conversation(id);
    // Only its own page can say that nothing happened there.
    if (!it || it.isBlank) {
      this.open(id);
      if (it) this.inspect();
      return;
    }
    if (this.inspector?.of !== it) this.reads(it, null);
    this.go({ session: id, inspect: "" });
  }
  private reads(it: Conversation, agent: string | null): Inspector {
    const next = new Inspector(it, this.desk.server, agent);
    const others = this.inspectors.filter((one) => one.of !== it);
    this.inspectors.filter((one) => one.of === it).concat(others.splice(0, Math.max(0, others.length + 1 - INSPECTED))).forEach((one) => one.close());
    this.inspectors = [...others, next];
    void next.read();
    return next;
  }
  /** Show the steps of an agent, or with nothing those of the session. */
  inspectAgent(key: string) {
    const { spot } = this;
    if (spot && "inspect" in spot) this.go({ ...spot, inspect: key });
  }
  /** Go back to the conversation. */
  leaveInspector() {
    const { spot } = this;
    if (!spot || !("inspect" in spot)) return;
    const { inspect: _, ...rest } = spot;
    this.go(rest);
  }

  /** Show the session, at the event `found` when a search led there. */
  open(session: string, found?: { seq: number; text: string }) {
    this.go({ session });
    if (found && this.conversation?.session === session) this.finds(this.conversation, found.seq, found.text);
  }
  /** Show the page with all sessions, or only those of one workspace. */
  openAll(root: string | null = null) {
    if (this.hall?.root === root) return;
    this.halls.push(new Hall(this.desk, root));
    this.go({ hall: this.halls.length - 1 });
  }
  /** Go through a suggestion with Servo, in a session that can only read and change that one. */
  async reviews(it: Servo.Suggested) {
    const { desk } = this;
    try {
      const at = desk.beginsFor(it.cwd, { purpose: "reflection-review", read_only: true });
      await at.open();
      await desk.server.ask("reflection.review", { cwd: it.cwd, id: it.id, session: at.session! });
      desk.takes(at.session!);
      this.shows(at);
      at.write(`Let’s go through your suggestion “${suggestionTitle(it)}” before I accept it. `);
      this.toField();
    } catch (error) {
      desk.manage.fails(error);
    }
  }
  /** Show one of the pages of the sidebar, or one thing on it. */
  toPage(page: Page) {
    this.go({ page });
  }
  /** The workspace that is in view, or `CHATS`. */
  get root(): string | null {
    return this.conversation?.root ?? this.hall?.root ?? this.last ?? this.desk.lists.groups[0]?.root ?? (this.desk.own.chats ? CHATS : null);
  }
  /** The workspace that is in view or was last, for what needs one. A chat has none. */
  get folder(): string | null {
    const { root } = this;
    return root !== CHATS ? root : (this.lastFolder ?? this.desk.lists.groups[0]?.root ?? null);
  }

  /** What is in view when these are gone: the session used last, or a new one. */
  private leave(ids: string[]) {
    const now = this.conversation;
    if (!now?.session || !ids.includes(now.session)) return;
    const next = itemsOf(this.desk.lists).find((it) => !ids.includes(it.id) && !it.isArchived);
    if (next) this.open(next.id);
    else this.new(now.root);
  }
  new(root: string) {
    // One that was begun before can have had the side panel open, which nobody asked for now.
    if (!this.conversation?.isPanelOpen) this.desk.newConversation(root).shutPanel();
    this.go({ root });
  }

  /** Show a conversation that began elsewhere, which may have no session yet. */
  shows(it: Conversation) {
    if (it.session) return this.open(it.session);
    this.settle();
    const spot = { root: it.root };
    this.past = [...this.past.slice(0, this.at + 1), spot];
    this.at = this.past.length - 1;
    this.show(it, spot);
    this.toField();
  }
  /** A new session in `root` that goes on from what is there: a branch, a pull request, or a worktree. */
  newFrom(root: string, at: From, pull: string | null = null) {
    this.new(root);
    this.conversation?.startsFrom(at, pull);
    this.toField();
  }
  /** The same from the branch of a pull request, when this computer has it. */
  async newFromPull(root: string, pull: Servo.OpenPull) {
    const { desk } = this;
    try {
      const from = fromPull(await desk.server.ask("workspaces.branches", { folder: root }), pull);
      if ("why" in from) desk.manage.tell(from.why);
      else this.newFrom(root, from, pull.branch);
    } catch (error) {
      desk.manage.fails(error);
    }
  }

  /** A new session in the workspace that is in view, or else in the one used last. */
  newHere() {
    const { root } = this;
    if (root) this.new(root);
    else void this.chooseFolder();
  }

  private go(spot: Spot) {
    this.settle();
    const { renames } = this.desk.manage;
    // The title that it was typed in may go away.
    if (renames?.at === "title") void this.desk.manage.renamed(renames.id, null);
    const next = same(spot, this.spot) ? null : this.find(spot);
    if (next) {
      this.past = [...this.past.slice(0, this.at + 1), spot];
      this.at = this.past.length - 1;
      this.show(next, spot);
    }
    if (!this.inspector) this.toField();
  }

  /** The session that was new when it was shown has an ID by now. */
  private settle() {
    const { spot } = this;
    if (this.past[this.at] && spot) this.past[this.at] = spot;
  }

  private find = (spot: Spot) =>
    "page" in spot ? spot.page
    : "hall" in spot ? (this.halls[spot.hall] ?? null)
    : "root" in spot ? this.desk.newConversation(spot.root) : this.desk.conversation(spot.session);

  private show(next: Conversation | Hall | Page, spot: Spot) {
    const old = this.conversation;
    const { agent: left } = this;
    const at = next instanceof Conversation ? next : null;
    const agent = (at && "agent" in spot && spot.agent && at.agent(spot.agent)) || null;
    if (next === (old ?? this.hall ?? this.page) && agent === left && !this.inspector && !("inspect" in spot)) return;
    this.lastFolder = this.folder;
    this.last = this.root;
    this.chatProject = null;
    this.hall = next instanceof Hall ? next : null;
    this.page = "page" in spot ? spot.page : null;
    this.conversation = at;
    this.agent = agent;
    if (at !== old) {
      this.areJobsOpen = false;
      if (at) this.desk.shows(at);
    }
    const inspected = at && "inspect" in spot ? this.inspectors.find((it) => it.of === at) : undefined;
    this.inspector = inspected ?? null;
    if (inspected && spot && "inspect" in spot) inspected.enter(spot.inspect ?? "");
    if (agent && agent !== left) this.desk.shows(agent);
    if (left && agent !== left) this.desk.leaves(left);
    if (old && at !== old) this.desk.leaves(old);
    this.changed();
  }

  /** Begin a message with `text`: in the session that is shown, or in a new one when something is written there. */
  writes(text: string) {
    this.leaveInspector();
    if (this.agent) this.enter(null);
    const at = this.conversation;
    if (!at || at.draft.trim()) this.newHere();
    const to = this.conversation;
    if (to && !to.draft.trim()) to.write(text);
    this.toField();
  }

  /** Show a part of the side panel. */
  toTab(tab: Tab) {
    this.leaveInspector();
    this.conversation?.showPanel(true, tab);
    this.changed();
  }
  toJobs(are = true) {
    this.areJobsOpen = are;
    this.changed();
  }

  /** Where `by` leads. A session that was deleted is passed over. */
  private step(by: number): number | null {
    for (let next = this.at + by; this.past[next]; next += by)
      if (!same(this.past[next]!, this.spot) && this.find(this.past[next]!)) return next;
    return null;
  }
  get canGoBack() {
    return this.step(-1) !== null;
  }
  get canGoForward() {
    return this.step(1) !== null;
  }

  move(by: 1 | -1) {
    this.settle();
    const next = this.step(by);
    if (next === null) return;
    this.at = next;
    this.show(this.find(this.past[next]!)!, this.past[next]!);
  }

  toMenu(kind: "Model" | "Effort") {
    this.menu = { kind, calls: (this.menu?.calls ?? 0) + 1 };
    this.changed();
  }

  toBranches() {
    this.branchCalls += 1;
    this.changed();
  }

  toField() {
    this.fieldCalls += 1;
    this.changed();
  }
  toCard() {
    this.leaveInspector();
    this.cardCalls += 1;
    this.changed();
  }
  toEnd() {
    this.leaveInspector();
    this.endCalls += 1;
    this.changed();
  }

  /** Start in a folder that the owner picks. */
  async chooseFolder() {
    const { first } = this.desk;
    if (first) return void (first.from || first.choose());
    try {
      const folder = await this.desk.host.chooseFolder();
      if (!folder) return;
      await this.starts(folder);
    } catch (error) {
      this.conversation?.say(Problem.of(error));
    }
  }

  /** Start in the folders that the app was asked to open, the last one in view. It says whether that led somewhere. */
  async startsOpened(): Promise<boolean> {
    const { desk } = this;
    const { first } = desk;
    if (first) {
      const folder = desk.handed.at(-1);
      // Past its first step the owner has chosen one, and these come after it.
      if (!folder || first.step !== "Folder" || first.isBusy) return false;
      desk.handed = [];
      await first.choose(folder);
      return true;
    }
    try {
      for (const folder of desk.handed.splice(0)) await this.starts(folder);
      return true;
    } catch (error) {
      desk.manage.fails(error);
      return false;
    }
  }

  /** Take the folder into the sidebar, with a new session there. */
  async starts(folder: string) {
    const root = await this.desk.add(folder);
    const now = this.conversation;
    // What was typed for a new session goes along.
    if (now?.isNew && now.draft) now.chooseRoot(root);
    else this.new(root);
  }

  /** Ask about a new project, or stop asking. */
  projects(asks: boolean) {
    const { first } = this.desk;
    // Past its first step the first start has a folder.
    if (asks && (this.project || (first && (first.step !== "Folder" || first.isBusy)))) return;
    this.project = asks ? new NewProject(this) : null;
    this.changed();
  }

  /** The chat in view, if it can become a project: it has begun, and is not busy. */
  /** The session in view, when there is something to do with it. */
  get ownSession(): string | null {
    const at = this.conversation;
    return at?.session && !at.isBlank ? at.session : null;
  }
  renames() {
    const id = this.ownSession;
    if (!id) return;
    // Inside an agent the title is the agent's, so the name to type is a step back.
    if (this.agent) this.enter(null);
    this.desk.manage.rename(id, "title");
  }
  exports() {
    if (this.ownSession) this.desk.manage.export([this.ownSession]);
  }
  archives(of = this.ownSession) {
    const id = this.stopped("archived", of);
    if (id) void this.desk.manage.archive([id]);
  }
  deletes() {
    const id = this.stopped("deleted");
    if (id) this.desk.manage.delete([id]);
  }
  /** The session `id`, unless it works, which is said. */
  private stopped(done: string, id = this.ownSession): string | null {
    const item = id && this.desk.item(id);
    if (!item) return null;
    if (this.desk.manage.canGo(item)) return id;
    this.desk.manage.tell(`“${item.name}” still works. Stop it before it is ${done}`);
    return null;
  }

  get canMakeProject(): boolean {
    const at = this.conversation;
    return !!at?.isChat && !!at.session && !at.isBlank && !at.isBusy;
  }
  /** Ask about the project that the chat in view is to become, or stop asking. */
  makesProject(asks: boolean) {
    if (asks && !this.canMakeProject) return;
    if (asks && (this.agent || this.inspector)) this.enter(null);
    this.chatProject = asks ? new NewProject(this, this.conversation) : null;
    this.changed();
  }
}
