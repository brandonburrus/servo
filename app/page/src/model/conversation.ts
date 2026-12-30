import type * as Servo from "servo-protocol";
import { type Ask, type Choice, type Question, type Rule, answerWith, askOf } from "./ask";
import { Changes } from "./changes";
import type { Desk } from "./desk";
import { type Failed, type Remedy, failedBy } from "./failed";
import { hasHidden, spelled } from "./seen";
import { Problem } from "./server";
import { Slash } from "./slash";
import { Store } from "./store";
import { Transcript } from "./transcript";
import { COMMAND, isShell } from "./typed";
import { type Answering, type Asks, Undo } from "./undo";
import { capital } from "./words";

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

/** What a message sent during a turn does. */
export type Way = "steer" | "queue";
export const otherWay = (way: Way): Way => (way === "steer" ? "queue" : "steer");

interface Letter {
  id: string;
  text: string;
  /** What the owner typed for it, when that is not the text. */
  line?: string;
  way: Way;
  excerpts: Servo.Excerpt[];
}

/** A message that is on its way. `waits` is what it waits for during a turn, and null when it begins one. */
export interface Sending {
  id: string;
  text: string;
  waits: "Now" | "Next" | null;
}

interface Chosen {
  model?: string | undefined;
  effort?: string | undefined;
  mode?: Servo.PermissionMode | undefined;
}

/** One session as the app shows it, or one that has not begun. */
export class Conversation extends Store {
  session: string | null = null;
  title: string | null = null;
  branch: string | null = null;
  stage: Stage = { is: "new" };
  /** Something the owner should know, above the field until they close it. */
  notice: Problem | null = null;

  readonly transcript = new Transcript();
  isLoaded = false;
  isLoadingOlder = false;
  /** What waits for the owner, the oldest first. */
  asks: Ask[] = [];
  queue: Servo.QueuedInput[] = [];
  unsent: Servo.UnsentInput[] = [];
  /** The newest turn, when it failed and nothing has happened since. */
  failed: Failed | null = null;

  activity: Servo.ActivityState | null = null;
  model: Servo.ModelState | null = null;
  mode: Servo.PermissionMode | null = null;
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
  readonly changes = new Changes(this.inSession);
  agents: Servo.AgentInfo[] = [];
  /** What can be run here, once Servo said so. */
  commands: Servo.SlashState[] | null = null;
  /** Whether the owner opened or closed the side panel for it. Until then it opens at the first changed file. */
  panel: boolean | null = null;
  private hasChanged = false;
  private looksForChanges: ReturnType<typeof setTimeout> | null = null;
  /** The dialog that puts files back, while it is open. */
  undo: Undo | null = null;
  /** The commands behind those dialogs that have not ended, the oldest first. Servo runs one at a time. */
  private undoing: { undo: Undo; over: Promise<void> }[] = [];
  /** The slash command that runs, and the dialogs of it. */
  readonly slash = new Slash({
    ask: this.inSession.ask,
    ended: () => this.closeIfIdle(),
    free: () => Promise.all(this.undoing.map((it) => it.over)),
    fails: (problem, line) => {
      if (line && !this.draft) this.write(line);
      if (this.stage.is !== "needs") this.fail(problem);
    },
    fill: (text) => {
      if (!this.draft) this.write(text);
    },
    submit: (text, line) => {
      (this.goesOnIn ?? this).post(text, this.usualWay, line);
      this.goesOnIn = null;
    },
    switches: async (to) => {
      const next = await this.desk.switches(this, to);
      this.goesOnIn = next;
      return { id: next.session!, cwd: next.cwd };
    },
  });
  /** The session that the running command changed to. What it sends goes there. */
  private goesOnIn: Conversation | null = null;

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
  /** A turn that failed is being tried again. */
  private isTrying = false;
  private movedFrom: string | null = null;
  private lastAsked = -Infinity;
  private asksLater: ReturnType<typeof setTimeout> | null = null;

  private beganHere = false;
  /** Where a command wants a new session to work. */
  private worktree: Servo.WorktreeChoice | null = null;

  private constructor(private readonly desk: Desk, public cwd: string, public root: string) {
    super();
    this.draft = "";
  }

  static fresh(root: string, desk: Desk): Conversation {
    const it = new Conversation(desk, root, root);
    it.draft = desk.draftOf(desk.draftKey(it));
    return it;
  }

