import type * as Servo from "servo-protocol";
import { type Ask, askOf, hasMore } from "./ask";
import { kindOf } from "./calls";
import type { Look, LookChange } from "./look";
import type { Desk } from "./desk";
import type { Host, Notice, NoticeAct, Standing } from "./host";
import { waits } from "./rows";
import { short, spelled } from "./seen";
import { Problem } from "./server";
import { Store } from "./store";

/** No answer counts this soon after a notice came, because it was meant for what was there before. */
const TOO_SOON = 1000;
/** How far apart two notices of one session are at least. */
const APART = 5000;
/** How long the list can go on counting the app after it left a session. Changes come within 2 seconds. */
const SETTLES = 3000;
/** How long a session works before the app offers to tell the owner. */
const LONG = 30_000;
/** How many of the newest blocks are read to find what waits. */
const BLOCKS = 40;
/** More choices than this are read in the window. */
const MOST_CHOICES = 6;
const MOST_TITLE = 80;
const MOST_TEXT = 240;
const MOST_NAME = 40;

/** What an action of a notice does. */
type Deed =
  | { does: "open" }
  | { does: "answer"; answer: Servo.Answer }
  /** The owner's own words are the answer. */
  | { does: "words"; question: Servo.QuestionId; hasChoices: boolean }
  | { does: "reply" };

/** What a session has to say, before it has a name for the system to know it by. */
export interface Said {
  title: string;
  body: string;
  /** What its picture shows, and none when the work is done. */
  kind?: Notice["kind"];
  acts: (NoticeAct & { deed: Deed })[];
  /** The question that it belongs to. */
  ask: number | null;
}

interface Given {
  /** When its event was, which tells one event from the next. */
  at: string;
  kind: Servo.LastEventKind;
  /** What the session did or waited for, in a line. */
  line: string | null;
  posted: number;
  said: Said;
}

const cut = (text: string, most: number) => {
  const all = [...text];
  return all.length <= most ? text : `${all.slice(0, most - 1).join("").trimEnd()}…`;
};
const oneLine = (text: string) => spelled(text).split(/\s+/).filter(Boolean).join(" ");
const sentence = (text: string) => (/[.!?…:]$/.test(text) ? text : `${text}.`);

const open = { id: "open", name: "Open", deed: { does: "open" } } as const;
const reply = { id: "reply", name: "Reply…", hint: "Reply", send: "Send", deed: { does: "reply" } } as const;

