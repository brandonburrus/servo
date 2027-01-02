import type * as Servo from "servo-protocol";
import { Problem } from "./server";
import { Store } from "./store";
import type { Answering, Asks } from "./undo";
import { SOON } from "./soon";
import { capital, sentence } from "./words";

/** One dialog. The newest one is on top. */
export type Sheet = { key: number } & (
  /** What a command shows. While it `takes` acts, the command goes on. */
  | { is: "page"; id: number; title: string; content: Servo.ShownContent; takes: boolean; said: string | null }
  /** What a command asks on its page. */
  | { is: "question"; page: number; title: string; question: Servo.PageQuestion; hasPreviews: boolean }
  | { is: "pick"; title: string; items: Servo.PickItem[] }
  | { is: "models"; offers: Servo.ModelOffers }
  | { is: "form"; form: Servo.InputForm }
  | { is: "ask"; question: string }
  | { is: "agent"; agent: string }
  | { is: "text"; title: string; text: string }
);
export type SheetOf<K extends Sheet["is"]> = Extract<Sheet, { is: K }>;
type New<T> = T extends unknown ? Omit<T, "key"> : never;

/** A line above the message field, from the command `name`. */
export interface Said {
  name: string;
  text: string;
  isWorking: boolean;
}

/** A question beside the conversation, and what came of it. */
export interface Side {
  /** Servo's name for it, once it has one. */
  id: number | null;
  question: string;
  text: string | null;
  problem: Problem | null;
}
const waits = (it: Side | null) => !!it && it.text === null && !it.problem;

/** What a command needs of the conversation that it runs in. */
export interface Around extends Asks {
  /** Say what is wrong. `line` is the command, when it did nothing. */
  fails(problem: Problem, line: string | null): void;
  submit(text: string, line: string): void;
  fill(text: string): void;
  /** Show another session. It answers with the one it opened. */
  switches(to: Servo.SwitchTo): Promise<Servo.Switched>;
  /** The dialogs of the session that the command changed to, which is the one on screen. */
  wentTo(): Slash | null;
  /** Show the page that a command opens in a tab of its own, as a plan or that of a widget. It answers whether there is one. */
  showsPage(command: string, page: Servo.ShowPage): boolean;
  /** Settles when nothing else of the app has Servo run a command. */
  free(): Promise<unknown>;
  ended(): void;
}

