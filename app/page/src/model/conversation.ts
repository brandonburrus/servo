import type * as Servo from "servo-protocol";
import { reached } from "../host/view-at";
import { Browser } from "./browser/browser";
import { type Mark, Marks, joined, isOfPage, loadFor, readBeside, split } from "./browser/marks";
import { type Attached, Attachments, FROM_GITHUB, type Given, type Remark } from "./attach";
import { isSilent } from "./attention";
import { Branches } from "./branches";
import { type Ask, type Choice, type Question, type Rule, type Step, answerWith, askOf, refusedWith, widgetIn } from "./ask";
import { toldIn } from "./told";
import { type Steps, answered, begun, inWords, wordsIn } from "./steps";
import { Canvases } from "./canvases";
import { McpViews, type Words } from "./mcp-views";
import { Changes, withoutSession } from "./changes";
import type { Desk, Handoff } from "./desk";
import { CommandEdits, callsIn } from "./command-edits";
import { FlowRun } from "./flow-run";
import { Files, isElsewhere, plainPath } from "./files";
import { Find } from "./find";
import { FindInFile } from "./find-in-file";
import { ASKED, type Request, type ToFix, keyOf, readBack, written } from "./fixes";
import { type Failed, type Remedy, failedBy } from "./failed";
import { hasHidden, spelled } from "./seen";
import { Jobs } from "./jobs";
import { type Mention, type Said, calledAs, saidIn } from "./mention";
import { ofKind } from "./commands";
import { type How, type Skill, skillsOf } from "./names";
import { type Named, namedOf } from "./mentions";
import { type Nearby, nearbyIn, nearbyOf } from "./session-names";
import { fitting } from "./offers";
import { FullOutput } from "./output";
import { Pictures } from "./pictures";
import type { Recall } from "./prompts";
import { Merging } from "./merging";
import { type PullMark, type Pulls, PullsView, isPending } from "./pulls";
import { Review } from "./review";
import { orderOf } from "./rows";
import { Problem } from "./server";
import { CHATS, rootOf } from "./sidebar";
import { Slash } from "./slash";
import { Spoken } from "./spoken";
import { Store } from "./store";
import { Launch } from "./launch";
import { Terminals } from "./terminals";
import { Transcript } from "./transcript";
import { COMMAND, isShell } from "./typed";
import { type Answering, type Asks, Undo } from "./undo";
import { Widgets } from "./widgets";
import { sentence } from "./words";

/** How long a session is looked at before it is opened for what widgets show, in milliseconds. */
const SOON = 800;
/** How many blocks are read at once when they are not to be drawn at once. It is the most there is. */
const PAGE = 1000;

export type Stage =
  /** Nothing of it is stored yet. The first message starts it. */
  | { is: "new" }
  /** Read from its log. Nothing runs for it. */
  | { is: "stored" }
  | { is: "opening" }
  | { is: "open" }
  /** Servo asks for something first. */
  | { is: "needs"; need: Servo.Need }
  /** Its host is gone without a word. */
  | { is: "crashed"; problem: Problem | null };

type Reviewed = Servo.BlockCommon & Servo.QuestionBlock;
const isReview = (it: Servo.Block): it is Reviewed & { kind: "question" } => it.kind === "question" && !!it.page?.review;

/** What a message sent during a turn does. */
export type Way = "steer" | "queue";
export const otherWay = (way: Way): Way => (way === "steer" ? "queue" : "steer");

interface Letter {
  id: string;
  text: string;
  /** What the owner typed for it, when that is not the text. */
  line?: string;
  own?: Attachments;
  way: Way;
  attached: Attachments;
  /** The owner typed its text, so Servo loads the skills that it names. */
  isTyped: boolean;
  /** What the owner marked on a page for it. The text says what they said about each. */
  marks: Mark[];
  /** What views of MCP servers want the model to know with it. */
  views: Words[];
}

/** A message that is on its way. `waits` is what it waits for during a turn, and null when it begins one. */
export interface Sending {
  id: string;
  text: string;
  files: Attached[];
  waits: "Now" | "Next" | null;
}

interface Chosen {
  model?: string | undefined;
  effort?: string | undefined;
  mode?: Servo.PermissionMode | undefined;
}

/** The parts of the side panel, in their order. The pages of widgets come after them. */
export const TABS = ["Files", "Changes", "Terminal", "Browser", "Agents", "Workflow", "Plan", "Pull requests"] as const;
export type Part = (typeof TABS)[number];
const isPart = (tab: Tab): tab is Part => (TABS as readonly string[]).includes(tab);
const WIDGET = "widget:";
const CANVAS = "canvas:";
export type Tab = Part | `${typeof WIDGET | typeof CANVAS}${string}`;
/** The tab with the page of the widget `name`, and the widget of a tab that is one. */
export const tabOf = (name: string): Tab => `${WIDGET}${name}`;
/** The tab of the canvas `name`, and the canvas of a tab that is one. */
export const canvasTab = (name: string): Tab => `${CANVAS}${name}`;
export const canvasOf = (tab: Tab | null): string | null => (tab?.startsWith(CANVAS) ? tab.slice(CANVAS.length) : null);
export const widgetOf = (tab: Tab | null): string | null => (tab?.startsWith(WIDGET) ? tab.slice(WIDGET.length) : null);

/** What takes the place of the message field: a question or a permission by its order, what Servo needs before it opens the session, or a view that asks. */
export type CardKey = number | "need" | "sites";

/** One session as the app shows it, or one that has not begun. */
export class Conversation extends Store {
  session: string | null = null;
  title: string | null = null;
  branch: string | null = null;
  stage: Stage = { is: "new" };
  /** Something the owner should know, above the field until they close it. */
  notice: Problem | null = null;
  /** Opens what the notice is about, where the app can. */
  noticeSettings: (() => void) | null = null;

  readonly transcript = new Transcript();
  isLoaded = false;
  /** It is being read for the first time, so there is nothing of it to show yet. */
  isComing = false;
  isLoadingOlder = false;
  /** What waits for the owner, the oldest first. What the model goes on without is there once the owner opened it, after the others. */
  asks: Ask[] = [];
  /** The questions that the model goes on without, and that are closed. */
  waitsLater: Ask[] = [];
  /** The one of those that is open. */
  private opened: Servo.QuestionId | null = null;
  /** Those that the owner closed, the last one last. They wait behind the others. */
  private closed: Servo.QuestionId[] = [];
  /** How far the owner is in questions that have several steps. */
  private steps = new Map<Servo.QuestionId, Steps>();
  /** What the owner typed on the card of each, by its order. It is apart from the message in the field, which waits until the card is gone. */
  private own = new Map<number, string>();
  /** The card that is one line over the message field, and not in its place. */
  private folded: CardKey | null = null;
  /** Whether the owner is in the middle of a message, which a card that comes then does not take away. */
  isWriting: (() => boolean) | null = null;
  /** The plan that is written, waits, or is worked on. */
  plan: Servo.PlanFacts | null = null;
  /** One that was completed while it was in view. It stays there until the owner closes it. */
  planOver: Servo.PlanFacts | null = null;
  /** The plan that waits for the owner's answer. */
  review: Review | null = null;
  /** The plan as it was before the owner sent it back, to read while the next one is written. */
  planSent: Review | null = null;
  /** The plan that is worked on, to read. How its tasks stand is in `plan`. */
  planRead: Review | null = null;
  /** The plan that `planRead` is the text of, or was asked for. It is asked for once, also when that fails. */
  private readOf: string | null = null;
  /** Whether the app itself asks for that text now. */
  private isGettingPlan = false;
  /** The side panel as it was before the plan. */
  private beforePlan: { panel: boolean | null; tab: Tab | null } | null = null;
  /** The plan that there was last, which can be over. */
  private lastPlan: Pick<Servo.PlanFacts, "id" | "title"> | null = null;
  /** Whether the owner asked for the next one, which then opens also while they type. */
  private wantsReview = false;
  queue: Servo.QueuedInput[] = [];
  unsent: Servo.UnsentInput[] = [];
  /** The newest turn, when it failed and nothing has happened since. */
  failed: Failed | null = null;

  activity: Servo.ActivityState | null = null;
  model: Servo.ModelState | null = null;
  mode: Servo.PermissionMode | null = null;
  /** The model that reviews commands does not answer, so each one is refused. */
  hasSilentReviewer = false;
  /** The mode that it starts in when the owner chooses none. */
  usualMode: Servo.PermissionMode | null = null;
  /** Whether Servo has said so, or could not. */
  private hasUsual = false;
  /** Its mode is not known yet, and will be in a moment. */
  get isModeComing() {
    return !this.now.mode && (this.isNew ? !this.hasUsual : this.stage.is === "opening");
  }
  context: Servo.ContextUse | null = null;
  spending: Servo.SpendingTotals | null = null;
  /** What a message does during a turn when nothing else is said. */
  usualWay: Way = "steer";
  /** What the first message starts it with, as far as the owner chose. */
  chosen: Chosen = {};
  draft: string;

  private readonly inSession: Asks = {
    ask: async (method, params) => this.server.askIn(await this.open(), method, params),
  };
  readonly changes = new Changes({
    ask: (method, params) => (this.isNew ? withoutSession(this.server, this.cwd, method, params) as Promise<never> : this.inSession.ask(method, params)),
  });
  /** What its commands changed. A session that is only looked at is not started for it. */
  readonly commandEdits = new CommandEdits({
    ask: async (method, params) => {
      // Not by `open`, which would count as the owner doing something with the session.
      if (this.handle) return this.server.askIn(this.handle, method, params);
      const id = this.session!;
      if (method === "changes.commands") return this.server.ask("sessions.changes", { id, ...(params as Servo.ReadCommandChanges) }) as Promise<never>;
      const { set, around } = params as Servo.ReadFileChanges;
      return this.server.ask("sessions.file_changes", { id, file: set.files[0]!, around }) as Promise<never>;
    },
  }, (sets) => this.transcript.learns(sets));
  /** A chat has no files, and what an agent did belongs to the command that started it. */
  private seesEdits(blocks: readonly Servo.Block[]) {
    if (!this.isChat && !this.inside && this.session) this.commandEdits.look(callsIn(blocks));
  }
  readonly branches = new Branches((method, params) => this.server.ask(method, params as Servo.ListBranches & Servo.SwitchBranch), () => (this.isChat ? null : this.cwd));
  /** What its replies name. */
  readonly spoken = new Spoken(() => this.server, () => (this.isChat ? null : this.cwd));
  readonly files: Files;
  /** What the model and the owner browse beside it, in an app that can. */
  browser: Browser | null = null;
  private readonly shells: Terminals | null;
  /** The shells of the owner beside it, in an app that can have them. A chat has no folder before its first message. */
  get terminals(): Terminals | null {
    return this.folder === null ? null : this.shells;
  }
  /** The scripts of its project, and the other apps its folder opens in. */
  readonly launch: Launch;
  agents: Servo.AgentInfo[] = [];
  /** Whether the open session has said which agents it has, which it does a moment after it opened. */
  hasListed = false;
  readonly jobs = new Jobs(this.inSession);
  /** The newest run of a workflow in it. */
  readonly flow = new FlowRun(this.inSession, (text) => this.desk.manage.tell(text));
  /** Its number, as far as the conversation is loaded. */
  get newestRun(): number | null {
    const last = this.transcript.loaded.findLast(({ block }) => block.kind === "note" && !!block.workflow?.is_start);
    return last?.block.kind === "note" ? (last.block.workflow?.run ?? null) : null;
  }
  /** Show what `agent` does, in a place of its own, until what this gives is called. */
  watches(agent: Conversation): () => void {
    this.desk.shows(agent);
    return () => this.desk.leaves(agent);
  }
  /** For a message that a workflow sent to its agent and not the owner, what there is to know of that agent. */
  toldTo(block: Servo.Block): Servo.AgentInfo | null {
    const info = this.inside?.of.agents.find((it) => it.id === this.inside!.id);
    if (!info?.workflow || block.kind !== "user") return null;
    const isFirst = !this.transcript.hasOlder && this.transcript.loaded.find((it) => it.block.kind === "user")?.block.order === block.order;
    return isFirst || toldIn(block.message).given.length > 0 ? info : null;
  }
  get hasFlow() {
    return !this.inside && (!!this.activity?.workflow || this.flow.isKnown || this.newestRun !== null);
  }
  /** For the conversation of an agent, the session that has it, and what that calls it. */
  readonly inside: { of: Conversation; id: string } | null = null;
  /** The conversations of its agents that were shown. */
  private within = new Map<string, Conversation>();
  /** What can be run here, once Servo said so. */
  commands: Servo.SlashState[] | null = null;
  /** Whether the owner opened or closed the side panel for it. Until then it opens at the first changed file. */
  panel: boolean | null = null;
  /** What the side panel shows, once the owner or a command said so. */
  private tab: Tab | null = null;
  private hasChanged = false;
  /** Something ran, and whether it changed files is asked once the panel shows something else. */
  private owesLook = false;
  private looksForChanges: ReturnType<typeof setTimeout> | null = null;
  /** The dialog that puts files back, while it is open. */
  undo: Undo | null = null;
  /** The commands behind those dialogs that have not ended, the oldest first. Servo runs one at a time. */
  private undoing: { undo: Undo; over: Promise<void> }[] = [];
  /** The slash command that runs, and the dialogs of it. */
  readonly slash = new Slash({
    ask: this.inSession.ask,
    ended: () => this.closeIfIdle(),
    free: async () => {
      await Promise.all(this.undoing.map((it) => it.over));
      this.goesOnIn = null;
    },
    fails: (problem, line) => {
      if (line && !this.draft) this.comesBack(line, this.ofCommand ?? this.noneYet());
      if (this.stage.is !== "needs") this.fail(problem);
    },
    fill: (text) => {
      if (!this.draft) this.write(text);
    },
    submit: (text, line) => {
      (this.goesOnIn ?? this).post(text, this.usualWay, this.ofCommand ?? this.noneYet(), line);
      this.goesOnIn = null;
    },
    switches: async (to) => {
      const next = await this.desk.switches(this, to);
      this.goesOnIn = next;
      return { id: next.session!, cwd: next.cwd };
    },
    wentTo: () => this.goesOnIn?.slash ?? null,
    showsPage: (command, { title, content }) => {
      if (content.type === "review") {
        this.planRead = new Review(title, content.review, null);
        // The owner can have gone elsewhere while the app read it by itself.
        if (!this.isGettingPlan) this.toPlan();
        this.changed();
        return true;
      }
      const name = this.widgets.openedBy(command);
      if (name !== null) this.showPanel(true, tabOf(name));
      return name !== null;
    },
  });
  /** What the owner's widgets show for it. */
  readonly widgets: Widgets = new Widgets({
    ask: this.inSession.ask,
    puts: (words) => this.puts(words),
    says: (text) => this.slash.sayOf("widgets", text),
    fails: (problem) => this.stage.is !== "needs" && this.fail(problem),
  });
  /** What the owner marked on pages of the browser and on canvases. */
  readonly pageMarks = new Marks(() => {
    this.browser?.hasMarked();
    this.canvases.pins();
    this.changed();
  });
  /** What on the page beside the conversation can be called something with `typed` in it. */
  async onPage(typed: string): Promise<Mark[]> {
    const canvas = this.isPanelOpen ? canvasOf(this.panelTab) : null;
    return canvas !== null ? this.canvases.named(canvas, typed) : ((await this.browser?.named(typed)) ?? []);
  }
  /** The pages that the model shows, and those of plugins. An agent has none. */
  readonly canvases: Canvases = new Canvases({
    ask: this.inSession.ask,
    has: () => !!this.desk.host.frame && !this.inside,
    isInView: () => this.viewers > 0,
    isFront: (name) => this.isPanelOpen && this.panelTab === canvasTab(name),
    // One that comes later only marks its tab, and a panel that the owner closed stays closed.
    shows: (name, isFirst) => isFirst && this.panel === null && !this.isPanelOpen && this.showPanel(true, canvasTab(name)),
    goes: (name) => this.showPanel(true, canvasTab(name)),
    fails: (problem) => this.stage.is !== "needs" && this.fail(problem),
    marks: this.pageMarks,
    draft: () => this.draft,
    reaches: async (address) => this.desk.host.reaches?.(address),
    reachesSites: async (sites) => this.desk.host.reachesSites?.(reached(sites)),
  });
  /** The views of MCP servers. What an agent of it was shown has only a line. */
  readonly mcpViews: McpViews = new McpViews({
    ask: async (method, params) => {
      if (!this.handle) throw new Problem("This session is not open");
      return this.server.askIn(this.handle, method, params);
    },
    open: () => this.open(),
    host: () => this.desk.host,
    puts: (words) => this.puts(words),
    fails: (problem) => this.stage.is !== "needs" && this.fail(problem),
  });
  /** The session that the running command changed to. What it sends goes there. */
  private goesOnIn: Conversation | null = null;

