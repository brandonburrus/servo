import * as Servo from "servo-protocol";
import type { Host } from "./host";
import { Store } from "./store";
import { sentence } from "./words";

/** Why a call has no answer. */
export class Problem extends Error {
  readonly hint: string | undefined;

  constructor(message: string, hint?: string | undefined, readonly code?: string | undefined) {
    super(sentence(message));
    this.hint = hint && sentence(hint);
  }
  static of(error: unknown): Problem {
    return error instanceof Problem ? error : new Problem(String((error as Error)?.message ?? error));
  }
  static gone = () => new Problem("Servo is starting again", undefined, "gone");
}

/** The app started without what the owner's shell sets. */
export const SILENT = new Problem("Your login shell didn't answer", "Keys and tools that its startup files set are missing. Open the app again.", "warning");

type AppCalls = Servo.AppCalls;
type SessionCalls = Servo.SessionCalls;
type AgentCalls = Servo.AgentCalls;
type Then<Reply> = (answer: Reply | Problem) => void;

/** What `servo rpc` says about more than one session, or about one that is open. */
export interface Listener {
  isReady(): void;
  told(method: string, params: unknown): void;
  /** Servo asks for something. `false` when nothing here can answer it. */
  asked(method: string, params: unknown, answer: (reply: object | Problem) => void): boolean;
  /** What was open is not open any more. */
  lost(): void;
}

export type ServerState =
  | { is: "starting" }
  | { is: "ready"; welcome: Servo.Welcome }
  /** It keeps ending, or does not start. The owner can try again, unless it `isOther`: a version that this app can't talk to. */
  | { is: "failed"; problem: Problem; isOther?: true };

/** The most bytes one line of a message has. A longer message is sent in pieces. */
const PIECE = 256 * 1024;
/** What a shell may print before `servo rpc` says its first word. */
const NOISE = 64 * 1024;
/** How often it is started again by itself within a minute. */
const MOST_STARTS = 3;
const PATIENCE = 10_000;
/** How often it is looked at whether it still answers. */
const BEAT = 2500;
/** So long nothing may come while an answer is waited for, before it is asked for a word. */
const SILENCE = 5000;
/** So long a goodbye may take. */
const PARTS = 5000;

interface Message {
  id?: number;
  method?: string;
  params?: unknown;
  result?: unknown;
  error?: Servo.RpcError;
}

/** The `servo rpc` that the app talks to. When it ends, another one takes its place. */
export class Server extends Store {
  state: ServerState = { is: "starting" };
  listener: Listener | null = null;

  private last = 0;
  private lastPiece = 0;
  private waiting = new Map<number, Then<unknown>>();
  private pieces = new Map<number, string>();
  /** Counts the links, so that a late word of an old one is not taken for the new one's. */
  private generation = 0;
  private restarts: number[] = [];
  private isLinked = false;
  private isLeaving = false;
  private noise: number | null = 0;
  /** Looks whether it still answers. */
  private beat: ReturnType<typeof setInterval> | undefined;
  private lookedAt = 0;
  private heardAt = 0;
  /** When it was asked for a word because of its silence. */
  private askedAt: number | null = null;

  constructor(private readonly host: Host) {
    super();
  }

  async start() {
    this.restarts = [];
    await this.connect();
  }

  /** Leave for good. Sessions that work go on. */
  async leave() {
    this.isLeaving = true;
    if (!this.isLinked) return;
    clearInterval(this.beat);
    this.write({ method: "bye", params: {} });
    await within(PARTS, this.host.close());
  }

  private async connect() {
    if (this.isLeaving) return;
    this.stands({ is: "starting" });
    const mine = (this.generation += 1);
    this.noise = 0;
    this.pieces.clear();
    try {
      await this.host.start(
        (lines) => {
          this.heardAt = Date.now();
          this.askedAt = null;
          for (const line of lines) if (mine === this.generation) this.safely(() => this.hear(line));
        },
        (said) => {
          if (mine === this.generation) this.ended(said);
        },
      );
    } catch (error) {
      const problem = Problem.of(error);
      this.stands({ is: "failed", problem });
      return;
    }
    if (mine !== this.generation) return;
    this.isLinked = true;
    this.call("hello", { client: { name: "servo-tauri", version: "0" }, protocol: Servo.PROTOCOL, widgets: true, ...(this.host.isAway ? {} : { local_voice: true }) }, (it) => {
      if (!(it instanceof Problem)) this.greeted(it);
    });
    setTimeout(() => {
      if (mine === this.generation && this.state.is === "starting") this.host.kill();
    }, PATIENCE);
  }