/** What `row` says about `event`, with the question that waits when there is one. */
export function saidOf(row: { title?: string | null; running: Servo.Now }, event: Servo.LastEvent, ask: Ask | null, showsText: boolean): Said {
  const title = cut(oneLine(row.title ?? ""), MOST_TITLE) || "New session";
  if (event.kind !== "needs_you") {
    const line = row.running.line ? cut(oneLine(row.running.line.replace(/[*`]/g, "")), MOST_TEXT) : "";
    const body =
      !showsText || !line ? event.line
      : event.kind === "error" ? `Stopped: ${sentence(line)}`
      : `${sentence(event.line)} ${sentence(line)}`;
    return { title, body, ...(event.kind === "error" ? { kind: "error" } : {}), acts: [reply, open], ask: null };
  }
  const kind = kindOf(event.line, ask);
  if (!ask) return { title, kind, body: event.line, acts: [open], ask: null };
  const { question } = ask;
  const no = ask.choices.find((it) => it.kind === "no");
  const body = !showsText ? event.line : cut(question ? ask.title : bodyOf(ask), MOST_TEXT);
  if (!question) {
    return { title, kind, body, ask: ask.order, acts: [...(no ? [{ id: "no", name: "No", deed: { does: "answer" as const, answer: no.answer } }] : []), open] };
  }
  const { id, choices } = question;
  const words = (name: string) => ({
    id: "words", name, hint: "Your answer", send: "Answer", deed: { does: "words" as const, question: id, hasChoices: choices.length > 0 },
  });
  // What the notice can't show whole is answered where it can be read.
  const isWhole = !ask.steps && !question.previews.length && !ask.warning && !ask.page && !ask.sheet && !ask.lines && !hasMore(ask) && !question.takesSeveral && choices.length <= MOST_CHOICES && !question.notes.some(Boolean) && ask.title.length <= MOST_TEXT &&
    choices.every((it) => [...oneLine(it)].length <= MOST_NAME);
  const own = question.takesWords ? [words(choices.length ? "Something else…" : "Answer…")] : [];
  if (!isWhole) return { title, kind, body, acts: [open], ask: ask.order };
  if (!showsText) return { title, kind, body, acts: [...own.map((it) => ({ ...it, name: "Answer…" })), open], ask: ask.order };
  const picks = choices.map((it, n) => ({
    id: `choice-${n}`, name: oneLine(it),
    deed: { does: "answer" as const, answer: { question_id: id, reply: { answered_choices: { choices: [it], context: null } } } },
  }));
  return { title, kind, body, acts: picks.length || own.length ? [...picks, ...own] : [open], ask: ask.order };
}

function bodyOf(ask: Ask): string {
  if (ask.isRerun) return "Wants to run a command outside the sandbox. Open it to see all of it.";
  const title = /[.!?]$/.test(ask.title) ? ask.title : `${ask.title}${ask.dir ? ` in ${spelled(short(ask.dir))}` : ""}?`;
  const about = ask.command ?? ask.page;
  return about ? `${title}\n${oneLine(about)}` : title;
}

/**
 * Tells the owner what the sessions want of them while they look elsewhere, in place of the hosts,
 * and takes the answers that they give there.
 */
export class Notices extends Store {
  /** Whether macOS lets the app do so. `null` until that is known, and when the app can't. */
  standing: Standing | null = null;
  /** Whether to offer it to the owner now. */
  isOffered = false;
  /** Whether the window is the one that the owner works in. */
  isFront = true;
  private given = new Map<string, Given>();
  /** The last event of each session that was told, or that needed no telling. */
  private told: Map<string, string> | null = null;
  private last = new Map<string, number>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private wasDeclined = false;
  private showsText = true;
  /** Shows a session in the window. */
  opens: (session: string) => void = () => {};

  constructor(private readonly desk: Desk, private readonly host: Host, private readonly now = Date.now) {
    super();
  }

  async start() {
    this.host.acted((name, act, text) => void this.acts(name, act, text));
    this.host.fronts((is) => {
      this.isFront = is;
      this.changed();
      // They may have changed it in the system's settings.
      if (is) void this.read();
      this.desk.tellsWhoIsSeen();
      this.look();
    });
    const look = await this.host.look((it) => this.takes(it));
    this.takes(look);
    await this.read();
  }
  private takes(look: { previews?: boolean; tells?: boolean }) {
    this.showsText = look.previews !== false && !this.host.tellsLittle;
    this.wasDeclined = look.tells === false;
  }

  private async read() {
    this.stands(await this.host.notifying().catch(() => null));
  }
  private stands(standing: Standing | null) {
    if (standing === this.standing) return;
    this.standing = standing;
    if (standing !== "unasked") this.isOffered = false;
    this.takeOver();
    this.changed();
    this.look();
  }

  /** Hosts show nothing of their own while the app does. */
  takeOver() {
    if (this.desk.server.state.is !== "ready" || this.standing === null) return;
    // An older Servo knows no such call, and goes on telling the owner itself.
    this.desk.server.call("sessions.tell", { on: this.standing === "on" }, () => {});
  }

  /** The owner took the offer. */
  async allow() {
    this.isOffered = false;
    this.changed();
    this.stands(await this.host.allowNotices().catch(() => null));
  }
  decline() {
    this.isOffered = false;
    this.wasDeclined = true;
    this.host.prefer({ tells: false });
    this.changed();
  }

  /** Whether the owner has `session` in front of them. */
  sees = (session: string) => this.isFront && this.desk.isShown(session);

  /** Go over what runs, and tell what is new. */
  look() {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    const rows = this.desk.all;
    if (!this.desk.isListed) return;
    if (!this.told) {
      // What was there before the app is in the sidebar.
      this.told = new Map(rows.flatMap((it) => (it.running?.event ? [[it.id, it.running.event.at]] : [])));
    }
    const now = this.now();
    let next = Infinity;
    for (const row of rows) {
      const given = this.given.get(row.id);
      if (given && this.isOver(row, given)) this.withdraw(row.id);
      const { running } = row;
      const event = running?.event;
      if (running?.state === "working" && this.standing === "unasked" && !this.wasDeclined && !this.isOffered && this.desk.isOwn(row)) {
        const left = Date.parse(running.since) + LONG - now;
        if (left <= 0) {
          this.isOffered = true;
          this.changed();
        } else next = Math.min(next, left);
      }
      if (!running || !event || this.told.get(row.id) === event.at) continue;
      // A terminal that has it open says it itself.
      const own = this.desk.hasOpen(row.id) ? 1 : 0;
      const isElsewhere = running.surfaces > own;
      const settles = this.desk.leftAt(row.id) + SETTLES - now;
      if (running.surfaces === 1 && !own && settles > 0 && this.standing === "on" && !this.sees(row.id)) {
        next = Math.min(next, settles);
        continue;
      }
      if (this.standing !== "on" || this.sees(row.id) || isElsewhere) {
        this.told.set(row.id, event.at);
        continue;
      }
      const wait = (this.last.get(row.id) ?? -Infinity) + APART - now;
      if (wait > 0) {
        next = Math.min(next, wait);
        continue;
      }
      this.told.set(row.id, event.at);
      if (event.kind === "needs_you" && running.state !== "needs_you") continue;
      this.last.set(row.id, now);
      void this.tell(row.id, event);
    }
    if (next < Infinity) this.timer = setTimeout(() => this.look(), next + 1);
  }

  /** Whether there is nothing left that `given` is about. */
  private isOver(row: Servo.SessionRow, given: Given): boolean {
    if (this.sees(row.id)) return true;
    const { running } = row;
    if (given.kind !== "needs_you") return running?.state === "working" || running?.state === "needs_you";
    if (running?.state !== "needs_you") return true;
    // Another question can wait by now.
    if (running.line !== given.line && given.said.ask !== null) {
      given.line = running.line ?? null;
      void this.ask(row.id, given.said.ask).then((it) => {
        if (!it && this.given.get(row.id) === given) this.withdraw(row.id);
      }, () => {});
    }
    return false;
  }

  /** What waits in `session`: the newest question, or the one of `order`. */
  private async ask(session: string, order?: number): Promise<Ask | null> {
    const { blocks, waiting = [] } = await this.desk.server.ask("sessions.read", { id: session, limit: BLOCKS });
    const ran = (call: Servo.CallId) =>
      blocks.findLast((it): it is Servo.BlockCommon & Servo.CommandBlock & { kind: "command" } => it.kind === "command" && it.call_id === call);
    const block = [...waiting, ...blocks].findLast((it) => waits(it) && (order === undefined || it.order === order));
    return block ? askOf(block, ran) : null;
  }

  private async tell(session: string, event: Servo.LastEvent) {
    const ask = event.kind === "needs_you" ? await this.ask(session).catch(() => null) : null;
    // It takes a moment to read, in which the owner can have come back or answered.
    const row = this.desk.row(session);
    if (!row?.running || row.running.event?.at !== event.at || this.sees(session)) return;
    if (event.kind === "needs_you" && row.running.state !== "needs_you") return;
    this.withdraw(session);
    const said = saidOf({ title: row.title ?? null, running: row.running }, event, ask, this.showsText);
    if (this.host.tellsLittle) said.acts = said.acts.filter((it) => it.id === "open" || it.id === "no");
    const given: Given = { at: event.at, kind: event.kind, line: row.running.line ?? null, posted: this.now(), said };
    this.given.set(session, given);
    this.post(session, given, event.kind === "needs_you");
  }

  private post(session: string, { said, at }: Given, isLoud: boolean) {
    const notice: Notice = {
      id: nameOf(session, at), title: said.title, body: said.body, ...(said.kind ? { kind: said.kind } : {}), isLoud, acts: said.acts.map(({ deed: _, ...it }) => it),
    };
    this.host.notify(notice);
  }

  private withdraw(session: string) {
    const given = this.given.get(session);
    if (!given) return;
    this.given.delete(session);
    this.host.withdraw(nameOf(session, given.at));
  }

  /** The owner did something with a notice. `act` is `null` for a click on the notice itself. */
  private async acts(name: string, act: string | null, text?: string) {
    const session = name.split(" ")[0]!;
    const given = this.given.get(session);
    const isThis = given && nameOf(session, given.at) === name;
    const deed: Deed | undefined = act === null || act === open.id ? open.deed : given?.said.acts.find((it) => it.id === act)?.deed;
    if (deed?.does === "open") {
      if (isThis) this.withdraw(session);
      this.host.show();
      return this.opens(session);
    }
    if (!isThis || !deed) return this.late(session);
    if (this.now() - given.posted < TOO_SOON) {
      // The system takes a notice away once it was answered, and this one was not read.
      return this.post(session, given, false);
    }
    this.given.delete(session);
    try {
      await this.does(session, deed, text?.trim() ?? "");
    } catch (error) {
      const problem = Problem.of(error);
      if (problem.code === "invalid") return this.late(session);
      this.says(session, `Your answer did not get there: ${problem.message}`);
    }
  }

  private async does(session: string, deed: Deed, text: string) {
    if (deed.does === "open") return;
    if (deed.does === "reply") {
      const it = this.desk.conversation(session);
      if (!text || !it) return;
      await it.reply(text);
      // Servo asks something first, such as whether to trust the folder. The message goes after that.
      if (it.stage.is === "needs") {
        this.host.show();
        this.opens(session);
      }
      return;
    }
    if (deed.does === "words" && !text) return;
    await this.desk.within(session, (handle) =>
      this.desk.server.askIn(handle, "answer",
        deed.does === "answer" ? deed.answer : {
          question_id: deed.question,
          reply: deed.hasChoices ? { answered_choices: { choices: [], context: text } } : { answered: text },
        }));
  }

  private late(session: string) {
    this.says(session, "This was answered already, so your answer changed nothing.");
  }
  private says(session: string, body: string) {
    const title = cut(oneLine(this.desk.row(session)?.title ?? ""), MOST_TITLE) || "New session";
    this.host.notify({ id: nameOf(session, "said"), title, body, isLoud: false, acts: [{ id: open.id, name: open.name }] });
  }

  /** The window closes while sessions work. The first time, say that they don't end with it. */
  goesOn(looks: { now: Look; set(change: LookChange): void }) {
    if (looks.now.toldGoesOn || this.standing !== "on" || !this.desk.working.length) return;
    looks.set({ toldGoesOn: true });
    this.host.notify({ id: "goes-on", title: "Your sessions go on", body: "They work without the window. Open Servo to see them again.", isLoud: false, acts: [] });
  }

  /** Take every notice away, because nothing would hear an answer. */
  leave() {
    if (this.timer) clearTimeout(this.timer);
    for (const session of [...this.given.keys()]) this.withdraw(session);
  }
}

/** The name that the system knows a notice by. */
const nameOf = (session: string, at: string) => `${session} ${at}`;