  /** The search in it, which `⌘F` opens. */
  readonly find: Find = new Find(this.transcript, (before) =>
    new Promise((done, fail) => this.pageBefore(before, (it) => (it instanceof Problem ? fail(it) : done(it)), PAGE)));

  /** The one in the file that the side panel shows. */
  readonly inFile = new FindInFile();

  handle: string | null = null;
  viewers = 0;
  private storedModel: string | null = null;
  private opening: Promise<string> | null = null;
  private outbox: Letter[] = [];
  /** What the owner sent and Servo has not shown yet, the oldest first. */
  sending: Sending[] = [];
  private isPumping = false;
  private hasView = false;
  /** How many messages the owner sent from here. */
  sentCount = 0;
  /** The provider whose key the owner is changing. */
  fixes: string | null = null;
  /** The key was changed, so trying again is what comes next. */
  hasNewKey = false;
  /** A turn that failed is being tried again. */
  private isTrying = false;
  private movedFrom: string | null = null;
  private lastAsked = -Infinity;
  private asksLater: ReturnType<typeof setTimeout> | null = null;

  private beganHere = false;
  /** Where a new session works, as the owner or a command wants it. */
  private worktree: Servo.WorktreeChoice | null = null;
  /** What a plugin opens it for, when one does. */
  private purpose: Pick<Servo.NewSession, "purpose" | "read_only" | "only_command" | "handed_off_from"> = {};
  /** The branch of the pull request that it was started from, until Servo has written that down. */
  fromPull: string | null = null;
  /** The branch that its worktree starts from, when that is not the one its folder is on. */
  private base: string | null = null;

  private constructor(readonly desk: Desk, public cwd: string, public root: string) {
    super();
    this.draft = "";
    this.files = new Files(() => this.server, this.branches, desk.edits, () => this.isWorking, {
      read: () => (this.session && desk.tabsOf(this.session).files) || null,
      // One that has not begun is gone with the app.
      write: (it) => this.session && desk.keepTabs(this.session, { files: it }),
    });
    this.canvases.subscribe(() => this.keepsCanvases());
    this.merging = new Merging(this, {
      asks: this.inSession, server: () => this.server, settingsChanged: () => desk.takeSettings(),
      fails: (error) => this.stage.is !== "needs" && this.fail(Problem.of(error)),
      shows: (number) => {
        this.pulls.show(number);
        this.showPanel(true, "Pull requests");
      },
    });
    this.launch = new Launch(this, desk);
    this.shells = desk.host.shells ? new Terminals(desk.host.shells, () => this.cwd) : null;
    this.hasBrowser(desk.hasBrowser);
  }

  static fresh(root: string, desk: Desk): Conversation {
    const it = new Conversation(desk, folderIn(root), root);
    it.restore(desk.draftOf(desk.draftKey(it)));
    return it;
  }

  /** One that begins without a message, as a command asks for it. */
  static begun(root: string, cwd: string, worktree: Servo.WorktreeChoice | null, desk: Desk): Conversation {
    const it = new Conversation(desk, cwd, root);
    it.worktree = worktree;
    return it;
  }

  /** Have it opened for what the plugin that asked for it says. */
  isFor({ purpose, read_only, only_command, handed_off_from, model, effort, mode }: Servo.NewSession) {
    this.purpose = {
      ...(purpose ? { purpose } : {}), ...(read_only ? { read_only } : {}), ...(only_command ? { only_command } : {}), ...(handed_off_from ? { handed_off_from } : {}),
    };
    this.chosen = { ...(model ? { model } : {}), ...(effort ? { effort } : {}), ...(mode ? { mode } : {}) };
  }

  /** The conversation of an agent, which is only read. */
  static ofAgent(session: string, at: Conversation): Conversation {
    const it = new Conversation(at.desk, at.cwd, at.root);
    it.session = session;
    it.stage = { is: "stored" };
    it.transcript.detail = at.transcript.detail;
    return it;
  }

  /** The conversation of the agent `id`, which the owner can write to. */
  agent(id: string): Conversation | null {
    const known = this.within.get(id);
    const info = this.agents.find((it) => it.id === id);
    if (known || !info) return known ?? null;
    const it = new Conversation(this.desk, this.cwd, this.root);
    (it as { inside: Conversation["inside"] }).inside = { of: this, id };
    it.stage = { is: "stored" };
    it.isAs(info);
    it.restore(this.desk.draftOf(this.desk.draftKey(it)));
    this.within.set(id, it);
    return it;
  }
  /** What Servo says of the agent. */
  get info(): Servo.AgentInfo | null {
    return this.inside?.of.agents.find((it) => it.id === this.inside!.id) ?? null;
  }
  /** The agents that this one is below, the first one first. An agent's ID begins with that of the one that started it. */
  get above(): Servo.AgentInfo[] {
    return this.inside ? aboveOf(this.inside.id, this.inside.of.agents) : [];
  }
  private isAs(info: Servo.AgentInfo) {
    const was = this.wasLive;
    this.wasLive = isLive(info);
    this.title = info.label;
    this.session = info.session_id ?? null;
    this.branch = info.branch ?? null;
    if (was !== this.wasLive) this.read();
    if (was && !this.wasLive) this.keepUnsent();
    // It is put back to work, or it has a session only now.
    if (this.viewers && !this.hasView && (this.wasLive || this.wasLive !== was)) this.look();
    this.changed();
  }
  private wasLive = false;
  /** Whether nothing follows what is shown of the agent. */
  private isOver = false;

  static stored(row: Servo.SessionRow, desk: Desk): Conversation {
    const it = new Conversation(desk, row.cwd, rootOf(row));
    it.session = row.id;
    it.title = row.title ?? null;
    it.branch = row.branch ?? null;
    it.storedModel = `${row.provider}/${row.model}`;
    it.stage = { is: "stored" };
    it.restore(desk.draftOf(row.id));
    return it;
  }

  private get server() {
    return this.desk.server;
  }
  get modelName() {
    return (this.inside ? this.info?.model : this.model?.name) ?? this.storedModel;
  }
  /**
   * The model, effort, and mode to show. Until the session says its own, such as while Servo asks about
   * trust, they are what it will start with, as far as that is known.
   */
  get now(): Chosen {
    const own = { model: this.modelName, effort: this.model?.reasoning.effort, mode: this.mode };
    const { chosen } = this;
    const [first, then] = this.isNew ? [chosen, own] : [own, chosen];
    return {
      model: first.model ?? then.model ?? undefined, effort: first.effort ?? then.effort ?? undefined,
      mode: first.mode ?? then.mode ?? this.usualMode ?? undefined,
    };
  }
  get isWorking() {
    return this.inside ? this.wasLive : this.activity?.phase === "working";
  }
  /** Whether anything goes on in it: a turn, a question to the owner, or a job. */
  get isBusy() {
    return this.isWorking || this.asks.length > 0 || this.sending.length > 0 || this.jobs.count > 0;
  }
  /** Whether the card `key` is in the place of the message field. */
  isInPlace(key: CardKey): boolean {
    return this.folded !== key;
  }
  /** Make the card `key` one line, so that the owner can write a message, or open it again with `null`. */
  folds(key: CardKey | null) {
    if (this.folded === key) return;
    this.folded = key;
    this.changed();
  }
  /** The card `key` is new, and is one line while the owner writes. */
  stacks(key: CardKey) {
    this.folds(this.isWriting?.() ? key : null);
  }
  get isNew() {
    return this.stage.is === "new";
  }
  /** Nothing was said in it yet, also when a command had it opened already. */
  get isBlank() {
    return this.isNew || (this.beganHere && this.transcript.isEmpty && !this.sending.length);
  }
  get turnBegan(): number | null {
    return this.isWorking ? (this.activity?.turn_started_at_ms ?? null) : null;
  }

  /** What a turn cost, when a price is known. */
  costOf(turn: Servo.TurnEndBlock): number | null {
    const known = (turn.messages ?? []).flatMap((id) => this.spending?.messages?.[id] ?? []);
    return known.length ? known.reduce((a, b) => a + b, 0) : null;
  }

  write(text: string, how: How | "undone" = "typed") {
    this.attachments.edited(this.draft, text, how);
    this.wrote(text);
  }
  private wrote(text: string) {
    this.draft = text;
    this.pageMarks.look(text);
    this.browser?.pins();
    this.canvases.pins();
    this.keepDraft();
    this.changed();
    // A name that is still being typed is not asked for.
    clearTimeout(this.looking);
    this.looking = setTimeout(() => this.lookUp(), /\s$/u.test(text) ? 0 : 200);
  }
  private recall: Recall | null = null;
  /** Whether the field has a prompt from before, as it was sent. */
  get isRecalled() {
    return this.recall?.at === this.draft;
  }
  /** Put the prompt before the one in the field there, or the one after it, and after the newest what was being typed. Returns whether there is one. */
  recalls(by: -1 | 1): boolean {
    // What the owner made of a prompt is what they are writing, as is a text that they began anew.
    if (!this.isRecalled) this.recall = null;
    const { recall } = this;
    const { prompts } = this.desk;
    const next = prompts.beside(recall?.at ?? null, by);
    if (next === null) {
      if (!recall || by < 0) return false;
      this.recall = null;
      this.attachments = recall.attachments;
      this.wrote(recall.draft);
      return true;
    }
    this.recall = { at: next, draft: recall?.draft ?? this.draft, attachments: recall?.attachments ?? this.attachments };
    this.attachments = this.noneYet();
    this.attachments.edited("", next, "back");
    this.wrote(next);
    return true;
  }
  private lookUp() {
    if (this.server.state.is === "ready") void this.attachments.look(this.draft);
  }
  private restore(text: string) {
    this.attachments.edited("", text, "back");
    this.draft = text;
  }
  private keepDraft() {
    // A prompt from before is only looked at.
    const kept = this.isRecalled ? this.recall! : { attachments: this.attachments, draft: this.draft };
    this.desk.keepDraft(this.desk.draftKey(this), kept.attachments.forDisk(kept.draft));
  }

  /** Say what the owner should know, until they close it. With `settings`, a button opens the place that can change it. */
  say(notice: Problem | null, settings?: () => void) {
    this.notice = notice;
    this.noticeSettings = settings ?? null;
    this.changed();
  }

  named(title: string) {
    this.title = title;
    this.changed();
  }

  // Looking

  /** Bring what is shown up to date. It starts no host. */
  look() {
    const { session } = this;
    this.lookUp();
    if (this.inside) {
      // One that waits for its turn has said nothing.
      if (session && !(this.isOver && !this.wasLive)) {
        this.comes(true);
        void this.open().catch((error: unknown) => this.fail(Problem.of(error))).finally(() => this.comes(false));
      }
      return;
    }
    if (this.stage.is !== "stored" || !session) return;
    this.recallsCanvases(session);
    this.comes(true);
    if (this.desk.isRunning(session)) return void this.open().catch(() => {}).finally(() => this.comes(false));
    this.server.call("sessions.read", { id: session }, (it) => {
      if (this.stage.is !== "stored") return;
      if (it instanceof Problem) {
        this.comes(false);
        this.fail(it);
      } else this.show(it.blocks, !!it.older, it.waiting, it.plan);
    });
  }