/** Text that is no longer than this stands above the field, and a longer one in a dialog. */
const MOST_ON_A_LINE = 220;
const isLine = (text: string) => text.length <= MOST_ON_A_LINE && !/\n|^[#>|]/u.test(text);

/** The slash command that runs in a conversation, and what it and the ones before it show. */
export class Slash extends Store {
  sheets: Sheet[] = [];
  said: Said | null = null;
  /** The side question asked last. Hiding its panel keeps it. */
  side: Side | null = null;
  isSideOpen = false;
  /** Its answer came while the panel was closed. */
  hasUnreadSide = false;
  /** What is typed for the next one. */
  sideDraft = "";
  /** Counts how often the owner called for the panel, whose field then takes the keyboard. */
  sideCalls = 0;
  running: { name: string; line: string; isEnding: boolean } | null = null;
  /** Settles when the command that runs has ended. */
  over: Promise<void> = Promise.resolve();

  private answers = new Map<number, (it: object | Problem) => void>();
  private keys = 0;
  /** What is sent once the command has ended. */
  private submitted: { text: string; line: string }[] = [];

  constructor(private readonly around: Around) {
    super();
  }

  get isIdle() {
    return !this.running && !this.sheets.length && !waits(this.side);
  }

  run(name: string, args = ""): Promise<void> {
    const line = `/${name}${args ? ` ${args}` : ""}`;
    if (this.running && !this.running.isEnding) {
      this.around.fails(new Problem(`/${this.running.name} is still running`, "Wait for it, or stop it.", "warning"), line);
      return Promise.resolve();
    }
    // Servo runs one at a time, and one whose page was closed can take a moment to end.
    const before = this.over;
    this.over = before.then(() => this.around.free()).then(() => this.really(name, args, line));
    return this.over;
  }

  private async really(name: string, args: string, line: string) {
    const mine = { name, line, isEnding: false };
    this.running = mine;
    this.said = null;
    if (name === "btw" && args) this.beginSide(args);
    this.changed();
    // A command that is quick says nothing of itself.
    const slow = setTimeout(() => {
      if (this.running === mine && !this.said && !this.sheets.length && !this.isSideOpen) this.say(`Running /${name}`, true);
    }, SOON);
    let problem: Problem | null = null;
    let isDone = false;
    try {
      const ended = await this.around.ask("slash.run", { name, args });
      isDone = ended.outcome === "done";
    } catch (error) {
      problem = Problem.of(error);
    }
    clearTimeout(slow);
    if (this.running !== mine) return;
    this.running = null;
    this.stopSaying();
    // Servo waits for an answer to each page, also after the command is over.
    for (const it of this.sheets) if (this.answers.has(it.key) && it.is !== "agent") this.close(it);
    const submitted = this.submitted.splice(0);
    if (this.side && this.side.id === null && waits(this.side)) {
      // The panel says what is wrong, unless Servo asks for something first, which stands in the conversation.
      if (problem && problem.code !== "needs") {
        this.side = { ...this.side, problem };
        problem = null;
      } else {
        this.side = null;
        this.isSideOpen = false;
      }
    }
    if (problem) this.around.fails(problem, line);
    else if (isDone) for (const it of submitted) this.around.submit(it.text, it.line);
    this.changed();
    this.around.ended();
  }

  /** Stop the command, as far as it lets itself be stopped. */
  stop() {
    this.around.ask("slash.cancel", {}).catch((error: unknown) => this.around.fails(Problem.of(error), null));
  }

  say(text: string, isWorking = false) {
    this.said = { name: this.running?.name ?? this.said?.name ?? "", text: sentence(text.trim()), isWorking };
    this.changed();
  }
  /** Say something in the name of a command that the app does itself. */
  sayOf(name: string, text: string) {
    this.said = { name, text, isWorking: false };
    this.changed();
  }
  private stopSaying() {
    if (this.said?.isWorking) this.said = null;
  }
  hush() {
    this.said = null;
    this.changed();
  }

  // A side question

  private beginSide(question: string) {
    const before = this.side;
    if (before?.id != null && waits(before)) this.around.ask("aside.close", { aside_id: before.id }).catch(() => {});
    this.side = { id: null, question, text: null, problem: null };
    this.isSideOpen = true;
    this.hasUnreadSide = false;
  }
  /** Show the last one again, or a field for the first. */
  showSide() {
    this.isSideOpen = true;
    this.hasUnreadSide = false;
    this.sideCalls += 1;
    this.changed();
  }
  /** The owner knows of the answer, and leaves it. */
  leavesSide() {
    this.hasUnreadSide = false;
    this.changed();
  }
  hideSide() {
    this.isSideOpen = false;
    this.changed();
  }
  writeSide(text: string) {
    this.sideDraft = text;
    this.changed();
  }
  askSide() {
    const question = this.sideDraft.trim();
    if (!question) return;
    this.sideDraft = "";
    void this.run("btw", question);
  }

  // Dialogs

  open(sheet: New<Sheet>, answer?: (it: object | Problem) => void) {
    const it = { ...sheet, key: (this.keys += 1) } as Sheet;
    if (answer) this.answers.set(it.key, answer);
    // The dialog says by itself that the command is at work.
    this.stopSaying();
    this.sheets = [...this.sheets, it];
    this.changed();
  }

  private put(sheet: Sheet) {
    this.sheets = this.sheets.map((it) => (it.key === sheet.key ? sheet : it));
    this.changed();
  }

  /** Answer what a dialog asks, which closes it. */
  answer(sheet: Sheet, reply: object | Problem) {
    if (!this.sheets.some((it) => it.key === sheet.key)) return;
    this.sheets = this.sheets.filter((it) => it.key !== sheet.key);
    const answer = this.answers.get(sheet.key);
    this.answers.delete(sheet.key);
    answer?.(reply);
    this.changed();
  }

  /** Close a dialog, which backs out of what it asks. */
  close(sheet: Sheet) {
    if (sheet.is === "page" && this.running) this.running.isEnding = true;
    if (sheet.is === "page")
      for (const it of this.sheets) if (it.is === "question" && it.page === sheet.id) this.close(it);
    const nothing: object | Problem =
      sheet.is === "question" ? { answer: null }
      : sheet.is === "pick" ? { index: null }
      : sheet.is === "models" ? { pick: null }
      : sheet.is === "form" ? { sent: false }
      : sheet.is === "ask" ? new Problem("The question was closed")
      : {};
    this.answer(sheet, nothing);
  }

  /** The host is gone, and with it whoever waits. What was said stays to be read. */
  drop() {
    this.answers.clear();
    this.submitted = [];
    this.running = null;
    this.sheets = this.sheets.filter((it) => it.is === "text");
    if (this.side && waits(this.side)) this.side = { ...this.side, problem: new Problem("The session ended before the answer came", "Ask again.") };
    this.stopSaying();
    this.changed();
  }

  // A page

  act(page: SheetOf<"page">, action: string, rows: string[], text?: string) {
    if (page.said) this.put({ ...page, said: null });
    this.around.ask("page.act", { page_id: page.id, action, rows, ...(text === undefined ? {} : { text }) }).catch((error: unknown) => {
      const { message, hint } = Problem.of(error);
      this.tell(page.id, [message, hint].filter(Boolean).join(". "));
    });
  }

  private tell(id: number, text: string) {
    const page = this.sheets.find((it) => it.is === "page" && it.id === id) as SheetOf<"page"> | undefined;
    if (page) this.put({ ...page, said: text });
  }

  /** What there is to read of a row. */
  async read(page: SheetOf<"page">, row: number, sheet: Servo.Sheet | null): Promise<Servo.PagePart[]> {
    try {
      const it = await this.around.ask("page.detail", { page_id: page.id, row, ...(sheet ? { sheet } : {}) });
      return it.parts ?? (it.text ? [{ type: "text", text: it.text }] : []);
    } catch (error) {
      return [{ type: "note", text: Problem.of(error).message }];
    }
  }

  find = (page: SheetOf<"page">, text: string): Promise<number[]> =>
    this.around.ask("page.find", { page_id: page.id, text }).then((it) => it.rows, () => []);

  /** What would come of an answer that is being typed. */
  preview = (question: SheetOf<"question">, text: string): Promise<Servo.PagePart[]> =>
    this.around.ask("page.preview", { page_id: question.page, text })
      .then((it) => it.parts ?? (it.text ? [{ type: "text", text: it.text }] : []), () => []);

  // Hearing

  asked(method: string, params: unknown, answer: Answering): boolean {
    switch (method) {
      case "ui.page": {
        const page = params as Servo.ShowPage;
        const { page_id, title, content, open } = page;
        if (this.running && this.around.showsPage(this.running.name, page)) {
          answer({});
          return true;
        }
        this.open({ is: "page", id: page_id, title, content, takes: !!open, said: null }, answer);
        return true;
      }
      case "ui.page.ask": {
        const { page_id, question, previews } = params as Servo.AskOnPage;
        const page = this.sheets.find((it) => it.is === "page" && it.id === page_id) as SheetOf<"page"> | undefined;
        // It is gone already, so nobody can answer.
        if (!page) answer({ answer: null });
        else this.open({ is: "question", page: page_id, title: page.title, question, hasPreviews: !!previews }, answer);
        return true;
      }
      case "ui.pick": {
        const { title, items } = params as Servo.PickParams;
        this.open({ is: "pick", title, items }, answer);
        return true;
      }
      case "ui.model":
        this.open({ is: "models", offers: (params as Servo.PickModel).offers }, answer);
        return true;
      case "ui.form":
        this.open({ is: "form", form: (params as Servo.FillIn).form }, answer);
        return true;
      case "ui.ask":
        this.open({ is: "ask", question: (params as Servo.AskParams).question }, answer);
        return true;
      case "ui.agent":
        this.open({ is: "agent", agent: (params as Servo.ShowAgent).agent }, answer);
        return true;
      case "ui.switch":
        this.around.switches(params as Servo.SwitchTo).then(answer, (error: unknown) => answer(Problem.of(error)));
        return true;
      default: return false;
    }
  }

  told(method: string, params: unknown): boolean {
    switch (method) {
      case "ui.print": {
        const text = (params as Servo.Print).text.trim();
        if (!text) return true;
        const name = this.running?.name ?? "";
        const next = this.around.wentTo();
        if (!isLine(text)) {
          this.stopSaying();
          (next ?? this).open({ is: "text", title: capital(name.replaceAll("-", " ")) || "Servo", text });
        } else if (next) next.sayOf(name, sentence(text));
        else this.say(text);
        return true;
      }
      case "ui.progress":
        this.say((params as Servo.Progress).text, true);
        return true;
      case "ui.page.show": {
        const { page_id, title, content } = params as Servo.ChangePage;
        const page = this.sheets.find((it) => it.is === "page" && it.id === page_id) as SheetOf<"page"> | undefined;
        if (page && content) this.put({ ...page, content, title: title || page.title });
        else if (page) this.close(page);
        return true;
      }
      case "ui.page.say": {
        const { page_id, text } = params as Servo.SayOnPage;
        this.tell(page_id, text);
        return true;
      }
      case "ui.aside": {
        const { aside_id, title, text, error } = params as Servo.Aside;
        const { side } = this;
        if (side?.id === aside_id) {
          this.side = { ...side, text: text ?? null, problem: error ? new Problem(error.message, error.hint ?? undefined) : null };
          this.hasUnreadSide = text != null && !this.isSideOpen;
        }
        // The answer to one that another has replaced is nobody's.
        else if (text == null && error == null) {
          this.side = { id: aside_id, question: side?.id === null ? side.question : title.replace(/^\/btw\s+/u, ""), text: null, problem: null };
          // One that was asked here is open since then, unless the owner closed it meanwhile.
          if (side?.id !== null) this.isSideOpen = true;
        }
        this.changed();
        return true;
      }
      case "ui.submit": {
        const { text, line } = params as Servo.SubmitParams;
        this.submitted.push({ text, line: line ?? this.running?.line ?? text });
        return true;
      }
      case "ui.fill":
        this.around.fill((params as Servo.FillPrompt).text);
        return true;
      default: return false;
    }
  }
}