  private greeted(welcome: Servo.Welcome) {
    if (welcome.protocol !== Servo.PROTOCOL) {
      // It is let go, so that nothing is asked of it, and nothing is heard of how it ends.
      this.isLinked = false;
      this.generation += 1;
      this.waiting.clear();
      void this.host.close();
      const said = `This app and Servo ${welcome.version} don't understand each other`;
      return this.stands({ is: "failed", problem: new Problem(said, "Update the app."), isOther: true });
    }
    this.stands({ is: "ready", welcome });
    this.watch();
    this.listener?.isReady();
  }

  /** Start it again when it still runs and answers nothing any more. A connection that breaks tells that itself. */
  private watch() {
    clearInterval(this.beat);
    if (this.host.triesAgain) return;
    this.lookedAt = Date.now();
    this.beat = setInterval(() => this.looks(), BEAT);
  }
  private looks() {
    const now = Date.now();
    // The computer slept, or the page was busy, so what came meanwhile is only heard after this.
    const isLate = now - this.lookedAt > 2 * BEAT;
    this.lookedAt = now;
    if (isLate || !this.waiting.size) {
      this.heardAt = Math.max(this.heardAt, isLate ? now : 0);
      this.askedAt = null;
      return;
    }
    if (this.askedAt === null) {
      if (now - Math.max(this.heardAt, this.sentAt) < SILENCE) return;
      this.askedAt = now;
      // A second hello is refused at once, and changes nothing.
      this.send("hello", {}, () => {});
    } else if (now - this.askedAt >= PATIENCE) {
      this.host.kill();
      this.ended("It did not answer any more");
    }
  }
  private sentAt = 0;

  /** One message that can't be dealt with must not take the ones after it along. */
  private safely(act: () => void) {
    try {
      act();
    } catch (error) {
      // Once is enough to know of it.
      if (!this.hasStumbled) console.error("A message from Servo could not be dealt with", error);
      this.hasStumbled = true;
    }
  }
  private hasStumbled = false;

  private stands(state: ServerState) {
    this.state = state;
    this.changed();
  }

  private hear(line: string): void {
    if (!line) return;
    let message: Message;
    try {
      message = JSON.parse(line) as Message;
      if (typeof message !== "object" || message === null) throw new SyntaxError(line);
    } catch {
      // One that can't be read must not end the others.
      if (this.noise !== null && (this.noise += line.length) > NOISE) this.host.kill();
      return;
    }
    this.noise = null;
    if (message.method === "piece") {
      const piece = message.params as Servo.Piece;
      const joined = (this.pieces.get(piece.id) ?? "") + piece.data;
      if (!piece.last) return void this.pieces.set(piece.id, joined);
      this.pieces.delete(piece.id);
      return this.hear(joined);
    }
    if (message.method !== undefined) {
      if (message.id === undefined) return this.listener?.told(message.method, message.params);
      const { id } = message;
      const mine = this.generation;
      const answer = (it: object | Problem) => {
        // The one that asked can be gone by now.
        if (mine !== this.generation) return;
        this.write(it instanceof Problem ? { id, error: { code: -32601, message: it.message } } : { id, result: it });
      };
      try {
        if (!this.listener?.asked(message.method, message.params, answer)) answer(new Problem("This app cannot show that yet"));
      } catch (error) {
        answer(Problem.of(error));
        throw error;
      }
      return;
    }
    if (message.id === undefined) return;
    const then = this.waiting.get(message.id);
    this.waiting.delete(message.id);
    const { error } = message;
    then?.(
      error
        ? new Problem(
            error.data?.message ?? error.message, error.data?.hint ?? undefined, error.data?.code,
          )
        : message.result,
    );
  }

  private ended(said: string) {
    clearInterval(this.beat);
    this.askedAt = null;
    this.isLinked = false;
    this.generation += 1;
    const left = [...this.waiting.values()];
    this.waiting.clear();
    for (const then of left) this.safely(() => then(Problem.gone()));
    this.safely(() => this.listener?.lost());
    if (this.isLeaving) return;
    if (this.host.triesAgain) return void this.connect();
    const now = Date.now();
    this.restarts = this.restarts.filter((at) => now - at <= 60_000);
    if (this.restarts.length >= MOST_STARTS) {
      const problem = new Problem("Servo keeps stopping", said || undefined);
      return this.stands({ is: "failed", problem });
    }
    this.restarts.push(now);
    void this.connect();
  }