  /** The canvases that were open come back with their tabs at once, and the panel as it was when the app last ran. */
  private recallsCanvases(session: string) {
    const kept = this.desk.host.frame ? this.desk.tabsOf(session).canvases : null;
    if (!kept || this.inside || !this.canvases.recalls(kept.open)) return;
    if (this.panel === null && kept.front !== null && this.canvases.of(kept.front)) this.showPanel(true, canvasTab(kept.front));
  }
  private keepsCanvases() {
    if (!this.session || this.inside || !this.canvases.isListed) return;
    const open = this.canvases.open.map(({ name, title, kind, icon }) => ({ name, title, kind: kind ?? "page", icon: icon ?? null }));
    const front = this.isPanelOpen ? canvasOf(this.panelTab) : null;
    this.desk.keepTabs(this.session, { canvases: open.length ? { open, front } : null });
  }

  private comes(is: boolean) {
    const now = is && !this.isLoaded;
    if (now === this.isComing) return;
    this.isComing = now;
    this.changed();
  }

  private show(blocks: Servo.Block[], older: boolean, waiting?: Servo.Block[], plan?: Servo.PlanFacts | null) {
    blocks.forEach(this.arrives);
    this.plans(plan ?? null);
    this.transcript.show(blocks, older, waiting);
    this.seesEdits(blocks);
    this.isLoaded = true;
    this.isComing = false;
    this.read();
    this.opensForBeside();
  }

  /** Find out what waits, and whether the newest turn failed. */
  private read() {
    const ran = (call: Servo.CallId) =>
      this.transcript.lastBlock((it) =>
        it.kind === "command" && it.call_id === call ? it : undefined,
      );
    const { waiting } = this.transcript;
    const reviewed = waiting.findLast(isReview);
    this.sorts(waiting.flatMap((it) => (isReview(it) ? [] : (askOf(it, ran) ?? []))));
    this.reviews(reviewed);
    const { asks } = this;
    if (asks.length && asks[0]!.order !== this.widgets.held?.order) this.widgets.lets();
    this.failed =
      this.inside || this.isWorking || this.isTrying
        ? null
        : (this.transcript.lastBlock((it, order): Failed | null | undefined => {
            if (["turn_end", "note", "warning", "hook"].includes(it.kind)) return undefined;
            return it.kind === "failure" ? failedBy(it, order) : null;
          }) ?? null);
    this.changed();
  }

  /** Take the plan that waits by now. It opens by itself, unless the owner types. */
  private reviews(block: Reviewed | undefined) {
    const was = this.review;
    if (was?.question === block?.question_id) return;
    this.review = block ? new Review(block.page!.about, block.page!.review!, block.question_id) : null;
    if (block) {
      this.forgetsPlan();
      this.chosenTabs.delete("Plan");
      if (this.wantsReview || !this.draft.trim()) this.toPlan();
      this.wantsReview = false;
    }
    this.planSent = was && !block ? was.toRead() : null;
    // Somebody else answered it, or it is not asked any more. What the owner answers now has its notes with it.
    if (was && !was.isOver && !was.isBusy) this.savesNotes(was);
    if (!this.hasTab("Plan")) this.leavesPlanTab();
  }
  /** Take how the plan stands by now. */
  private plans(plan: Servo.PlanFacts | null) {
    const state = plan?.state ?? "";
    const isSeen = this.isPlanInFront;
    const last = this.lastPlan;
    if (plan) {
      this.lastPlan = { id: plan.id, title: plan.title };
      if (last && last.id !== plan.id) {
        this.chosenTabs.delete("Plan");
        this.planSent = null;
      }
      if (last && (last.id !== plan.id || last.title !== plan.title)) this.forgetsPlan();
    }
    this.plan = ["planning", "waiting", "working"].includes(state) ? plan : null;
    this.planOver = state === "completed" && isSeen ? plan : null;
    if (!this.hasTab("Plan")) this.leavesPlanTab();
  }
  private forgetsPlan() {
    this.planRead = null;
    this.readOf = null;
  }
  /** Whether the side panel shows the plan, or would if it had room. */
  get isPlanInFront() {
    return this.isPanelOpen && this.panelTab === "Plan";
  }
  /** Whether the owner is asked about the plan in front of them. */
  get isReviewing() {
    return !!this.review && !this.review.isOver && this.isPlanInFront;
  }
  private toPlan() {
    if (!this.isPlanInFront) this.beforePlan = { panel: this.panel, tab: this.tab };
    this.showPanel(true, "Plan");
  }
  /** Have the side panel as it was before the plan, unless the owner went on to something else in it. */
  private leavesPlanTab() {
    const before = this.beforePlan;
    this.beforePlan = null;
    if (this.tab !== "Plan") return;
    this.tab = before?.tab ?? null;
    // One that the owner hid meanwhile stays hidden.
    if (before && this.panel !== false) this.panel = before.panel;
  }
  /** Show the plan. One that was put aside is asked about again. */
  opensPlan() {
    this.toPlan();
    if (this.review && !this.review.isOver) return;
    if (this.plan?.state === "waiting") {
      this.wantsReview = true;
      void this.slash.run("plan");
    } else {
      // One that couldn't be read is asked for again when the owner opens it.
      if (!this.planRead) this.readOf = null;
      this.readsPlan();
    }
  }
  /** Get the text of the plan that is worked on. */
  readsPlan() {
    const { plan } = this;
    if (plan?.state !== "working" || this.planRead || this.isGettingPlan || this.slash.running) return;
    const of = `${plan.id} ${plan.title}`;
    if (this.readOf === of) return;
    this.readOf = of;
    this.isGettingPlan = true;
    void this.slash.run("plan").finally(() => (this.isGettingPlan = false));
  }
  /** Close the tab of the plan. One that waits for an answer is put aside with the notes that there are. */
  closesPlan() {
    const { review } = this;
    if (review?.isBusy && !review.isOver) return;
    if (review && !review.isOver) {
      this.settlesPlan(null);
      if (!review.isOver) return;
    }
    this.leavesPlanTab();
    this.closesTab("Plan");
    this.planOver = null;
    this.changed();
  }
  /** A picture that a plan shows. It is read from the copy that Servo made for the review. */
  async readsBeside(tabs: Servo.ReviewTab[], name: string): Promise<Servo.FileContent> {
    const [found] = tabs.flatMap((tab) => tab.parts).filter((it) => it.type === "picture" && it.name === name) as Servo.ReviewPartPicture[];
    const at = found?.path.lastIndexOf("/") ?? -1;
    if (at < 1) throw new Problem("No part of the plan has this name");
    const { root } = await this.server.ask("folders.open", { path: found!.path.slice(0, at) });
    return this.server.ask("files.read", { root, path: found!.path.slice(at + 1) });
  }
  /** Answer the plan with the choice `answer`, or put it aside with the notes that there are. */
  settlesPlan(answer: Servo.ReviewChoice | null) {
    const { review } = this;
    if (!review || review.isBusy) return;
    if (answer?.needs_notes && !review.isNoted) return review.asksForNotes();
    if (!this.handle) return review.fails("Servo is starting again");
    review.waits();
    if (!answer) this.leavesPlan(review);
    this.server.callIn(this.handle, "answer", { question_id: review.question!, reply: { reviewed: review.reply(answer?.id ?? null) } }, (it) => {
      if (it instanceof Problem) {
        // Somebody else was first, and the plan says so by going.
        if (it.code === "invalid" || this.review !== review) {
          this.savesNotes(review);
          this.leavesPlan(review);
          if (it.code !== "invalid") this.fail(it);
          return;
        }
        review.isOver = false;
        review.fails(it.message);
        if (!answer) this.fail(it);
        return;
      }
      this.leavesPlan(review);
      const then = /^\/(\S+)\s*(.*)$/su.exec(answer?.then ?? "");
      if (then) this.run(then[1]!, then[2]!);
    });
  }
  /** Notes that nobody got go on in the message field. */
  private savesNotes({ unsaved }: Review) {
    if (unsaved) this.write([this.draft, unsaved].filter(Boolean).join("\n\n"), "undone");
  }
  private leavesPlan(review: Review) {
    review.isOver = true;
    this.changed();
  }

  /** Tell what the turn waits for from what the model goes on without. */
  private sorts(all: Ask[]) {
    const idOf = (it: Ask) => it.question?.id;
    const has = (id: Servo.QuestionId) => all.some((it) => idOf(it) === id);
    for (const id of this.steps.keys()) if (!has(id)) this.steps.delete(id);
    for (const order of this.own.keys()) if (!all.some((it) => it.order === order)) this.own.delete(order);
    this.closed = this.closed.filter(has);
    if (this.opened && !has(this.opened)) this.opened = null;
    const rank = (it: Ask) => this.closed.indexOf(idOf(it)!);
    const isOpen = (it: Ask) => !!this.opened && idOf(it) === this.opened;
    const asks = [...all.filter((it) => !it.isLater), ...all.filter((it) => it.isLater && isOpen(it))];
    const later = all.filter((it) => it.isLater && !isOpen(it)).sort((a, b) => rank(a) - rank(b));
    if (asks[0] && !asks[0].isLater && asks[0].order !== this.asks[0]?.order) this.stacks(asks[0].order);
    if (JSON.stringify(asks) !== JSON.stringify(this.asks)) this.asks = asks;
    if (JSON.stringify(later) !== JSON.stringify(this.waitsLater)) this.waitsLater = later;
  }

  private putOlder(blocks: Servo.Block[], hasMore: boolean) {
    this.transcript.putOlder(blocks, hasMore);
    this.seesEdits(blocks);
  }
  /** Load the blocks before the first one. */
  loadOlder() {
    const first = this.transcript.oldest;
    if (!this.transcript.hasOlder || this.isLoadingOlder || !first) return;
    const got = (it: Servo.BlockPage | Problem) => {
      this.isLoadingOlder = false;
      // Another page may have come instead, after the session was opened.
      if (!(it instanceof Problem) && this.transcript.oldest === first)
        this.putOlder(it.blocks, !!it.older);
      this.changed();
    };
    this.isLoadingOlder = true;
    this.pageBefore(first, got);
  }
  /** `heard` runs before anything that was told after the answer, which applies to it. */
  private pageBefore(before: Servo.BlockId, heard: (it: Servo.BlockPage | Problem) => void, limit?: number) {
    const what = { before, ...(limit ? { limit } : {}) };
    const { inside } = this;
    if (inside) {
      const ask = (handle: string) => this.server.callOf(handle, "view.history", { ...what, agent: inside.id }, heard);
      // One that has ended is followed again for it.
      if (this.handle && this.hasView) ask(this.handle);
      else this.open().then(ask, (error: unknown) => heard(Problem.of(error)));
    } else if (this.handle && this.hasView) this.server.callIn(this.handle, "view.history", what, heard);
    else if (this.session) this.server.call("sessions.read", { ...what, id: this.session }, heard);
    else heard({ blocks: [] });
  }

  /** Load what is older until the block `order` is there. */
  loadBack(order: number): Promise<void> {
    return new Promise((done) => {
      const next = () => {
        const first = this.transcript.oldest;
        if (!this.transcript.hasOlder || !first || orderOf(first)! <= order) return done();
        this.pageBefore(first, (it) => {
          if (it instanceof Problem) {
            this.fail(it);
            return done();
          }
          if (this.transcript.oldest === first) this.putOlder(it.blocks, !!it.older && it.blocks.length > 0);
          next();
        }, PAGE);
      };
      next();
    });
  }

  /** All that a command printed. Its file is read through the session, which is opened for it. */
  outputOf(saved: number): FullOutput {
    const { inside } = this;
    if (!inside) return new FullOutput(async (offset) => this.server.askIn(await this.open(), "output.read", { seq: saved, offset }));
    // The events of an agent have numbers of their own.
    return new FullOutput(async (offset) => {
      const handle = await inside.of.open();
      return new Promise((done, fail) =>
        this.server.callOf(handle, "output.read", { agent: inside.id, seq: saved, offset }, (it) => (it instanceof Problem ? fail(it) : done(it))));
    });
  }

  private fail(problem: Problem) {
    // It is opened again by itself.
    if (problem.code !== "gone") this.say(problem);
  }

  // Opening

  /** The handle of the session, which is opened when it is not. */
  open(answers?: Servo.Answers): Promise<string> {
    this.isQuiet = false;
    this.warn(this.unsaid.splice(0));
    this.isAttended();
    if (this.handle && this.hasView) return Promise.resolve(this.handle);
    this.opening ??= (this.inside ? this.openIn(this.inside.of) : this.reallyOpen(answers)).finally(() => {
      this.opening = null;
    });
    return this.opening;
  }

  /** It is being opened, or was, only for what is beside it. Nobody asked for it, so nothing is said of it. */
  private isQuiet = false;
  /** What there was to say of that, until something is done with the session. */
  private unsaid: Servo.Warning[] = [];
  private opensSoon: ReturnType<typeof setTimeout> | undefined;
  /** Widgets and canvases need the host of a session, so one that is looked at for a moment is opened for them. */
  opensForBeside() {
    clearTimeout(this.opensSoon);
    if (!this.desk.hasWidgets && this.stage.is !== "open" && this.widgets.all.length) this.widgets.shows([]);
    const waits = () => this.viewers > 0 && !this.inside && !!this.session && this.stage.is === "stored" && (this.desk.hasWidgets || this.canvases.areAwaited);
    if (waits())
      this.opensSoon = setTimeout(() => {
        if (!waits() || !this.isLoaded || this.server.state.is !== "ready") return;
        this.open().catch(() => this.canvases.areAwaited && this.canvases.ends());
        this.isQuiet = true;
      }, SOON);
  }