  /** One that begins without a message, as a command asks for it. */
  static begun(root: string, cwd: string, worktree: Servo.WorktreeChoice | null, desk: Desk): Conversation {
    const it = new Conversation(desk, cwd, root);
    it.worktree = worktree;
    return it;
  }

  /** The conversation of an agent, which is only read. */
  static ofAgent(session: string, at: Conversation): Conversation {
    const it = new Conversation(at.desk, at.cwd, at.root);
    it.session = session;
    it.stage = { is: "stored" };
    it.transcript.detail = at.transcript.detail;
    return it;
  }

  static stored(row: Servo.SessionRow, desk: Desk): Conversation {
    const it = new Conversation(desk, row.cwd, row.root ?? row.cwd);
    it.session = row.id;
    it.title = row.title ?? null;
    it.branch = row.branch ?? null;
    it.storedModel = `${row.provider}/${row.model}`;
    it.stage = { is: "stored" };
    it.draft = desk.draftOf(row.id);
    return it;
  }

  private get server() {
    return this.desk.server;
  }
  get modelName() {
    return this.model?.name ?? this.storedModel;
  }
  get isWorking() {
    return this.activity?.phase === "working";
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

  write(text: string) {
    this.draft = text;
    this.desk.keepDraft(this.desk.draftKey(this), text);
    this.changed();
  }

  say(notice: Problem | null) {
    this.notice = notice;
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
    if (this.stage.is !== "stored" || !session) return;
    if (this.desk.isRunning(session)) return void this.open().catch(() => {});
    this.server.call("sessions.read", { id: session }, (it) => {
      if (this.stage.is !== "stored") return;
      if (it instanceof Problem) this.fail(it);
      else this.show(it.blocks, !!it.older);
    });
  }

  private show(blocks: Servo.Block[], older: boolean) {
    blocks.forEach(this.arrives);
    this.transcript.show(blocks, older);
    this.isLoaded = true;
    this.read();
  }

  /** Find out what waits, and whether the newest turn failed. */
  private read() {
    const ran = (call: Servo.CallId) =>
      this.transcript.lastBlock((it) =>
        it.kind === "command" && it.call_id === call ? it : undefined,
      );
    const asks = this.transcript.waiting.flatMap((it) => askOf(it, ran) ?? []);
    if (JSON.stringify(asks) !== JSON.stringify(this.asks)) this.asks = asks;
    this.failed =
      this.isWorking || this.isTrying
        ? null
        : (this.transcript.lastBlock((it, order): Failed | null | undefined => {
            if (["turn_end", "note", "warning", "hook"].includes(it.kind)) return undefined;
            return it.kind === "failure" ? failedBy(it, order) : null;
          }) ?? null);
    this.changed();
  }

  /** Load the blocks before the first one. */
  loadOlder() {
    const first = this.transcript.oldest;
    if (!this.transcript.hasOlder || this.isLoadingOlder || !first) return;
    const got = (it: Servo.BlockPage | Problem) => {
      this.isLoadingOlder = false;
      // Another page may have come instead, after the session was opened.
      if (!(it instanceof Problem) && this.transcript.oldest === first)
        this.transcript.putOlder(it.blocks, !!it.older);
      this.changed();
    };
    this.isLoadingOlder = true;
    if (this.handle && this.hasView)
      this.server.callIn(this.handle, "view.history", { before: first }, got);
    else if (this.session)
      this.server.call("sessions.read", { before: first, id: this.session }, got);
    else this.isLoadingOlder = false;
  }

  private fail(problem: Problem) {
    // It is opened again by itself.
    if (problem.code !== "gone") this.say(problem);
  }

  // Opening

  /** The handle of the session, which is opened when it is not. */
  open(answers?: Servo.Answers): Promise<string> {
    if (this.handle && this.hasView) return Promise.resolve(this.handle);
    this.opening ??= this.reallyOpen(answers).finally(() => {
      this.opening = null;
    });
    return this.opening;
  }

  private async reallyOpen(answers?: Servo.Answers): Promise<string> {
    const wasNew = this.isNew;
    this.beganHere ||= wasNew;
    this.stands({ is: "opening" });
    try {
      const what: Servo.OpenSession = {
        ...(answers ? { answers } : {}),
        ...(this.session
          ? { id: this.session }
          : {
              new: {
                cwd: this.cwd, effort: this.chosen.effort ?? null, mode: this.chosen.mode ?? null,
                model: this.chosen.model ?? null, ...(this.worktree ? { worktree: this.worktree } : {}),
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
        this.stands({ is: "needs", need: opening.needs });
        throw new Problem("Servo needs an answer first", undefined, "needs");
      }
      if (!("opened" in opening))
        throw new Problem("This Servo is newer than the app", "Update the app.");
      const { handle, warnings } = opening.opened;
      this.warn(warnings);
      if (wasNew || this.transcript.isEmpty) await this.place(handle);
      await this.view(handle);
      this.stands({ is: "open" });
      return handle;
    } catch (error) {
      if (this.stage.is !== "needs") {
        this.handle = null;
        this.stands({ is: this.session ? "stored" : "new" });
      }
      throw error;
    }
  }

  private stands(stage: Stage) {
    this.stage = stage;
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
    return new Promise((done, fail) =>
      // What is told after the answer applies to it, so it is taken at once.
      this.server.callIn(handle, "view.open", {}, (it) => {
        if (it instanceof Problem) return fail(it);
        if (this.handle === handle) {
          this.hasView = true;
          this.queue = it.queue ?? [];
          this.unsent = it.unsent ?? [];
          this.shown(this.queue.map((one) => one.id));
          this.show(it.blocks, !!it.older);
          this.refresh();
        }
        done();
      }),
    );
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

  /** Leave the question alone. What waited to be sent goes back to the field. */
  dismissNeed() {
    this.stands({ is: this.session ? "stored" : "new" });
    this.giveBack();
  }

  moves(id: string, cwd: string | null) {
    if (id === this.session) return;
    this.movedFrom = this.session;
    const { draft } = this;
    this.desk.keepDraft(this.desk.draftKey(this), "");
    this.desk.moved(this, this.session, id);
    this.session = id;
    if (cwd) this.cwd = cwd;
    this.desk.keepDraft(id, draft);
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
    if (problem) this.notice = problem;
    this.stands({ is: "stored" });
  }

  /** `servo rpc` is gone, and the host goes on. */
  wasLost() {
    this.close();
    if (this.stage.is === "open" || this.stage.is === "opening")
      this.stage = { is: this.session ? "stored" : "new" };
    this.changed();
  }

  private close() {
    this.handle = null;
    this.hasView = false;
    this.activity = null;
    this.asks = [];
    this.queue = [];
    this.slash.drop();
    this.keepUnsent();
  }

  /** Close it when nobody looks and nothing goes on. What it said stays. */
  closeIfIdle() {
    const { handle } = this;
    if (this.viewers || this.stage.is !== "open" || !handle || this.isWorking) return;
    // Servo stores no session without a message, so this one would be gone.
    if (this.isBlank) return;
    if (this.asks.length || this.outbox.length || this.queue.length || this.undo || !this.slash.isIdle) return;
    this.close();
    this.stands({ is: "stored" });
    this.server.call("sessions.close", { handle }, () => {});
  }

  // Hearing

  asked(method: string, params: unknown, answer: Answering): boolean {
    return this.undoing.some((it) => it.undo.asked(method, params, answer)) || this.slash.asked(method, params, answer);
  }

  told(method: string, params: unknown) {
    if (this.undoing.some((it) => it.undo.told(method, params)) || this.slash.told(method, params)) return;
    switch (method) {
      case "view.block": {
        const block = params as Servo.Block;
        this.arrives(block);
        this.transcript.put(block);
        this.read();
        if (block.state === "done" && ASKS_AFTER.has(block.kind)) this.refresh();
        if (block.state === "done" && WRITES.has(block.kind)) this.filesChanged();
        return;
      }
      case "view.text": return this.transcript.grow(params as Servo.ViewText);
      case "view.removed":
        this.transcript.remove((params as Servo.ViewRemoved).id);
        return this.read();
      case "view.queue": {
        const waiting = params as Servo.ViewQueue;
        this.queue = waiting.queue ?? [];
        this.unsent = waiting.unsent ?? [];
        this.shown(this.queue.map((it) => it.id));
        return this.changed();
      }
      case "state": return this.standsAs(params as Servo.State);
      case "ui.warn": {
        const it = params as { message: string; hint?: string };
        return this.say(new Problem(it.message, it.hint || undefined, "warning"));
      }
      default:
    }
  }

  private standsAs(state: Servo.State) {
    if (state.session) {
      const title = state.session.title ?? this.title;
      const isNamed = title !== this.title;
      this.title = title;
      if (isNamed) this.desk.named(this);
      this.branch = state.session.branch ?? null;
      this.cwd = state.session.cwd ?? this.cwd;
    }
    if (state.agents) this.agents = state.agents.list;
    if (state.commands) {
      this.commands = state.commands;
      this.desk.learns(this.root, state.commands);
    }
    if (state.model) this.model = state.model;
    if (state.permissions) this.mode = state.permissions.mode;
    if (state.display)
      this.usualWay = state.display.submit_while_running === "queue" ? "queue" : "steer";
    if (state.activity) {
      const was = this.isWorking;
      this.activity = state.activity;
      if (was !== this.isWorking) this.read();
      if (was && !this.isWorking) {
        this.keepUnsent();
        this.refresh();
        this.closeIfIdle();
      }
    }
    this.changed();
  }

  /** Ask what it cost and how full the context is, at most every two seconds. */
  private refresh() {
    if (this.asksLater !== null) return;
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
  showPanel(is: boolean) {
    this.panel = is;
    this.changed();
  }

  /** Something ran that can have changed files. */
  filesChanged() {
    this.changes.touch();
    if (this.panel !== null || this.hasChanged || this.looksForChanges !== null) return;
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

  // Lines of files that go with the message

  /** What is named in the field and goes with it. */
  private attached = new Map<string, Servo.Excerpt>();
  get attachedCount() {
    return this.excerptsIn(this.draft).length;
  }

  /** Name lines of a file at the end of the draft, with what the owner says about them. */
  attachLines({ excerpt, note }: { excerpt: Servo.Excerpt; note?: string }) {
    const mention = this.attach(excerpt);
    // The same lines once more say nothing new, but a note about them does.
    if (!note && names(this.draft, mention)) return;
    const said = `${mention} ${note ? `${note}\n` : ""}`;
    this.write(this.draft + (note && this.draft && !this.draft.endsWith("\n") ? "\n" : /\S$/u.test(this.draft) ? " " : "") + said);
  }
  private attach(excerpt: Servo.Excerpt): string {
    const { path, first, last } = excerpt;
    const lines = `:${first}${last > first ? `-${last}` : ""}`;
    const isOther = (it: Servo.Excerpt | undefined) => !!it && (it.path !== path || !!it.old !== !!excerpt.old);
    // Two files of one name are told apart by their folder.
    let mention = `@${path.split("/").at(-1)}${lines}`;
    for (let name = path; isOther(this.attached.get(mention)); name = `./${name}`) mention = `@${name}${lines}`;
    this.attached.set(mention, excerpt);
    return mention;
  }
  private excerptsIn(text: string): Servo.Excerpt[] {
    return [...this.attached].flatMap(([mention, it]) => (names(text, mention) ? [it] : []));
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
    if (!text || text === "!") return;
    this.write("");
    if (isShell(text)) return void this.shell(text.slice(1).trim());
    const command = COMMAND.exec(text)?.[0];
    if (command) return this.run(command.slice(1), text.slice(command.length));
    this.post(text, way);
  }

  /** Send `text`. The conversation shows `line` until Servo shows it. */
  private post(text: string, way: Way, line?: string) {
    if (!this.slash.said?.isWorking) this.slash.hush();
    this.sentCount += 1;
    if (this.session) this.desk.takes(this.session);
    // Servo takes a message with an ID it has seen as the same one, so a message that is sent again
    // after a crash is not there twice.
    const excerpts = this.excerptsIn(text);
    const letter: Letter = { id: `tauri-${crypto.randomUUID()}`, text, way, excerpts, ...(line ? { line } : {}) };
    this.outbox.push(letter);
    const waits = this.isWorking ? (way === "steer" ? "Now" : "Next") : this.sending.length ? "Next" : null;
    this.sending = [...this.sending, { id: letter.id, text: line ?? text, waits }];
    this.changed();
    void this.pump();
  }

  /** A message has the ID that it was sent with as its `queue_id`. */
  private arrives = (block: Servo.Block) => {
    if (block.kind === "user" && block.queue_id) this.shown([block.queue_id]);
  };

  /** Servo shows these itself now. */
  private shown(ids: string[]) {
    if (this.sending.some((it) => ids.includes(it.id)))
      this.sending = this.sending.filter((it) => !ids.includes(it.id));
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
        const handle = await this.open();
        const steers = this.isWorking && letter.way === "steer";
        const input = { send_id: letter.id, text: letter.text, ...(letter.excerpts.length ? { excerpts: letter.excerpts } : {}) };
        await this.server.askIn(handle, steers ? "steer" : "send", input);
        this.outbox.shift();
      }
    } catch (error) {
      const problem = Problem.of(error);
      // It is sent once Servo is there again, or once the owner has answered.
      if (problem.code === "gone" || problem.code === "needs") return;
      this.giveBack();
      this.fail(problem);
    } finally {
      this.isPumping = false;
      this.changed();
    }
  }

  /** Put what was not sent back into the field. */
  private giveBack() {
    const texts = [...this.outbox.map((it) => it.line ?? it.text), this.draft].filter(Boolean);
    this.outbox = [];
    this.sending = [];
    this.write(texts.join("\n\n"));
  }

  /** Do what the owner chose about the turn that failed. */
  async take(remedy: Remedy) {
    if (!this.failed || this.isTrying) return;
    this.isTrying = true;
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

  private heard = (it: unknown) => {
    if (it instanceof Problem) this.fail(it);
  };

  stop() {
    if (this.handle && this.isWorking)
      this.server.callIn(this.handle, "interrupt", {}, this.heard);
  }

  /** Take a waiting message back into the field. */
  takeBack(id: string) {
    if (!this.handle) return;
    this.server.callIn(this.handle, "queue.take", { queue_id: id }, (it) => {
      if (it instanceof Problem) return this.fail(it);
      it.excerpts?.forEach((one) => this.attach(one));
      this.write([it.text, this.draft].filter(Boolean).join("\n\n"));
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

  private give(answer: Servo.Answer) {
    if (!this.handle) return;
    this.server.callIn(this.handle, "answer", answer, (it) => {
      // Somebody else was first, and the card says so by going.
      if (it instanceof Problem && it.code !== "invalid") this.fail(it);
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
        if (check.problem) return capital(spelled(check.problem));
        if (!check.covers) return "Doesn't cover this command";
      }
      return null;
    } catch (error) {
      return Problem.of(error).message;
    }
  }

  /** Answer in the owner's own words, which come back when Servo does not take them. */
  replyWith(question: Question, text: string) {
    if (!this.handle) return;
    this.write("");
    const reply: Servo.QuestionReply = question.choices.length
      ? { answered_choices: { choices: [], context: text } }
      : { answered: text };
    this.server.callIn(this.handle, "answer", { question_id: question.id, reply }, (it) => {
      if (!(it instanceof Problem)) return;
      this.write([text, this.draft].filter(Boolean).join("\n\n"));
      this.fail(it);
    });
  }

  choose(question: Question, choices: string[]) {
    this.give({
      question_id: question.id, reply: { answered_choices: { choices, context: null } },
    });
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
    const name = (this.isNew ? this.chosen.model : null) ?? this.modelName ?? offers?.current;
    const known = offers?.providers
      .flatMap((it) => it.models.map((model) => ({ model, name: `${it.name}/${model.id}` })))
      .find((it) => it.name === name)?.model;
    return {
      levels: (!this.isNew && this.model?.reasoning.supported) || known?.efforts || [],
      current: (this.isNew ? (this.chosen.effort ?? known?.effort) : this.model?.reasoning.effort) ?? null,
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
    return this.handle && this.hasView
      ? this.server.askIn(this.handle, "session.models", {})
      : this.server.ask("models.list", { cwd: this.cwd });
  }

  /** Work in another project, before the first message. */
  chooseRoot(root: string) {
    if (!this.isNew || root === this.root) return;
    const { draft } = this;
    this.desk.keepDraft(this.desk.draftKey(this), "");
    this.root = root;
    this.cwd = root;
    this.chosen = {};
    this.write(draft || this.desk.draftOf(this.desk.draftKey(this)));
  }
}

/** Whether `text` has `mention` as it is, and not as the start of another one. */
const names = (text: string, mention: string) => {
  for (let at = text.indexOf(mention); at >= 0; at = text.indexOf(mention, at + 1))
    if (!/[\d-]/u.test(text[at + mention.length] ?? "")) return true;
  return false;
};

/** What costs something, or fills the context. */
const ASKS_AFTER = new Set(["reply", "command", "turn_end", "agent", "note"]);

/** What can change files, beside the owner. */
const WRITES = new Set(["command", "shell", "agent", "turn_end"]);