  /**
   * Call and be answered in the order that everything arrives in. What was told before the answer
   * has been heard by then, and what is told after it has not.
   */
  call<M extends keyof AppCalls>(
    method: M, params: AppCalls[M]["params"], then: Then<AppCalls[M]["reply"]>,
  ) {
    this.send(method, params, then as Then<unknown>);
  }

  callIn<M extends keyof SessionCalls>(
    handle: string, method: M, params: SessionCalls[M]["params"],
    then: Then<SessionCalls[M]["reply"]>,
  ) {
    this.send(`session.${method}`, { handle, params }, then as Then<unknown>);
  }

  /** Ask about an agent of the session, by the name that the session has for it. */
  callOf<M extends keyof AgentCalls>(
    handle: string, method: M, params: AgentCalls[M]["params"], then: Then<AgentCalls[M]["reply"]>,
  ) {
    this.send(`session.${method}`, { handle, params }, then as Then<unknown>);
  }

  ask<M extends keyof AppCalls>(method: M, params: AppCalls[M]["params"]) {
    return new Promise<AppCalls[M]["reply"]>((done, fail) =>
      this.call(method, params, (it) => (it instanceof Problem ? fail(it) : done(it))),
    );
  }

  /** Wait until it answers. */
  ready(): Promise<Servo.Welcome> {
    return new Promise((done, fail) => {
      const look = () => {
        const { state } = this;
        if (state.is === "starting") return false;
        if (state.is === "ready") done(state.welcome);
        else fail(state.problem);
        return true;
      };
      if (look()) return;
      const leave = this.subscribe(() => {
        if (look()) leave();
      });
    });
  }

  /** Ask for something that changes nothing, as soon as it answers, and once more when it ended meanwhile. */
  async again<M extends keyof AppCalls>(method: M, params: AppCalls[M]["params"]): Promise<AppCalls[M]["reply"]> {
    await this.ready();
    try {
      return await this.ask(method, params);
    } catch (error) {
      if (Problem.of(error).code !== "gone") throw error;
      await this.ready();
      return this.ask(method, params);
    }
  }

  askIn<M extends keyof SessionCalls>(handle: string, method: M, params: SessionCalls[M]["params"]) {
    return new Promise<SessionCalls[M]["reply"]>((done, fail) =>
      this.callIn(handle, method, params, (it) => (it instanceof Problem ? fail(it) : done(it))),
    );
  }

  private send(method: string, params: unknown, then: Then<unknown>) {
    if (!this.isLinked) return then(Problem.gone());
    const id = (this.last += 1);
    if (!this.waiting.size) this.sentAt = Date.now();
    this.waiting.set(id, then);
    this.write({ id, method, params });
  }

  private write(message: Message) {
    for (const line of linesOf(message, () => (this.lastPiece += 1))) this.host.send(line);
  }
}

/** Wait for `it`, but no longer than `most` milliseconds. */
export async function within(most: number, it: Promise<unknown>): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  await Promise.race([it, new Promise((done) => (timer = setTimeout(done, most)))]).finally(() => clearTimeout(timer));
}

/** `message` as the lines to send, in pieces when it is long. */
export function linesOf(message: object, nextPiece: () => number): string[] {
  const whole = JSON.stringify({ jsonrpc: "2.0", ...message });
  const bytes = new TextEncoder().encode(whole);
  if (bytes.length <= PIECE) return [whole];
  const id = nextPiece();
  const lines: string[] = [];
  const decoder = new TextDecoder();
  for (let from = 0; from < bytes.length; ) {
    let to = Math.min(from + PIECE, bytes.length);
    // No character is cut.
    while (to < bytes.length && (bytes[to]! & 0b1100_0000) === 0b1000_0000) to -= 1;
    const params = { data: decoder.decode(bytes.subarray(from, to)), id, last: to === bytes.length };
    lines.push(JSON.stringify({ jsonrpc: "2.0", method: "piece", params }));
    from = to;
  }
  return lines;
}