  /** Nobody asked for it but a command that waits for its browser, so Servo does not count the owner as there. */
  private isPreview = false;
  /** Open it for a command of it that waits for the browser. */
  opensForBrowser() {
    if (this.inside || !this.browser || !this.session) return;
    if (this.handle && this.stage.is === "open") return this.browser.offer(this.handle);
    // What opens it already offers the browser then.
    if (this.opening || this.stage.is !== "stored") return;
    const isPreview = this.viewers === 0;
    this.isPreview = isPreview;
    this.opening = this.reallyOpen().finally(() => {
      this.opening = null;
    });
    this.isQuiet = true;
    // The command then says that nobody opened it.
    this.opening.catch(() => {});
  }
  /** The owner does something with it, or looks at it. */
  private isAttended() {
    if (!this.isPreview) return;
    this.isPreview = false;
    this.presents();
  }

  /** Follow an agent, over the connection of its session. */
  private async openIn(of: Conversation): Promise<string> {
    const handle = await of.open();
    this.handle = handle;
    await this.view(handle);
    // That nothing follows can come with the answer, and is heard before this goes on.
    if (this.hasView) this.stands({ is: "open" });
    return handle;
  }

  private async reallyOpen(answers?: Servo.Answers): Promise<string> {
    const wasNew = this.isNew;
    this.beganHere ||= wasNew;
    this.hasListed = false;
    const asPreview = this.isPreview;
    this.stands({ is: "opening" });
    try {
      const what: Servo.OpenSession = {
        ...(answers ? { answers } : {}), ...(asPreview ? { as: "preview" } : {}), ...(this.browser ? { browser: true } : {}), ...(this.desk.host.frame ? { canvases: true } : {}),
        // Whenever it is needed again, so that its process can end while nobody looks.
        reopens: true,
        // A tab that closed and a connection that broke look the same from there.
        ...(this.desk.host.isAway ? { on_lost: "detach" } : {}),
        ...(this.session
          ? { id: this.session }
          : {
              new: {
                ...(this.isChat ? { chat: true } : { cwd: this.cwd }), effort: this.chosen.effort ?? null, mode: this.chosen.mode ?? null,
                model: this.chosen.model ?? null, ...(this.worktree ? { worktree: this.worktree } : {}),
                ...(this.base ? { base: this.base } : {}), ...this.purpose,
              },
            }),
      };
      const opening = await new Promise<Servo.Opening>((done, fail) =>
        this.server.call("sessions.open", what, (it) => {
          if (it instanceof Problem) return fail(it);
          if ("opened" in it) {
            // What the session says right after this has to find its way here.
            this.handle = it.opened.handle;
            this.desk.opened(this, it.opened.id);
          }
          done(it);
        }),
      );
      if ("needs" in opening) {
        if (this.isQuiet) throw new Problem("Servo needs an answer first", undefined, "needs");
        this.stacks("need");
        this.stands({ is: "needs", need: opening.needs });
        throw new Problem("Servo needs an answer first", undefined, "needs");
      }
      if (!("opened" in opening))
        throw new Problem("This Servo is newer than the app", "Update the app.");
      const { handle, warnings } = opening.opened;
      this.worktree = null;
      this.base = null;
      if (this.isQuiet) this.unsaid = warnings ?? [];
      else this.warn(warnings);
      if (wasNew || this.transcript.isEmpty) await this.place(handle);
      await this.view(handle);
      this.stands({ is: "open" });
      // The owner may have come to it meanwhile.
      if (asPreview && this.viewers) this.isPreview = false;
      if (asPreview) this.inView = false;
      if (asPreview && !this.isPreview) this.presents();
      for (const it of this.within.values()) if (it.viewers) it.look();
      this.desk.tellsWhoIsSeen();
      this.browser?.offer(handle);
      void this.browser?.recalls();
      this.canvases.begins();
      if (!this.inside) this.mcpViews.begins();
      return handle;
    } catch (error) {
      if (this.stage.is !== "needs") {
        this.handle = null;
        this.isPreview = false;
        this.stands({ is: this.session ? "stored" : "new" });
      }
      throw error;
    }
  }

  private stands(stage: Stage) {
    const wasNew = this.isNew;
    this.stage = stage;
    if (wasNew !== this.isNew) this.changes.starts();
    this.changed();
  }

  private warn(warnings: Servo.Warning[] | undefined) {
    const first = warnings?.[0];
    if (first) this.say(new Problem(first.message, first.hint || undefined, "warning"));
  }

  /** Ask where a new session works, which can move it into a worktree. */
  private async place(handle: string) {
    const { moved } = await this.server.askIn(handle, "place", {});
    if (moved) {
      this.moves(moved.session_id, moved.cwd ?? null);
      this.warn(moved.warnings);
    }
    if (!this.movedFrom) return;
    // What the message names was typed in the folder it had before.
    await this.server.askIn(handle, "place", { from: this.movedFrom }).catch(() => {});
    this.movedFrom = null;
  }

  private view(handle: string): Promise<void> {
    return new Promise((done, fail) => {
      // What is told after the answer applies to it, so it is taken at once.
      const got = (it: Servo.ViewMoment | Problem) => {
        if (it instanceof Problem) return fail(it);
        if (this.handle === handle) {
          this.hasView = true;
          this.isOver = false;
          this.queue = it.queue ?? [];
          this.unsent = it.unsent ?? [];
          this.shown(this.queue.map((one) => one.id));
          this.show(it.blocks, !!it.older, it.waiting, it.plan);
          this.refresh();
        }
        done();
      };
      if (this.inside) this.server.callOf(handle, "view.open", { agent: this.inside.id }, got);
      else this.server.callIn(handle, "view.open", {}, got);
    });
  }

  /** Open it once more, such as after its host crashed, or with what Servo asked for. */
  again(answers?: Servo.Answers) {
    this.open(answers).then(
      () => this.pump(),
      (error: unknown) => {
        if (this.stage.is === "needs") return;
        this.giveBack();
        this.fail(Problem.of(error));
      },
    );
  }

  /** Choose a provider first. The session goes on by itself when there is one. */
  setUp() {
    this.desk.setUp(this);
  }

  /** Leave the question alone. What waited to be sent goes back to the field. */
  dismissNeed() {
    this.stands({ is: this.session ? "stored" : "new" });
    this.giveBack();
  }

  /** Leave the question alone, with all that waited to be sent. It is still where it was written. */
  forget() {
    if (this.stage.is !== "needs") return;
    this.outbox = [];
    this.desk.sends(this, false);
    this.sending = [];
    this.stands({ is: this.session ? "stored" : "new" });
  }

  moves(id: string, cwd: string | null) {
    if (id === this.session) {
      if (cwd) this.worksIn(cwd);
      return;
    }
    this.movedFrom = this.session;
    this.desk.keepDraft(this.desk.draftKey(this), "");
    this.desk.moved(this, this.session, id);
    this.session = id;
    this.files.keepTabs();
    if (cwd) this.cwd = cwd;
    this.keepDraft();
    this.changed();
  }

  /** It had no session before, so nothing was typed elsewhere. */
  forgetMove() {
    this.movedFrom = null;
  }

  wasMoved(moved: Servo.SessionMoved) {
    const wasViewed = this.hasView;
    this.moves(moved.id, moved.cwd ?? null);
    if (wasViewed && this.handle) this.view(this.handle).catch(() => {});
  }

  hasEnded(ended: Servo.SessionEnded) {
    this.close();
    const problem = ended.problem
      ? new Problem(ended.problem.message, ended.problem.hint || undefined)
      : null;
    if (ended.how === "crashed") return this.stands({ is: "crashed", problem });
    if (problem) [this.notice, this.noticeSettings] = [problem, null];
    this.stands({ is: "stored" });
  }

  /** `servo rpc` is gone, and the host goes on. */
  wasLost() {
    this.browser?.wasLost();
    this.close();
    this.files.wasLost();
    if (this.stage.is === "open" || this.stage.is === "opening")
      this.stage = { is: this.session ? "stored" : "new" };
    this.changed();
  }

  /** Whether it belongs to no project. It works in a folder of its own, which Servo makes for its first message. */
  get isChat() {
    return this.root === CHATS;
  }
  /** Where it works, as far as there is such a folder already. */
  private get folder(): string | null {
    return this.cwd || null;
  }
  /** What the files here have to offer in a message, once they were read. */
  get listed() {
    return this.desk.listed.of(this.folder);
  }
  reads = () => this.desk.listed.read(this.folder);
  /** It was a chat, and goes on in the project at `root`. */
  becomes(root: string, cwd: string) {
    this.root = root;
    this.cwd = cwd;
    this.hasBrowser(this.desk.hasBrowser);
    this.hasMoved();
  }

  /** It goes on in another folder, whose files and branch are others. */
  private worksIn(cwd: string) {
    if (cwd === this.cwd) return;
    this.cwd = cwd;
    this.hasMoved();
  }
  private hasMoved() {
    void this.branches.read();
    void this.launch.read();
    this.files.touch();
    this.spoken.forget();
    if (this.isNew) this.changes.starts();
    else this.changes.touch();
    this.changed();
  }

  /** When the app last had it open, before now. */
  leftAt = -Infinity;
  private close() {
    this.canvases.ends();
    this.mcpViews.ends();
    if (this.handle) this.leftAt = Date.now();
    this.handle = null;
    this.hasView = false;
    for (const it of this.within.values()) it.wasLost();
    this.inView = true;
    this.isPreview = false;
    this.activity = null;
    this.asks = [];
    this.waitsLater = [];
    this.reviews(undefined);
    this.opened = null;
    this.queue = [];
    this.slash.drop();
    this.jobs.drop();
    this.browser?.isLeft();
    this.keepUnsent();
  }

  /** A session takes it for granted that its owner has it in view, until it hears otherwise. */
  private inView = true;
  private saysView: Promise<unknown> = Promise.resolve();
  isInView(is: boolean) {
    if (!this.handle || this.stage.is !== "open") return;
    if (this.viewers) this.isAttended();
    if (is === this.inView) return;
    this.inView = is;
    this.presents();
  }
  /** Tell Servo how the owner has it. */
  private presents() {
    const { handle } = this;
    if (!handle || this.stage.is !== "open") return;
    // One after the other, since Servo answers calls at the same time.
    this.saysView = this.saysView.then(async () => {
      if (this.handle === handle) await this.server.ask("sessions.present", { handle, as: this.isPreview ? "preview" : "surface", in_view: this.inView });
    }).catch(() => {});
  }

  /** Close it and end its host, unless somebody else has it open. */
  async end() {
    const { handle } = this;
    if (!handle) return;
    this.close();
    this.stands({ is: "stored" });
    await this.server.ask("sessions.close", { handle, end: true }).catch(() => {});
  }

  /** Close it when nobody looks and nothing goes on. What it said stays. */
  closeIfIdle() {
    const { handle } = this;
    if (this.inside) return this.leaveAgent();
    if (this.viewers || this.stage.is !== "open" || !handle || this.isWorking) return;
    if ([...this.within.values()].some((it) => it.viewers || it.isSending)) return;
    // Servo stores no session without a message, so this one would be gone.
    if (this.isBlank) return;
    if (this.browser?.isUsed || this.mcpViews.isBusy) return;
    if (this.asks.length || this.waitsLater.length || this.review || this.outbox.length || this.queue.length || this.undo || !this.slash.isIdle) return;
    this.close();
    this.stands({ is: "stored" });
    this.server.call("sessions.close", { handle }, () => {});
  }

  private wasLeft = false;
  /**
   * Close it if nobody has looked at it since the last time this was called. What kept it open when it was left,
   * such as that it was still being opened, can be over without a word.
   */
  closeIfLeft() {
    const isLeft = this.viewers === 0 && this.stage.is === "open" && !this.opening;
    const wasLeft = this.wasLeft;
    this.wasLeft = isLeft;
    if (!isLeft || !wasLeft) return;
    if (this.isBlank && this.session && !this.isWorking && !this.draft && !this.holdsFiles && this.slash.isIdle) {
      const { session } = this;
      void this.end();
      return this.desk.forgets(this, session);
    }
    this.closeIfIdle();
  }

  /** Follow an agent no longer. It works on. */
  private leaveAgent() {
    const { handle } = this;
    if (this.viewers || this.stage.is !== "open" || !handle || this.outbox.length) return;
    this.close();
    this.stands({ is: "stored" });
    this.server.callOf(handle, "view.close", { agent: this.inside!.id }, () => {});
  }

  // Hearing

  asked(method: string, params: unknown, answer: Answering): boolean {
    if (method === "browser.run" && this.browser) {
      void this.browser.run(params as Servo.RunBrowser).then(answer);
      return true;
    }
    return this.canvases.asked(method, params, answer) || this.undoing.some((it) => it.undo.asked(method, params, answer)) || this.slash.asked(method, params, answer);
  }

  told(method: string, params: unknown) {
    if (this.undoing.some((it) => it.undo.told(method, params)) || this.slash.told(method, params)) return;
    switch (method) {
      case "view.block": {
        const block = params as Servo.Block;
        this.arrives(block);
        this.transcript.put(block);
        this.seesEdits([block]);
        this.read();
        if (block.state === "done" && ASKS_AFTER.has(block.kind)) this.refresh();
        if (block.state === "done" && WRITES.has(block.kind)) this.filesChanged();
        return;
      }
      case "view.text": return this.transcript.grow(params as Servo.ViewText);
      case "view.removed":
        this.transcript.remove((params as Servo.ViewRemoved).id);
        return this.read();
      case "view.plan": {
        const plan = params as Servo.PlanFacts;
        this.plans(plan);
        return this.changed();
      }
      case "view.queue": {
        const waiting = params as Servo.ViewQueue;
        this.queue = waiting.queue ?? [];
        this.unsent = waiting.unsent ?? [];
        this.shown(this.queue.map((it) => it.id));
        if (this.inside) for (const it of this.queue) this.wasHeard(it.text);
        return this.changed();
      }
      case "canvas.changed": return this.canvases.changes(params as Servo.Canvases);
      case "mcp_view.changed": return this.mcpViews.changes(params as Servo.McpViews);
      case "canvas.data": return this.canvases.gives(params as Servo.CanvasData);
      case "browser.cancel": return this.browser?.cancel((params as Servo.CancelBrowser).run);
      case "state": return this.standsAs(params as Servo.State);
      case "view.agent": {
        const { agent, change } = params as Servo.AgentViewed;
        const it = this.within.get(agent);
        for (const [kind, what] of Object.entries(change)) it?.told(`view.${kind}`, what);
        return;
      }
      case "auto_merge.changed": return this.takesMerge(params as Servo.AutoMergeStatus);
      case "agent.closed": return this.within.get((params as Servo.AgentClosed).agent)?.isClosed();
      case "ui.warn": {
        const it = params as { message: string; hint?: string };
        return this.say(new Problem(it.message, it.hint || undefined, "warning"));
      }
      default:
    }
  }

  /** Nothing more comes of the agent, unless it is put back to work. What it said stays. */
  private isClosed() {
    this.hasView = false;
    this.isOver = true;
    this.stands({ is: "stored" });
  }

  private standsAs(state: Servo.State) {
    this.browser?.knows(state);
    if (state.session) {
      const title = state.session.title ?? this.title;
      const isNamed = title !== this.title;
      this.title = title;
      if (isNamed) this.desk.named(this);
      const { branch = null, cwd } = state.session;
      if (cwd) this.worksIn(cwd);
      if (branch !== this.branch) {
        this.branch = branch;
        this.merging.forgetsWork();
        this.seeksWork();
        void this.branches.read();
        this.files.touch();
        this.spoken.touch();
      }
    }
    if (state.agents) {
      this.agents = state.agents.list;
      this.hasListed = true;
      for (const it of this.agents) this.within.get(it.id)?.isAs(it);
    }
    if (state.jobs) this.jobs.run(state.jobs);
    if (state.widgets) this.widgets.shows(state.widgets);
    if (state.commands) {
      this.commands = state.commands;
      this.desk.learns(this.root, state.commands);
    }
    if (state.model) this.model = state.model;
    if (state.permissions) {
      this.mode = state.permissions.mode;
      this.hasSilentReviewer = isSilent(state.permissions.reviewer);
    }
    if (state.display)
      this.usualWay = state.display.submit_while_running === "queue" ? "queue" : "steer";
    if (state.activity) {
      const was = this.isWorking;
      const flow = JSON.stringify(this.activity?.workflow ?? null);
      this.activity = state.activity;
      if (!this.isWorking) this.transcript.rests();
      if (flow !== JSON.stringify(state.activity.workflow ?? null)) this.flow.touch();
      if (was !== this.isWorking) this.read();
      if (was && !this.isWorking) {
        this.keepUnsent();
        this.refresh();
        this.seeksWork();
        this.closeIfIdle();
        this.pageMarks.ended(state.activity.last_turn?.reason === "completed");
      }
      this.merging.looks();
    }
    this.changed();
  }

  /** Ask what it cost and how full the context is, at most every two seconds. */
  private refresh() {
    if (this.asksLater !== null || this.inside) return;
    this.asksLater = setTimeout(
      () => {
        this.asksLater = null;
        this.lastAsked = Date.now();
        if (!this.handle) return;
        this.server.callIn(this.handle, "spending.totals", {}, (it) => {
          if (it instanceof Problem || !it.totals) return;
          this.spending = it.totals;
          this.changed();
        });
        this.server.callIn(this.handle, "context.use", {}, (it) => {
          if (it instanceof Problem) return;
          this.context = it;
          this.changed();
        });
      },
      Math.max(0, 2000 - (Date.now() - this.lastAsked)),
    );
  }

  // What it changed

  get isPanelOpen() {
    return this.panel ?? this.hasChanged;
  }
  /** Whether the side panel can show `tab` here. A chat has no files, changes, or pull requests. */
  hasTab(tab: Tab): boolean {
    const widget = widgetOf(tab);
    if (widget !== null) return !!this.widgets.pageOf(widget);
    const canvas = canvasOf(tab);
    if (canvas !== null) return !!this.canvases.of(canvas);
    switch (tab) {
      case "Agents": return !this.isChat || this.agents.length > 0;
      case "Workflow": return this.hasFlow;
      case "Plan": return !!(this.review ?? this.plan ?? this.planOver);
      case "Browser": return !!this.browser;
      case "Terminal": return !!this.terminals;
      case "Pull requests": return this.repository.isShown;
      default: return !this.isChat;
    }
  }
  /** The parts that the owner opened with the `+` or a click, and those they closed. Any other comes by itself. */
  private readonly chosenTabs = new Map<Part, boolean>();
  /** Whether there is something to see in `tab` that nobody asked for. */
  private comesItself(tab: Part): boolean {
    switch (tab) {
      // What is not committed before the first message is not the session's.
      case "Changes": return !this.isNew && (this.hasChanged || (this.changes.view.kind === "session" && !!this.changes.set?.files.length));
      case "Terminal": return !!this.terminals?.all.length;
      case "Browser": return this.hasNewBrowser || !!this.browser?.leaves.length;
      case "Agents": return this.agents.length > 0;
      case "Pull requests": return this.pull !== null;
      default: return true;
    }
  }
  /** The parts that have a tab now. The one in front always does. */
  get openTabs(): Part[] {
    return TABS.filter((it) => this.hasTab(it) && (it === this.tab || (this.chosenTabs.get(it) ?? this.comesItself(it))));
  }
  /** Those that the `+` offers. */
  get closedTabs(): Part[] {
    const open = this.openTabs;
    return TABS.filter((it) => this.hasTab(it) && !open.includes(it));
  }
  /** Take the tab away, and nothing that is in it. The one before it comes to the front in its place. */
  closeTab(tab: Part) {
    if (tab === "Plan") return this.closesPlan();
    this.closesTab(tab);
    this.changed();
  }
  private closesTab(tab: Part) {
    const open = this.openTabs;
    if (this.panelTab === tab) this.tab = open[open.indexOf(tab) - 1] ?? open.find((it) => it !== tab) ?? null;
    this.chosenTabs.set(tab, false);
  }
  /** Read what the panel can show before it is asked for. That starts no session, and asks GitHub at most once a minute. */
  readsAhead() {
    if (this.isChat || this.inside) return;
    this.files.ahead();
    this.repository.ahead(this.pulls.at(this.pull));
  }
  /** What the panel shows: what was chosen here last, and the first tab before that. Null while none is open. */
  get panelTab(): Tab | null {
    // Nothing is said about them once Servo can't see them, and the browser can be turned off.
    if (this.tab && this.hasTab(this.tab)) return this.tab;
    const [part] = this.openTabs;
    const [canvas] = this.canvases.open;
    const [page] = this.widgets.tabs;
    return part ?? (canvas ? canvasTab(canvas.name) : page ? tabOf(page.name) : null);
  }
  showPanel(is: boolean, tab: Tab | null = null) {
    if (is && tab && !this.hasTab(tab) && this.isChat) return;
    this.panel = is;
    this.tab = tab ?? this.tab;
    if (is && tab && isPart(tab)) this.chosenTabs.set(tab, true);
    if (is && tab === "Terminal") this.terminals?.opened();
    this.keepsCanvases();
    if (is && this.owesLook && this.looksForChanges === null && this.panelTab !== "Files" && this.panelTab !== "Changes") this.looksAtChanges();
    this.changed();
  }
  /** Put commands at the prompt of a terminal, which comes to the front. They wait there for the owner. */
  putsInTerminal(commands: string) {
    this.terminals?.puts(commands);
    this.showPanel(true, "Terminal");
  }
  /** Show a file in the panel, among all that the session changed. */
  showChanged(path: string) {
    this.changes.seek(path);
    this.showPanel(true, "Changes");
  }
  /** It has no side panel until there is a reason for one again. */
  shutPanel() {
    this.panel = null;
    this.hasChanged = this.owesLook = false;
    this.changed();
  }
  /** The model opened its first page, or needs the owner in one. Only for that the browser opens by itself. */
  private showsBrowser(isUrgent: boolean) {
    if (isUrgent) return this.showPanel(true, "Browser");
    // It is something new, also for somebody who closed the tab before.
    this.chosenTabs.delete("Browser");
    this.browserSince = this.transcript.newest ?? 0;
    this.hasNewBrowser = !this.isPanelOpen || this.panelTab !== "Browser";
    this.changed();
  }
  /** Have a browser, or none while the owner has turned it off. */
  hasBrowser(is: boolean) {
    const { views } = this.desk;
    if (!views || is === !!this.browser) return;
    if (is) {
      this.browser = new Browser(around(this, (isUrgent) => this.showsBrowser(isUrgent)), views, () => this.server);
      if (this.handle && this.stage.is === "open") this.browser.offer(this.handle);
      void this.browser.recalls();
    } else {
      this.browser!.isOff();
      this.browser = null;
      this.hasNewBrowser = false;
      this.browserSince = null;
    }
    this.changed();
  }
  /** The owner has not looked at the browser that Servo began to use. */
  hasNewBrowser = false;
  /** After which block it did. */
  browserSince: number | null = null;
  sawBrowser() {
    if (!this.hasNewBrowser) return;
    this.hasNewBrowser = false;
    this.changed();
  }
  /** Show the page that Servo opened first. */
  opensFirst() {
    const leaf = this.browser?.first?.leaf;
    if (leaf && this.browser!.leaves.includes(leaf)) this.browser!.pick(leaf);
    this.showPanel(true, "Browser");
  }

  /** Something ran that can have changed files. */
  filesChanged(): void {
    if (this.inside) return this.inside.of.filesChanged();
    // Nothing shows those of a chat.
    if (this.isChat) return;
    this.changes.touch();
    this.files.touch();
    this.spoken.touch();
    this.seeksWork();
    // Somebody who closed the panel needs to know nothing, and who looks at the files in it is told by them.
    const isSeen = this.isPanelOpen && this.changes.view.kind === "session" && (this.panelTab === "Files" || this.panelTab === "Changes");
    if (this.hasChanged || this.looksForChanges !== null) return;
    this.owesLook = this.panel === false || isSeen;
    if (!this.owesLook) this.looksAtChanges();
  }
  private looksAtChanges() {
    this.owesLook = false;
    this.looksForChanges = setTimeout(async () => {
      const { handle } = this;
      this.hasChanged = !!handle && (await Changes.hasAny({ ask: (method, params) => this.server.askIn(handle, method, params) }));
      this.looksForChanges = null;
      if (this.hasChanged) this.changed();
    }, 500);
  }

  /** Open the dialog that puts files back, at the state before `message` when it is given. */
  openUndo(message: string | null = null) {
    if (this.undo) return;
    const undo = new Undo(this.inSession, message, (said, isDone) => {
      this.undo = null;
      if (isDone) this.filesChanged();
      if (said instanceof Problem) this.fail(said);
      else if (said) this.say(isDone ? undo.report(said) : new Problem(said, undefined, "warning"));
      else this.changed();
    });
    this.undo = undo;
    const before = Promise.all([this.undoing.at(-1)?.over, this.slash.over]);
    const mine = { undo, over: before.then(() => undo.run()) };
    this.undoing.push(mine);
    void mine.over.then(() => {
      this.undoing = this.undoing.filter((it) => it !== mine);
    });
    this.changed();
  }

  // Where it works

  /** Whether the first message gets a new worktree. */
  get makesWorktree() {
    return this.isNew && this.worktree !== null && typeof this.worktree === "object";
  }
  /** Whether the files it works on are there to be compared. A new worktree is not made yet, and starts from a commit. */
  get hasFolder() {
    return !this.isChat && !this.makesWorktree;
  }
  /** What the branch button says, or null where there is no branch. */
  get branchLabel(): string | null {
    if (this.isChat) return null;
    const { now } = this.branches;
    const current = (this.stage.is === "open" ? this.branch : null) ?? (now ? (now.current ?? null) : this.branch);
    if (now && !now.repository) return null;
    if (this.makesWorktree) return `New worktree from ${this.base ?? current ?? "here"}`;
    return current ?? (now ? "No branch" : null);
  }
  /** The branch that the menu marks: the one it is on, or that its worktree starts from. */
  get branchHere(): string | null {
    return (this.makesWorktree ? this.base : null) ?? this.branches.now?.current ?? null;
  }

  /** Begin in a new worktree, or in the folder as it is. */
  toggleWorktree() {
    this.worktree = this.makesWorktree ? null : { new: null };
    this.base = this.fromPull = null;
    this.changed();
  }

  /** Go to `branch`, or have the new worktree start from it. */
  async chooseBranch(branch: string, isNew = false) {
    if (this.isNew) this.fromPull = null;
    if (this.makesWorktree) {
      this.base = branch === this.branches.now?.current ? null : branch;
      return this.changed();
    }
    try {
      await this.branches.switchTo(branch, isNew);
      this.branch = this.branches.now?.current ?? null;
      this.filesChanged();
      this.changed();
    } catch (error) {
      this.fail(Problem.of(error));
    }
  }

  /** Begin in a new worktree of the project that starts from `base`, or in the worktree at `cwd` that is there already. */
  startsFrom(at: { base: string } | { cwd: string }, pull: string | null = null) {
    if (!this.isNew) return;
    this.fromPull = pull;
    if ("cwd" in at) {
      this.worktree = this.base = null;
      this.worksIn(at.cwd);
    } else {
      this.worksIn(this.root);
      this.worktree = { new: null };
      this.base = at.base;
    }
    this.changed();
  }

  /** Whether it can go on in a worktree of its own: it is stored, and in the project's own checkout. */
  get canMove() {
    return !this.isBlank && !!this.session && this.branches.now?.repository === true && !this.branches.now.linked;
  }

  /** Go on in a new worktree, with the files as they are. */
  async moveToWorktree() {
    const { session } = this;
    if (!session || !this.canMove) return;
    try {
      await this.branches.during("Making a worktree", async () => {
        const place = await this.server.ask("sessions.move_to_worktree", { id: session });
        this.branch = place.branch;
        this.worksIn(place.cwd);
        const hint = place.notes?.join(" ") || "The files that were not committed came along. The folder it left stays as it was.";
        this.say(new Problem(`This session works on ${place.branch} now`, hint, "done"));
      });
    } catch (error) {
      this.fail(Problem.of(error));
    }
  }

  // What goes with the message

  /** What the draft names and what goes with it. */
  private attachments = this.noneYet();
  /** Where the field wants the names of files, while it is shown. */
  putsNames: ((names: string) => void) | null = null;
  /** Go on in the field, for as long as there is one. What was attached is mostly followed by words about it. */
  toField: (() => void) | null = null;
  /** Turns the microphone in the field on or off. */
  dictates: (() => void) | null = null;
  private looking: ReturnType<typeof setTimeout> | undefined;

  private noneYet() {
    return new Attachments(() => this.server, () => this.cwd, () => this.changed());
  }

  get attached(): Attached[] {
    // An agent is told words and nothing else.
    if (this.inside) return [];
    const all = this.attachments.of(this.draft);
    return all;
  }
  /** Whether it has something that is nowhere else. */
  get holdsFiles() {
    const kept = this.isRecalled ? this.recall! : null;
    return this.isAttaching || this.marks.length > 0 || [...this.attached, ...(kept?.attachments.of(kept.draft) ?? [])].some((it) => it.path === null || !!it.excerpt || !!it.remark);
  }
  get attachedCount() {
    return this.attached.length + this.marks.length;
  }
  /** What the owner marked on a page for the message. */
  get marks(): Mark[] {
    return this.pageMarks.of(this.draft);
  }
  /** What the page calls what the message at `order` names so. */
  markedAs(tag: string, order?: number): string | undefined {
    const known = this.pageMarks.names.get(tag);
    if (known || order === undefined) return known;
    let beside: string[] = [];
    // What stands right after the message is its own.
    this.transcript.lastBlock((it, at) => {
      if (at <= order) return null;
      if (it.kind !== "outside") beside = [];
      else if (isOfPage(it.from)) beside.push(it.message);
      return undefined;
    });
    return beside.flatMap((it) => readBeside(it) ?? []).find((it) => it.tag === tag)?.name;
  }
  /** Whether the block at `order` went with a message of the owner's, which is right before it and others of its kind. */
  isBeside(order: number): boolean {
    return !!this.transcript.lastBlock((it, at) => (at < order && it.kind !== "outside" ? it.kind === "user" : undefined));
  }
  /** What went with the message at `order` and is not the owner's, by where it came from. */
  besideOf(order: number): ReadonlyMap<string, string> {
    let all = new Map<string, string>();
    this.transcript.lastBlock((it, at) => {
      if (at <= order) return null;
      // Only what stands right after it is its own.
      if (it.kind === "outside") all.set(it.from, it.message);
      else all = new Map();
      return undefined;
    });
    return all;
  }

  /** Put words where the caret is in the field. */
  puts(words: string) {
    if (this.putsNames) this.putsNames(words);
    else this.write(`${this.draft}${/\S$/u.test(this.draft) ? " " : ""}${words}`);
  }
  /** Take one of them off the message again. */
  unmark(it: Mark) {
    const without = Marks.without(this.draft, it);
    if (without !== this.draft) this.write(without);
    this.pageMarks.drop(it);
  }
  /** Show what a message names in `Files`: the file, its lines, or the folder. */
  opens({ path, lines, isFolder, name, held, ref, called }: Mention) {
    if (called) return;
    if (ref) {
      if (ref.session) this.desk.goes(ref.session);
      else if (ref.link && this.pullsIn(ref.link.repository) === this.repository) this.showsPull(ref.link.number);
      else if (ref.link) this.desk.host.openLink(ref.link.url);
      return;
    }
    const home = this.inside?.of ?? this;
    // Without a side panel a file opens in the owner's editor.
    if (home.isChat) {
      if (path !== null && !held) this.desk.host.edit(isElsewhere(path) ? path : plainPath(`${this.cwd}/${path}`));
      return;
    }
    if (held) home.files.hold(name, held.id, held.read);
    else if (path !== null) home.files.goTo(isElsewhere(path) ? path : plainPath(`${this.cwd}/${path}`), lines, isFolder);
    home.showPanel(true, "Files");
  }
  /** Show in the panel what the commit changed. */
  showsCommit(id: string) {
    const home = this.inside?.of ?? this;
    home.changes.look({ kind: "commit", id });
    home.showPanel(true, "Changes");
  }
  /** What the draft names, to draw it. */
  namedIn = (text: string): Said[] => {
    const marks = this.pageMarks.named(text);
    const names = this.attachments.named(text);
    if (!this.inside && !isShell(text)) {
      const { agents = [] } = this.listed ?? {};
      names.push(...this.attachments.agentsIn(text, (name) => agents.some((it) => it.name === name)).map((it) => calledAs("agent", it, it.path)));
      names.push(...this.skillsIn(this.attachments, text).filter((it) => !names.some((one) => one.from < it.to && one.to > it.from)).map((it) => calledAs("skill", it, it.name)));
    }
    return [...names, ...marks.map((it): Said => ({ ...it, path: text.slice(it.from + 1, it.to), isMark: true }))].sort((a, b) => a.from - b.from);
  };
  /** Files are being read for the draft. */
  get isAttaching() {
    return this.attachments.isReading;
  }

  /** Whether files can go with what is in the field. */
  get takesFiles() {
    return !this.inside && !isShell(this.draft);
  }

  /** The path of `file` in the folder that the session works in. Servo takes no file from elsewhere. */
  pathIn(file: string): string | null {
    return file.startsWith(`${this.cwd}/`) ? file.slice(this.cwd.length + 1) : null;
  }

  /** Attach what the owner dropped, pasted, or chose. */
  attach(given: Given[]) {
    if (!given.length) return;
    if (this.inside) return this.refuse(new Problem("A message to an agent can't carry files", "Write where a file is, and the agent reads it.", "warning"));
    if (isShell(this.draft)) return this.refuse(new Problem("A shell command can't carry files", "Run it first, then send them in a message.", "warning"));
    this.toField?.();
    const mine = this.attachments;
    // What was refused while these are read is still to be seen.
    const before = this.refused;
    mine.add(given, () => this.draft, (names) => {
      // The message can be gone by now, and then they go with the next one.
      if (mine !== this.attachments) for (const it of mine.of(names)) this.attachments.addAgain(it);
      this.puts(names);
    }).then(
      () => {
        if (before === this.refused) this.settles();
        const way = this.sendsThen;
        this.sendsThen = null;
        if (way) this.send(way);
      },
      (error: unknown) => {
        this.sendsThen = null;
        this.refuse(Problem.of(error));
      },
    );
    this.changed();
  }
  /** Why files did not go with the message. It is said until others do or the message is sent. */
  private refused: Problem | null = null;
  private refuse(problem: Problem) {
    this.refused = problem;
    this.say(problem);
  }
  private settles() {
    if (this.refused && this.notice === this.refused) this.say(null);
    this.refused = null;
  }
  /** The owner sent it while a file was still being read. */
  private sendsThen: Way | null = null;

  async chooseFiles() {
    this.attach(await this.desk.host.chooseFiles().catch(() => []));
  }

  /** The files and agents that `typed` can be a name of, also before a session is open. */
  async findNames(typed: string): Promise<Named> {
    const open = await this.complete({ kind: "file", typed });
    if (open) return namedOf(open);
    const listed = this.listed ? null : this.reads();
    // The folder of a chat is empty when it begins.
    const { paths } = this.isChat ? { paths: [] } : await this.server.ask("files.find", { root: this.root, text: typed });
    const under = this.cwd === this.root ? "" : `${this.cwd.slice(this.root.length + 1)}/`;
    return {
      files: paths.filter((it) => it.startsWith(under) && it !== under).map((it) => it.slice(under.length)),
      agents: (await listed, fitting(this.listed?.agents ?? [], typed, (it) => it.name)),
      isReading: false,
    };
  }
  /** The sessions that can be named here. An agent can't ask them. */
  async findSessions(typed: string): Promise<Nearby[] | null> {
    if (this.inside) return null;
    const own = await this.complete({ kind: "session", typed });
    if (!own) return nearbyIn(this.desk, this.root, this.session, typed);
    const here = nearbyOf(own);
    if (!own.rows?.some((it) => it.kind === "elsewhere")) return here;
    const all = await this.complete({ kind: "session", typed, all: true });
    const others = nearbyOf(all ?? {}, true).filter((it) => !here.some((one) => one.short === it.short));
    // The owner can have given the project another name here.
    return [...here, ...others.map((it) => {
      const row = this.desk.all.find((one) => one.id.startsWith(it.short));
      return row ? { ...it, project: this.desk.nameOf(rootOf(row)) } : it;
    })];
  }
  /** The issues and pull requests that can be named here. */
  async numbers(): Promise<Servo.Completions> {
    return (await this.complete({ kind: "reference", typed: "" })) ?? (this.isChat ? { absent: true } : null) ??
      this.server.ask("workspaces.references", { root: this.root, typed: "" });
  }

  detach(it: Attached) {
    this.write(this.attachments.without(this.draft, it));
  }

  /** Name lines of a file at the end of the draft, with what the owner says about them. */
  attachLines({ excerpt, note }: { excerpt: Servo.Excerpt; note?: string }) {
    this.names(this.attachments.addLines(excerpt), note);
  }
  /** Name something from a terminal there. */
  attachText(text: string, note?: string) {
    this.names(this.attachments.addText(text), note);
  }
  private names(name: string, note?: string) {
    this.toField?.();
    // The same lines once more say nothing new, but a note about them does.
    if (!note && this.attachments.of(this.draft).some((it) => it.tag === name)) return;
    const said = `${name} ${note ? `${note}\n` : ""}`;
    this.write(this.draft + (note && this.draft && !this.draft.endsWith("\n") ? "\n" : /\S$/u.test(this.draft) ? " " : "") + said);
  }

  // Its pull request

  /** What the panel shows of the project's pull requests. */
  readonly pulls = new PullsView();
  /** How its own comes about, and what auto-merge does with it. */
  readonly merging: Merging;
  /** How auto-merge stands, once Servo has said so. */
  merge: Servo.AutoMergeStatus | null = null;
  get repository(): Pulls {
    return this.desk.pullsOf(this.root);
  }
  /** Those of the repository `name`, its own first. */
  pullsIn(name: string): Pulls | null {
    const own = this.repository;
    return own.isShown && own.name?.toLowerCase() === name.toLowerCase() ? own : this.desk.pullsIn(name);
  }
  /** Show one of its repository in the panel. */
  showsPull(number: number) {
    this.pulls.show(number);
    this.showPanel(true, "Pull requests");
  }
  /** The name that GitHub knows the owner by. */
  get me() {
    return this.desk.me;
  }
  /** Its own pull request: of a branch that it worked on, or the one it was started from. */
  get pull(): PullMark | null {
    const worked = this.session ? this.desk.row(this.session)?.worked : undefined;
    const it = this.repository.ofWork([...(this.fromPull ? [this.fromPull] : []), ...(worked ?? [])]);
    // One that was made just now is not in the lists yet.
    const { made } = this.merging;
    return made && (!it || it.number < made.number) ? made : it;
  }
  /** The pull request of the branch that its folder is on, whoever worked there. */
  get pullHere(): PullMark | null {
    return this.repository.of(this.branch ?? this.branches.now?.current ?? null);
  }
  /** What auto-merge does about `number`, when it is one of the session's. */
  mergeOf = (number: number): Servo.AutoMergePull | null => this.merge?.pulls.find((it) => it.number === number) ?? null;
  /** Whether a pull request could be created from here, if there is something to create it for. */
  get canPull(): boolean {
    return !this.isNew && !this.inside && this.stage.is !== "needs" && this.repository.isShown && !(this.pull && isPending(this.pull.state));
  }
  /** Look for that something soon. A session that is not open stays so. */
  private seeksWork() {
    if (!this.canPull) return;
    clearTimeout(this.workLater);
    this.workLater = setTimeout(() => void (this.handle && this.merging.seeksWork()), 300);
  }
  private workLater: ReturnType<typeof setTimeout> | undefined;
  async readMerge() {
    if (this.isNew || this.inside || this.stage.is === "needs") return;
    try {
      this.takesMerge(await this.inSession.ask("auto_merge.status", {}));
    } catch {
      // Without the plugin there is none, and the pull request says the rest.
    }
  }
  private takesMerge(merge: Servo.AutoMergeStatus) {
    this.merge = merge;
    this.seeksWork();
    this.merging.looks();
    this.changed();
    this.desk.mergeChanged();
  }
  /** Turn auto-merge off for `number`, or have it go on after it stopped by itself. */
  async setsMerge(number: number, to: "stop" | "continue") {
    try {
      await this.inSession.ask(`auto_merge.${to}`, { number });
      await this.readMerge();
    } catch (error) {
      if (this.stage.is !== "needs") this.fail(Problem.of(error));
    }
  }

  /** Put lines of a pull request into the field, with a note about them. Nothing is sent. */
  attachRemark(remark: Remark, note = "") {
    const tag = this.attachments.addRemark(remark);
    this.toField?.();
    this.write(`${this.draft}${this.draft && !this.draft.endsWith("\n") ? "\n" : ""}${note} ${tag} `.replace(/(^|\n) /, "$1"));
  }

  /** What was asked for with a button, with the ID of its message, or `null` until that is made. */
  private asksSent = new Map<string, string | null>();
  /** The requests that this window sent, by the ID of their message. */
  private requests = new Map<string, Request>();
  /** Those that wait until one before them can take them in. */
  private later: Request[] = [];
  /** One that takes the place of a message in the line, which Servo is giving back. */
  joining: { id: string; request: Request } | null = null;

  /**
   * Send what a button beside a pull request asks for, in the owner's name. What is in the field stays there.
   * During a turn it waits for the next one, together with others about the same pull request.
   */
  asksToFix({ pull, all }: Request) {
    const to = this.inside?.of ?? this;
    const fresh = all.filter((it) => !to.isAskedFor(pull, it));
    if (!fresh.length) return;
    for (const it of fresh) to.asksSent.set(keyOf(pull, it), null);
    to.later.push({ pull, all: fresh });
    to.joins();
    to.changed();
  }
  /** Whether Servo has still to do all of it, or is at it. */
  hasAsked({ pull, all }: Request): boolean {
    return all.every((it) => this.isAskedFor(pull, it));
  }
  private isAskedFor(pull: number, it: ToFix): boolean {
    const id = this.asksSent.get(keyOf(pull, it));
    if (id === undefined) return false;
    if (id === null || this.sending.some((one) => one.id === id) || this.queue.some((one) => one.id === id)) return true;
    // It was read, so it is done once a turn has ended after it.
    const isOpen = this.transcript.lastBlock((block) =>
      block.kind === "turn_end" || block.kind === "failure" ? false : block.kind === "user" && block.queue_id === id ? true : undefined);
    return isOpen ?? this.isWorking;
  }
  private forgets(id: string) {
    for (const [key, one] of this.asksSent) if (one === id) this.asksSent.delete(key);
    this.requests.delete(id);
  }

  /** Send what waits in `later`, or put it to a request that waits for its turn. */
  private joins() {
    while (!this.joining) {
      const { pull } = this.later[0] ?? {};
      if (pull === undefined) return;
      const isOne = ({ id }: { id: string }) => this.requests.get(id)?.pull === pull;
      const old = this.queue.find((it) => !it.steering && isOne(it));
      // It is on its way to Servo, and comes into the line in a moment.
      if (!old && this.isWorking && this.sending.some((it) => it.waits && isOne(it))) return;
      const all = this.later.filter((it) => it.pull === pull).flatMap((it) => it.all);
      this.later = this.later.filter((it) => it.pull !== pull);
      if (!old || !this.handle) {
        this.sendsRequest({ pull, all });
        continue;
      }
      const before = this.requests.get(old.id)!;
      this.joining = { id: old.id, request: { pull, all: [...before.all, ...all] } };
      this.server.callIn(this.handle, "queue.take", { queue_id: old.id }, (it) => {
        const { request } = this.joining!;
        this.joining = null;
        if (!(it instanceof Problem)) this.queue = this.queue.filter((one) => one.id !== old.id);
        // It can have been read just now, and then only the new ones go.
        this.sendsRequest(it instanceof Problem ? { pull, all } : request);
        this.joins();
        this.changed();
      });
    }
  }
  private sendsRequest(request: Request) {
    const id = `${ASKED}${crypto.randomUUID()}`;
    this.requests.set(id, request);
    for (const it of request.all) this.asksSent.set(keyOf(request.pull, it), id);
    void this.post(written(request).text, "queue", this.noneYet(), undefined, [], id);
  }
  /** What a message asks for, when a button sent it. */
  requestOf(id: string | null | undefined, order?: number): Request | null {
    if (!id?.startsWith(ASKED)) return null;
    return this.requests.get(id) ?? (order === undefined ? null : readBack(this.besideOf(order).get(FROM_GITHUB)));
  }
  /** The commands there are here, as far as they are known. */
  get knownCommands(): Servo.SlashState[] | null {
    return this.desk.commandsFor(this);
  }
  /** Where the names of models are. */
  get manage() {
    return this.desk.manage;
  }
  /** The sessions that `/handoff` began from this one, the oldest first, with what was typed for each. */
  get handoffs(): Handoff[] {
    return this.inside || !this.session ? [] : this.desk.handedOffFrom(this.session);
  }
  /** Go to one of them. */
  goesTo(id: string) {
    const next = this.desk.conversation(id);
    if (next) this.desk.shown(next, this);
  }
  /** Show the widgets in the settings. */
  opensWidgets = () => this.desk.host.openSettings("widgets");
  /** Whether the block at `order` is what went with such a message, which shows it. */
  isOfRequest(order: number): boolean {
    return !!this.transcript.lastBlock((it, at) =>
      at >= order || it.kind === "outside" ? undefined : it.kind === "user" && this.requestOf(it.queue_id, at) !== null);
  }
  /** Show in the panel what a request is about, or all of its pull request. */
  opensToFix(pull: number, it: ToFix | null) {
    if (!this.repository.isShown) return;
    this.showPanel(true, "Pull requests");
    this.pulls.show(pull, it?.is === "comment" ? "files" : it?.is === "check" ? "checks" : "overview");
    if (it?.is === "comment") this.pulls.choose(it.remark.path);
  }

  // Saying

  /** Run a slash command. */
  run(name: string, args = "") {
    if (this.session) this.desk.takes(this.session);
    const all = this.desk.commandsFor(this) ?? [];
    const known = all.find((it) => it.name === name) ?? all.find((it) => it.aliases?.includes(name));
    this.desk.runs(this, known?.name ?? name, args.trim());
  }

  /** Run a command line in the session's folder. Servo gets what it prints. */
  async shell(command: string) {
    if (this.session) this.desk.takes(this.session);
    this.sentCount += 1;
    try {
      await this.inSession.ask("shell", { command });
    } catch (error) {
      if (!this.draft) this.write(`!${command}`);
      if (this.stage.is !== "needs") this.fail(Problem.of(error));
    }
  }

  /** Send what is in the field. During a turn, `way` says what becomes of it. */
  send(way: Way = this.usualWay) {
    const text = this.draft.trim();
    // What was marked says enough by itself.
    if ((!text && !this.marks.length) || text === "!") return;
    if (this.inside) {
      if (isShell(text) || COMMAND.test(text))
        return this.say(new Problem("Commands run in the session", "Go back to it, or begin the message with a word.", "warning"));
      this.settles();
      this.isSent(text);
      this.wrote("");
      return this.post(text, "steer", this.noneYet());
    }
    if (this.isAttaching) {
      this.sendsThen = way;
      return;
    }
    this.write(this.draft.trimEnd());
    this.write(text);
    const own = this.attachments;
    try {
      own.loadOf(text);
    } catch (error) {
      return this.refuse(Problem.of(error));
    }
    this.settles();
    this.isSent(text);
    this.attachments = this.noneYet();
    this.wrote("");
    this.browser?.giveAllBack();
    if (isShell(text)) return void this.shell(text.slice(1).trim());
    const command = COMMAND.exec(text)?.[0];
    if (!command) return this.says(text, way, own);
    // A command gets all that follows it, but several skills are a message that names them.
    const goes = () => {
      if (this.skillsIn(own, text).length > 1 && ofKind(this.knownCommands, command.slice(1)) === "Skill") return this.says(text, way, own);
      this.ofCommand = own;
      this.run(command.slice(1), text.slice(command.length));
    };
    // Only an open session says which skills there are.
    if (this.desk.saysAllFor(this) || skillsOf(text).length < 2) goes();
    else void this.open().then(goes, goes);
  }
  private skillsIn = (own: Attachments, text: string): Skill[] => own.skillsIn(text, (name) => ofKind(this.knownCommands, name) === "Skill");

  /** Send `text` as the owner's own words, with what they marked. */
  private says(text: string, way: Way, own: Attachments) {
    const marks = this.pageMarks.take(text);
    this.browser?.marksWith(null);
    this.canvases.marksWith(null);
    // What Servo did there before is not about these.
    if (marks.length) for (const { tab } of this.browser?.leaves ?? []) if (tab) tab.did = "";
    this.post(joined(text, marks), way, own, undefined, marks, undefined, true);
  }
  private isSent(text: string) {
    this.recall = null;
    this.desk.prompts.add(text);
  }
  /** What the command that ran last was typed with. */
  private ofCommand: Attachments | null = null;

  /** Send what the owner wrote outside of the window. The draft stays as it is. */
  async reply(text: string, beside: Servo.OutsideText[] = []) {
    const { notice } = this;
    const own = this.noneYet();
    own.quotes = beside;
    await this.post(text, this.usualWay, own);
    if (this.notice && this.notice !== notice && this.notice.code !== "warning") throw this.notice;
  }

  /** Send what a command has the session begin with. Only `typed` is in the owner's words. */
  begins({ text, typed = "" }: Servo.FirstMessage) {
    void this.post(text, this.usualWay, this.noneYet(), typed);
  }

  /** Send `text`. The conversation shows `line` until Servo shows it. */
  private post(text: string, way: Way, own: Attachments, line?: string, marks: Mark[] = [], id = `tauri-${crypto.randomUUID()}`, isTyped = false) {
    if (!this.slash.said?.isWorking) this.slash.hush();
    this.sentCount += 1;
    const { session } = this.inside?.of ?? this;
    if (session) this.desk.takes(session);
    // Servo takes a message with an ID it has seen as the same one, so a message that is sent again
    // after a crash is not there twice.
    const attached = line === undefined ? own : own.asArguments(text, line.replace(COMMAND, "").trim());
    const views = this.inside || this.requests.has(id) ? [] : this.mcpViews.taken();
    const letter: Letter = { id, text, way, attached, isTyped, marks, views, ...(line === undefined ? {} : { line, own }) };
    this.outbox.push(letter);
    this.desk.sends(this, true);
    const waits = this.isWorking ? (way === "steer" ? "Now" : "Next") : this.sending.length ? "Next" : null;
    this.sending = [...this.sending, { id: letter.id, text: line || (line === undefined ? text : text.split("\n", 1)[0]!), files: [...attached.of(text), ...loadFor(marks).pictures.map((it) => pictureOf(it.name, it.data))], waits }];
    this.changed();
    return this.pump();
  }

  /** A message has the ID that it was sent with as its `queue_id`. */
  private arrives = (block: Servo.Block) => {
    if (block.kind !== "user") return;
    if (this.inside) this.wasHeard(block.message);
    else if (block.queue_id) this.shown([block.queue_id]);
  };

  /** A message to an agent has no ID, so it is known by its words. */
  private wasHeard(text: string) {
    const mine = this.sending.find((it) => it.text === text.trim());
    if (mine) this.shown([mine.id]);
  }

  /** Servo shows these itself now. */
  private shown(ids: string[]) {
    for (const id of ids) if (!this.queue.some((it) => it.id === id)) this.sent.delete(id);
    if (this.sending.some((it) => ids.includes(it.id)))
      this.sending = this.sending.filter((it) => !ids.includes(it.id));
    this.joins();
  }

  /** What Servo took but never showed, such as when a hook refused it, does not stay here. */
  private keepUnsent() {
    this.sending = this.sending.filter((it) => this.outbox.some((letter) => letter.id === it.id));
  }

  /** Whether something the owner sent has not reached Servo. */
  get isSending() {
    return this.outbox.length > 0;
  }

  async pump() {
    if (this.isPumping) return;
    this.isPumping = true;
    try {
      for (let letter = this.outbox[0]; letter; letter = this.outbox[0]) {
        if (this.inside) {
          await this.tellAgent(this.inside, letter.text);
          this.outbox.shift();
          continue;
        }
        const handle = await this.open();
        const steers = this.isWorking && letter.way === "steer";
        const load = await this.upload(handle, letter);
        // Servo began anew while files were read, and gave the handle to another session.
        if (!load || this.handle !== handle) continue;
        await this.server.askIn(handle, steers ? "steer" : "send", { send_id: letter.id, text: letter.text, ...(letter.line === undefined ? {} : { typed: letter.line }), ...load });
        this.sent.set(letter.id, letter);
        this.outbox.shift();
      }
    } catch (error) {
      const problem = Problem.of(error);
      // It is sent once Servo is there again, or once the owner has answered.
      if (!this.inside && (problem.code === "gone" || problem.code === "needs")) return;
      this.giveBack();
      if (this.inside && problem.code === "gone")
        this.say(new Problem("Servo stopped while this was sent", "See whether the agent has it before you send it again.", "warning"));
      else this.fail(problem);
    } finally {
      this.isPumping = false;
      if (!this.outbox.length) this.desk.sends(this, false);
      this.joins();
      this.changed();
    }
  }

  /** An agent that has ended goes on with what it is told. */
  private async tellAgent({ of, id }: { of: Conversation; id: string }, text: string) {
    const handle = await of.open();
    await new Promise<void>((done, fail) =>
      this.server.callOf(handle, "send", { agent: id, text }, (it) => (it instanceof Problem ? fail(it) : done())),
    );
    if (this.viewers && !this.hasView) {
      this.isOver = false;
      this.look();
    }
  }

  /** What was sent and may still be taken back, by the ID of its message. */
  private sent = new Map<string, Letter>();
  /** What the owner typed for a message that waits, as far as this app sent it. */
  typedForWaiting = ({ id, text }: Servo.QueuedInput): string => this.sent.get(id)?.line || text;
  /** What a message that waits names. */
  namedByWaiting({ id, text, excerpts = [] }: Servo.QueuedInput): Said[] {
    return saidIn(text, this.sent.get(id)?.attached.of(text) ?? [], { files: excerpts });
  }
  readonly pictures = new Pictures((asked) => this.server.ask("sessions.blob", { id: this.session!, ...asked }));

  /** Give Servo the files of a message. It takes them once, so each time that it is sent they go again. */
  private async upload(handle: string, { id, text, attached, isTyped, marks, views }: Letter) {
    const request = this.requests.get(id);
    if (request) return { beside: [{ from: FROM_GITHUB, text: written(request).beside }] };
    await attached.look(text);
    if (this.handle !== handle) return null;
    const { files, excerpts, expand, beside: printed } = attached.loadOf(text, isTyped ? this.skillsIn(attached, text) : []);
    const attachments: string[] = [];
    for (const it of files) {
      if (it.data === undefined) {
        attachments.push(it.staged!);
        continue;
      }
      const taken = await this.server.askIn(handle, "attachment", { name: it.name, data_b64: it.data });
      attachments.push(taken.attachment_id);
      this.pictures.put(`sha256:${taken.sha256}`, it);
    }
    const { beside: marked, pictures } = loadFor(marks);
    const beside = [...marked, ...printed, ...views.map((it) => it.text)];
    for (const { name, data } of pictures) {
      const taken = await this.server.askIn(handle, "attachment", { name, data_b64: data });
      attachments.push(taken.attachment_id);
      this.pictures.put(`sha256:${taken.sha256}`, pictureOf(name, data));
    }
    return {
      ...(beside.length ? { beside } : {}),
      ...(attachments.length ? { attachments } : {}), ...(excerpts.length ? { excerpts } : {}),
      ...(expand.length ? { expand } : {}),
    };
  }

  /** Put what was not sent back into the field. */
  private giveBack() {
    const { outbox } = this;
    this.outbox = [];
    this.sending = [];
    for (const it of outbox.reverse()) this.letterBack(it);
  }
  private letterBack({ id, line, text, own, attached, marks, views }: Letter) {
    // Nobody typed it, so it does not go into the field. Its button is there again.
    if (this.requests.has(id)) return this.forgets(id);
    this.pageMarks.back(marks);
    this.mcpViews.back(views);
    this.comesBack(line || (marks.length ? split(text).text : text), own ?? attached);
  }
  private comesBack(text: string, own: Attachments) {
    if (this.isRecalled) {
      this.draft = this.recall!.draft;
      this.attachments = this.recall!.attachments;
    }
    this.recall = null;
    this.wrote(this.attachments.before(this.draft, text, own));
  }

  /** Do what the owner chose about the turn that failed. */
  async take(remedy: Remedy) {
    if (!this.failed || this.isTrying) return;
    if (remedy === "fixKey") {
      this.fixes = this.failed.provider;
      return this.changed();
    }
    this.isTrying = true;
    this.hasNewKey = false;
    this.read();
    try {
      const handle = await this.open();
      if (remedy === "compact") await this.server.askIn(handle, "slash.run", { name: "compact" });
      await this.server.askIn(handle, "turn.retry", {});
    } catch (error) {
      if (this.stage.is !== "needs") this.fail(Problem.of(error));
    } finally {
      this.isTrying = false;
      this.read();
    }
  }

  /** The window for the key was closed, and `isFixed` when there is another one now. */
  hasFixed(isFixed: boolean) {
    this.fixes = null;
    if (isFixed) {
      this.hasNewKey = true;
      // An open session reads the key again, and one that is not reads it when it opens.
      if (this.handle) this.server.callIn(this.handle, "reload", {}, this.heard);
    }
    this.changed();
  }

  private heard = (it: unknown) => {
    if (it instanceof Problem) this.fail(it);
  };

  stop() {
    if (this.inside) {
      const { of, id } = this.inside;
      if (of.handle && this.isWorking) this.server.callOf(of.handle, "interrupt", { agent: id }, this.heard);
      return;
    }
    if (this.handle && this.isWorking)
      this.server.callIn(this.handle, "interrupt", {}, this.heard);
  }

  /** Take a waiting message back into the field. */
  takeBack(id: string) {
    if (!this.handle) return;
    this.server.callIn(this.handle, "queue.take", { queue_id: id }, (it) => {
      if (it instanceof Problem) return this.fail(it);
      const mine = this.sent.get(id);
      this.sent.delete(id);
      if (id.startsWith(ASKED)) {
        this.forgets(id);
        return this.changed();
      }
      if (!mine) {
        const own = this.noneYet();
        const { text, notes } = split(it.text);
        const isHere = this.pageMarks.took(it.beside ?? [], notes);
        return this.comesBack(own.took(isHere ? { ...it, text } : it), own);
      }
      // The files are here, and they are given to Servo again when it is sent.
      for (const { attachment_id } of it.attachments ?? [])
        if (this.handle) this.server.callIn(this.handle, "attachment.release", { attachment_id }, () => {});
      this.pageMarks.back(mine.marks);
      if (mine.line) return this.comesBack(mine.line, mine.own ?? mine.attached);
      this.comesBack(mine.marks.length ? split(it.text).text : it.text, mine.attached);
    });
  }

  /** Send a message that an interrupted turn left behind. */
  sendUnsent(id: string) {
    if (this.handle) this.server.callIn(this.handle, "queue.send", { queue_id: id }, this.heard);
  }

  // Answering

  /** Give the answer of a card. The card goes when Servo says that it is answered. */
  answer(ask: Ask, choice: Choice, globs?: string[]) {
    this.give(globs ? answerWith(ask, choice, globs) : choice.answer);
  }

  private give(answer: Servo.Answer, then?: () => void) {
    if (!this.handle) return;
    this.server.callIn(this.handle, "answer", answer, (it) => {
      // Somebody else was first, and the card says so by going.
      if (!(it instanceof Problem)) then?.();
      else if (it.code !== "invalid") this.fail(it);
    });
  }

  /** Why `rule` can't be `glob`, or nothing when that covers what the card asks about. */
  async objection(glob: string, rule: Rule): Promise<string | null> {
    const trimmed = glob.trim();
    if (!trimmed) return "Write what to allow";
    if (hasHidden(trimmed)) return "It has a character that can't be seen";
    if (!this.handle) return "Servo is starting again";
    try {
      for (const item of rule.items) {
        const check = await this.server.askIn(this.handle, "permission.covers", {
          glob: trimmed, item, permission_id: rule.permission,
        });
        if (check.problem) return sentence(spelled(check.problem));
        if (!check.covers) return "Doesn't cover this command";
      }
      return null;
    } catch (error) {
      return Problem.of(error).message;
    }
  }

  /** Answer with the words that the owner typed on the card. */
  replyWith(ask: Ask) {
    const question = this.questionIn(ask);
    const text = this.ownFor(ask).trim();
    if (!question || !text) return;
    const steps = ask.steps && this.stepsOf(ask);
    const reply = inWords(question, text, steps?.replies[steps.at])!;
    if (ask.steps) return this.go(ask, answered(this.stepsOf(ask), reply));
    // The words are on the card until it goes, so they are still there when Servo did not get them.
    this.give({ question_id: question.id, reply });
  }
  /** What the owner typed on the card of `ask`. */
  ownFor(ask: Ask): string {
    return this.own.get(ask.order) ?? "";
  }
  writesOwn(ask: Ask, text: string) {
    this.own.set(ask.order, text);
    this.changed();
  }
  /** Refuse `ask`, and tell the model what the owner typed on its card. */
  refuses(ask: Ask) {
    const no = ask.choices[0];
    if (no) this.give(refusedWith(no, this.ownFor(ask)));
  }

  /** The question of `ask` that can be answered now: one of its steps, or none while their summary is there. */
  questionIn(ask: Ask): Question | null {
    return ask.steps ? (ask.steps[this.stepsOf(ask).at] ?? null) : (ask.question ?? null);
  }
  stepsOf(ask: Ask): Steps {
    return this.steps.get(ask.question!.id) ?? begun(ask.steps ?? []);
  }
  private go(ask: Ask, to: Steps) {
    this.steps.set(ask.question!.id, to);
    this.writesOwn(ask, wordsIn(to.replies[to.at] ?? null) ?? "");
  }
  /** Show the step `at` of `ask`. What is typed on the card answers the one that is left, and comes back there. */
  goes(ask: Ask, at: number) {
    const steps = this.stepsOf(ask);
    const { at: from, replies } = steps;
    const question = this.questionIn(ask);
    if (!question?.takesWords) return this.go(ask, { ...steps, at });
    const text = this.ownFor(ask).trim();
    const last = replies[from] ?? null;
    // Words that the owner took out are no answer any more.
    const reply = text && text !== wordsIn(last) ? inWords(question, text, last) : text || wordsIn(last) === null ? last : inWords(question, "", last);
    this.go(ask, { ...steps, at, replies: replies.map((it, n) => (n === from ? reply : it)) });
  }
  /** Give the answers to all the questions of `ask`. */
  sends(ask: Ask) {
    this.give({ question_id: ask.question!.id, reply: { answered_steps: this.stepsOf(ask).replies } });
  }

  /** Open a question that the model goes on without. */
  opensLater(ask: Ask) {
    this.opened = ask.question!.id;
    this.folded = null;
    this.read();
  }
  /** Close it again. It goes on waiting, behind the others. */
  closesLater(ask: Ask) {
    const { id } = ask.question!;
    if (this.opened !== id) return;
    this.opened = null;
    this.closed = [...this.closed.filter((it) => it !== id), id];
    this.read();
  }

  /** Answer with `choices`. What the owner typed on the card goes along. */
  choose(question: Question, choices: string[]) {
    const several = this.asks.find((it) => it.steps?.includes(question as Step));
    if (several) {
      const context = this.ownFor(several).trim() || null;
      return this.go(several, answered(this.stepsOf(several), { answered_choices: { choices, context } }));
    }
    const ask = this.asks.find((it) => it.question === question);
    const widget = ask && widgetIn(ask);
    const isOn = !!widget && ask.bar!.yes.includes(choices[0]!);
    this.give({
      question_id: question.id, reply: { answered_choices: { choices, context: (ask && this.ownFor(ask).trim()) || null } },
    }, isOn ? () => {
      this.slash.sayOf("widgets", `The widget ${widget} is on. You can turn it off in Settings`);
      this.desk.readWidgets();
    } : undefined);
  }
  /** Have Servo show the program of the widget that `ask` is about. */
  looksInto(ask: Ask) {
    this.widgets.holds(ask);
    this.choose(ask.question!, [ask.bar!.look!]);
  }

  decline(question: Question) {
    this.give({ question_id: question.id, reply: "declined" });
  }

  // Model, effort, and mode

  async set(what: Chosen) {
    if (this.isNew) {
      this.chosen = { ...this.chosen, ...(what.model ? { effort: undefined } : {}), ...what };
      return this.changed();
    }
    try {
      const handle = await this.open();
      if (what.model) await this.server.askIn(handle, "set", { model: what.model });
      if (what.effort) await this.server.askIn(handle, "set", { effort: what.effort });
      if (what.mode) await this.server.askIn(handle, "set", { mode: what.mode });
    } catch (error) {
      this.fail(Problem.of(error));
    }
  }

  /** How hard its model can think, and how hard it does. */
  efforts(offers: Servo.ModelOffers | null): { levels: string[]; current: string | null } {
    const { now } = this;
    const name = now.model ?? offers?.current;
    const known = offers?.providers
      .flatMap((it) => it.models.map((model) => ({ model, name: `${it.name}/${model.id}` })))
      .find((it) => it.name === name)?.model;
    return {
      levels: (!this.isNew && this.model?.reasoning.supported) || known?.efforts || [],
      current: now.effort ?? known?.effort ?? null,
    };
  }

  spent = (): Promise<Servo.Spent> => this.inSession.ask("spending", {});

  /** What could be meant by typed words. It answers nothing while no session is open. */
  async complete(what: Servo.Complete): Promise<Servo.Completions | null> {
    if (!this.handle || !this.hasView) return null;
    return this.server.askIn(this.handle, "complete", what).catch(() => null);
  }

  /** The models that this session could ask. */
  offers(): Promise<Servo.ModelOffers> {
    if (this.handle && this.hasView) return this.server.askIn(this.handle, "session.models", {});
    const { folder } = this;
    return this.server.ask("models.list", { cwd: folder }).then((it) => {
      this.desk.offers.set(folder ?? "", it);
      return it;
    });
  }
  /** Those that were found in its folder the last time, to show until they are read again. */
  get knownOffers(): Servo.ModelOffers | null {
    return this.desk.offers.get(this.folder ?? "") ?? null;
  }

  /** Read what it starts with, as long as it has not begun. */
  readUsual() {
    const { cwd } = this;
    if (!this.isNew) return;
    this.server.call("config.app", { cwd: this.folder }, (it) => {
      if (cwd !== this.cwd) return;
      this.usualMode = (it instanceof Problem ? null : it.permission_mode) ?? null;
      this.hasUsual = true;
      this.changed();
    });
  }

  /** Work in another project, or in none with `CHATS`, before the first message. */
  chooseRoot(root: string) {
    if (!this.isNew || root === this.root) return;
    this.desk.keepDraft(this.desk.draftKey(this), "");
    this.root = root;
    this.cwd = folderIn(root);
    this.hasBrowser(this.desk.hasBrowser);
    this.chosen = {};
    this.worktree = null;
    this.base = null;
    void this.branches.read();
    this.files.touch();
    this.spoken.forget();
    this.changes.starts();
    this.usualMode = null;
    this.hasUsual = false;
    this.attachments.moves();
    if (this.draft) return this.wrote(this.draft);
    this.restore(this.desk.draftOf(this.desk.draftKey(this)));
    this.wrote(this.draft);
  }
}

/** Where a new session at `root` works. That of a chat is not known before Servo makes it. */
const folderIn = (root: string) => (root === CHATS ? "" : root);

/** Whether an agent works, or waits for its turn to. */
export const isLive = (it: Servo.AgentInfo) => it.state === "running" || it.state === "queued";

/** The agents that `id` is below, the first one first. */
export const aboveOf = (id: string, agents: Servo.AgentInfo[]) =>
  agents.filter((it) => id.startsWith(`${it.id}.`)).sort((a, b) => a.id.length - b.id.length);
/** What its browser needs to know of `at`, as it is at that time. */
const pictureOf = (name: string, data: string): Attached => ({ tag: `@${name}`, name, path: null, is: "picture", data, media: "image/png" });

const around = (at: Conversation, shows: (isUrgent: boolean) => void) => ({
  shows,
  get session() { return at.session; },
  get root() { return at.root; },
  get handle() { return at.handle; },
  get draft() { return at.draft; },
  marks: at.pageMarks,
});

/** What costs something, or fills the context. */
const ASKS_AFTER = new Set(["reply", "command", "turn_end", "agent", "note"]);

/** What can change files, beside the owner. */
const WRITES = new Set(["command", "shell", "agent", "turn_end"]);
