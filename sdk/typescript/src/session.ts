// One conversation with an agent.

import {
  type AgentError,
  InterruptedError,
  LimitError,
  MisfitError,
  RefusedError,
  RunFailedError,
  SessionGoneError,
} from "./errors.ts";
import { type AskedHook, answerHook, type Hooks } from "./hooks.ts";
import {
  type Handlers,
  type Limits,
  type Question,
  spendOf,
  together,
  type WireReply,
  wireReply,
} from "./options.ts";
import type { Program } from "./program.ts";
import { type RunResult, Spent, type Usage } from "./result.ts";
import {
  type AnySchema,
  check,
  type JsonSchema,
  jsonSchemaOf,
  type OutputOf,
  plain,
  type StandardSchema,
  strict,
  withoutNulls,
} from "./schema.ts";
import { runTool, type Tool } from "./tool.ts";

/** How long what a run started may take to stop after it, before the next can begin. */
const TO_REST_MS = 10_000;
/** How long until it is tried again. */
const NEXT_TRY_MS = 50;
/** How long the hook `runEnd` may take, which is as long as Servo waits for the others. */
const TO_HOOK_MS = 60_000;

/** Something that happens during a run. */
export type RunEvent =
  /** More of what the model writes. */
  | { readonly type: "text"; readonly text: string }
  /** More of what the model thinks, for one that says. */
  | { readonly type: "thinking"; readonly text: string }
  /** The model runs a command. `about` is what it does, in the model's words. */
  | { readonly type: "command"; readonly line: string; readonly about: string }
  /** The command is done. `text` is what it printed, and a stopped one has no `exitCode`. */
  | { readonly type: "output"; readonly text: string; readonly exitCode?: number | undefined }
  /** A request failed and is sent again, so the text since the last command comes anew. */
  | { readonly type: "again" };

export interface RunOptions {
  /** Aborting it interrupts the run. */
  signal?: AbortSignal;
}

/** Asks for an answer in the shape of a schema. The model has to support structured output. */
export interface OutputOptions<S extends AnySchema> extends RunOptions {
  /**
   * What the answer looks like: a schema of Zod, ArkType, or the like, or a JSON Schema. The model
   * is told of limits, such as the least that a number may be, in words. A schema of a library
   * checks the answer against them too.
   */
  output: S;
}

/** What a session is opened with, beside its description. */
export interface With {
  limits: Limits;
  tools: readonly Tool[];
  handlers: Handlers;
  hooks: Hooks;
  context: unknown;
}

interface Finished {
  /** The text of the last reply. */
  text: string;
  /** What came of the shape that was asked for. */
  result?: AnswerResult | null | undefined;
  usage: Usage;
}

interface AnswerResult {
  valid: boolean;
  value?: unknown;
  answer?: string | null;
  errors?: { path: string; message: string }[];
}

/** Sessions that nobody has any more, which can end. */
const unused = new FinalizationRegistry<Live>((live) => void live.close().catch(() => {}));

/**
 * One conversation with an agent. It goes on until it is closed or the program ends, and up to 64
 * can be open at once, so close each when you are done with it. `await using` does that by itself.
 */
export class Session {
  #live: Live;
  /** What must not go before this. */
  readonly #needs: unknown;

  /** @internal */
  constructor(live: Live, needs: unknown) {
    this.#live = live;
    this.#needs = needs;
    unused.register(this, live, this);
  }

  /** What names it, for `resume`. */
  get id(): string {
    return this.#live.id;
  }

  /**
   * Say `text`, and wait for the result. Only one message is answered at a time, so this waits for
   * one that is being answered. It throws an {@link AgentError} that says why when there is no answer.
   */
  run(text: string, options?: RunOptions): Promise<RunResult>;
  run<S extends StandardSchema>(
    text: string,
    options: OutputOptions<S>,
  ): Promise<RunResult<OutputOf<S>>>;
  run<T = any>(text: string, options: OutputOptions<JsonSchema>): Promise<RunResult<T>>;
  run(text: string, options: RunOptions & { output?: AnySchema } = {}): Promise<RunResult<any>> {
    return this.#live.run(text, options, this).result();
  }

  /** Say `text`, and hear what happens until the result is there. */
  stream(text: string, options: RunOptions = {}): RunStream {
    return this.#live.run(text, options, this);
  }

  /** Stop what is being answered, with the tools, agents, and jobs that work on it. */
  async interrupt(): Promise<void> {
    await this.#live.interrupt();
  }

  /** End it, and wait until it has. */
  async close(): Promise<void> {
    unused.unregister(this);
    await this.#live.close();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }
}

/** What a {@link RunStream} needs of its run. */
interface Running {
  events: RunEvent[];
  result: Promise<RunResult<any>>;
  /** Settles when there is something more in `events`, or none will come. */
  more: () => Promise<void>;
  isOver: () => boolean;
  interrupt: () => void;
}

/**
 * A message that is being answered. Go through what happens with `for await`, and get the result with
 * {@link result}. Leaving the loop before its end interrupts the run.
 */
export class RunStream implements AsyncIterable<RunEvent> {
  #running: Running;

  /** @internal */
  constructor(running: Running) {
    this.#running = running;
  }

  /**
   * Wait for the result, also without hearing what happens. It throws an {@link AgentError} that says
   * why when there is no answer.
   */
  result(): Promise<RunResult> {
    return this.#running.result;
  }

  /**
   * Stop it, with the tools, agents, and jobs that work on it. Its result is then an
   * {@link InterruptedError}. One that is over stays as it is.
   */
  interrupt(): void {
    this.#running.interrupt();
  }

  async *[Symbol.asyncIterator](): AsyncGenerator<RunEvent, void, void> {
    const { events, more, isOver, interrupt } = this.#running;
    try {
      while (true) {
        const event = events.shift();
        if (event) yield event;
        else if (isOver()) return;
        else await more();
      }
    } finally {
      if (!isOver()) interrupt();
    }
  }
}

/** A stream of what `opening` has, once there is a session for it. */
export function streamLater(opening: Promise<RunStream>, interrupt: () => void): RunStream {
  const run = new Run();
  const result = opening.then(async (stream) => {
    for await (const event of stream) run.tells(event);
    return stream.result();
  });
  const over = () => run.stops();
  result.then(over, over);
  return new RunStream({
    events: run.events,
    result,
    more: () => run.news,
    isOver: () => run.isOver,
    interrupt,
  });
}

/** A run of a session, from its message to its result. */
class Run {
  readonly events: RunEvent[] = [];
  readonly over: Promise<Finished>;
  /** The text of the last whole reply. */
  answer = "";
  /** The last thing that went wrong. */
  problem: string | undefined;
  /** Somebody wants it to stop. */
  isStopped = false;
  isSent = false;
  /** The model is done with it, and only what it used is still to be known. */
  isSettling = false;
  isOver = false;
  /** Settles once somebody wants it to stop. */
  readonly stopped: Promise<void>;
  #stop!: () => void;
  /** Settles once there is news, and is then another one. */
  news!: Promise<void>;
  #tell!: () => void;
  #settle!: { resolve(finished: Finished): void; reject(error: Error): void };

  constructor() {
    this.stopped = new Promise((resolve) => (this.#stop = resolve));
    this.over = new Promise((resolve, reject) => (this.#settle = { resolve, reject }));
    // Whoever asks for the result hears of it.
    this.over.catch(() => {});
    this.#wait();
  }

  #wait(): void {
    this.news = new Promise((resolve) => (this.#tell = resolve));
  }

  tells(event: RunEvent): void {
    this.events.push(event);
    this.#tell();
    this.#wait();
  }

  ends(how: Finished | Error): void {
    if (how instanceof Error) this.#settle.reject(how);
    else this.#settle.resolve(how);
    this.stops();
  }

  /** Have it stop, before it is sent or after. */
  isToStop(): void {
    this.isStopped = true;
    this.#stop();
  }

  /** Nothing more happens. */
  stops(): void {
    this.isOver = true;
    this.#tell();
  }
}

/** A session as this program has it, whoever holds on to it. */
export class Live {
  readonly id: string;
  #program: Program;
  #handle: string;
  #with: With;
  /** What the run that goes on is, and the one who has the session meanwhile. */
  #current: { run: Run; holder: unknown } | undefined;
  /** The runs that are not over, in their order. */
  #runs = new Set<Run>();
  /** The end of every run that was asked for. */
  #last: Promise<unknown> = Promise.resolve();
  /** An interrupt says not which run it is for, so the next one waits for it. */
  #interrupts = new Set<Promise<unknown>>();
  /** What stops each tool and hook that runs, by the number of its call. */
  #running = new Map<number, AbortController>();
  /** What stops the handler of each question that is up, by the id of the question. */
  #asking = new Map<string, AbortController>();
  /** What the session had used when the last run ended. */
  #spent = new Spent();
  /** Why nothing more can be said. */
  #gone: string | undefined;
  /** Settles then. */
  readonly #ended: Promise<void>;
  #isGone!: () => void;
  #closing: Promise<void> | undefined;

  private constructor(program: Program, handle: string, id: string, opened: With) {
    this.#program = program;
    this.#handle = handle;
    this.id = id;
    this.#with = opened;
    this.#ended = new Promise((resolve) => (this.#isGone = resolve));
  }

  /** Go on with the session that `program` has open as `handle`. */
  static async begin(
    program: Program,
    opened: { handle: string; id: string },
    isResumed: boolean,
    made: With,
  ): Promise<Live> {
    const live = new Live(program, opened.handle, opened.id, made);
    program.listen(opened.handle, live);
    try {
      await program.callIn(opened.handle, "commands.offer");
      // From here on its events are heard.
      await program.callIn(opened.handle, "open");
      if (isResumed) live.#spent = (await live.#spending()) ?? live.#spent;
      return live;
    } catch (error) {
      await live.close().catch(() => {});
      throw error;
    }
  }

  run(text: string, options: RunOptions & { output?: AnySchema }, holder: unknown): RunStream {
    const run = new Run();
    const { signal, output } = options;
    const interrupt = () => this.#stops(run);
    if (signal?.aborted) interrupt();
    signal?.addEventListener("abort", interrupt, { once: true });
    // What is being waited for keeps this program from ending.
    const release = this.#program.hold();
    const before = this.#last;
    this.#runs.add(run);
    const performed = this.#perform(run, text, output, before, holder).finally(() => {
      this.#runs.delete(run);
      signal?.removeEventListener("abort", interrupt);
      release();
    });
    // One that is stopped while it waits is over before those ahead of it.
    this.#last = Promise.allSettled([before, performed]);
    return new RunStream({
      events: run.events,
      result: performed,
      more: () => run.news,
      isOver: () => run.isOver,
      interrupt,
    });
  }

  async #perform(
    run: Run,
    text: string,
    output: AnySchema | undefined,
    before: Promise<unknown>,
    holder: unknown,
  ): Promise<RunResult<unknown>> {
    try {
      await Promise.race([before, run.stopped]);
      if (run.isStopped) throw new InterruptedError();
      await Promise.all(this.#interrupts);
      this.#current = { run, holder };
      const schema = output && plain(jsonSchemaOf(output, "the answer"));
      await this.#send(run, text, schema && strict(schema));
      const { usage, ...finished } = await run.over;
      const answer = schema ? await typed(finished, output, schema) : finished.text;
      return { output: answer, usage, session: this.id };
    } catch (error) {
      run.ends(error as Error);
      throw error;
    } finally {
      if (this.#current?.run === run) this.#current = undefined;
    }
  }

  async #send(run: Run, text: string, schema: JsonSchema | undefined): Promise<void> {
    const { limits, handlers } = this.#with;
    const asks = handlers.onPermission || handlers.onQuestion;
    const terms = {
      limits: spendOf(limits),
      max_time_ms: limits.timeMs,
      on_ask: asks ? "wait" : "refuse",
      output_schema: schema,
    };
    const giveUp = Date.now() + TO_REST_MS;
    while (true) {
      if (this.#gone !== undefined) throw new SessionGoneError(this.#gone);
      if (run.isStopped) throw new InterruptedError();
      try {
        await this.#program.callIn(this.#handle, "send", { text, terms });
        break;
      } catch (error) {
        // What the last run started is still being stopped.
        const isBusy = error instanceof RefusedError && error.code === "busy";
        if (!isBusy || Date.now() > giveUp) throw error;
        await new Promise((resolve) => setTimeout(resolve, NEXT_TRY_MS));
      }
    }
    run.isSent = true;
    if (run.isStopped) this.#interrupt().catch(() => {});
  }

  #stops(run: Run): void {
    if (run.isOver || run.isStopped) return;
    run.isToStop();
    // One that is not sent yet is not, or is stopped right after.
    if (run.isSent) this.#interrupt().catch(() => {});
  }

  async interrupt(): Promise<void> {
    const [first] = this.#runs;
    if (first && !first.isSent) this.#stops(first);
    else await this.#interrupt();
  }

  async #interrupt(): Promise<void> {
    const stopping = this.#program.callIn(this.#handle, "interrupt", { run: true });
    const settled = stopping.catch(() => {});
    this.#interrupts.add(settled);
    await settled;
    this.#interrupts.delete(settled);
    await stopping;
  }

  close(): Promise<void> {
    this.#closing ??= (async () => {
      const isOpen = this.#gone === undefined;
      this.ends("it was closed");
      this.#program.forget(this.#handle);
      if (!isOpen || this.#program.isOver) return;
      // One that nobody could go on with is deleted.
      const isDeleted = this.#program.home.isTemporary;
      const closing = { handle: this.#handle, end: true, delete: isDeleted };
      await this.#program.call("sessions.close", closing);
    })();
    return this.#closing;
  }

  hears(method: string, params: any, id: unknown): void {
    if (method === "event") {
      if (params.type === "event") this.#event(params.event);
    } else if (method === "command.run") this.#tool(id, params);
    else if (method === "hook.run") this.#hook(id, params);
    else if (method === "command.cancel") this.#running.get(params.call)?.abort();
    else if (id !== undefined) this.#program.refuse(id, `no session.${method} here`, -32601);
  }

  ends(why: string | undefined): void {
    if (this.#gone !== undefined) return;
    const run = this.#current?.run;
    this.#gone = why ?? run?.problem ?? "it has ended";
    this.#isGone();
    if (!run?.isSettling) run?.ends(new SessionGoneError(this.#gone));
    this.#asksNothing();
    for (const stop of this.#running.values()) stop.abort();
  }

  #tool(id: unknown, asked: Parameters<typeof runTool>[1] & { call: number }): void {
    const stop = new AbortController();
    this.#running.set(asked.call, stop);
    const call = { context: this.#with.context, signal: stop.signal };
    void runTool(this.#with.tools, asked, call).then((done) => {
      this.#running.delete(asked.call);
      this.#program.answer(id, done);
    });
  }

  #hook(id: unknown, asked: AskedHook): void {
    const stop = new AbortController();
    this.#running.set(asked.call, stop);
    const { hooks, context } = this.#with;
    answerHook(hooks, asked, context, stop.signal)
      .then(
        (answer) => this.#program.answer(id, answer),
        (error: unknown) => {
          if (!stop.signal.aborted) console.error("a hook failed:", error);
          this.#program.refuse(id, "the hook failed");
        },
      )
      .finally(() => this.#running.delete(asked.call));
  }

  /** What the session and all below it used so far, when that is known. */
  async #spending(): Promise<Spent | undefined> {
    try {
      const { report } = await this.#program.callIn(this.#handle, "spending");
      return report ? Spent.of(report) : undefined;
    } catch {
      return undefined;
    }
  }

  /** The run is over. Say so once the program knows what it used, and its hook is done. */
  async #isOver(run: Run, how: AgentError | AnswerResult | null | undefined): Promise<void> {
    run.isSettling = true;
    this.#asksNothing();
    const text = run.answer;
    const now = (await this.#spending()) ?? this.#spent;
    const usage = now.since(this.#spent);
    this.#spent = now;
    const error = how instanceof Error ? how : undefined;
    const { hooks, context } = this.#with;
    // One that ended before this does not keep the hook from its work.
    const over = this.#gone === undefined ? [this.#ended] : [];
    let timer: NodeJS.Timeout | undefined;
    const late = new Promise((resolve) => (timer = setTimeout(resolve, TO_HOOK_MS)));
    try {
      const ending = hooks.runEnd?.({ output: error ? undefined : text, error, usage, context });
      await Promise.race([ending, late, ...over]);
    } catch (failure) {
      console.error("the hook runEnd failed:", failure);
    } finally {
      clearTimeout(timer);
    }
    run.ends(error ?? { text, result: how as AnswerResult | undefined, usage });
  }

  /** Nothing that was asked is waited for any more. */
  #asksNothing(): void {
    const asking = [...this.#asking.values()];
    this.#asking.clear();
    for (const stop of asking) stop.abort();
  }

  /** The question `id` is answered, or taken back. */
  #isSettled(id: string): void {
    const stop = this.#asking.get(id);
    this.#asking.delete(id);
    stop?.abort();
  }

  #event(event: any): void {
    const run = this.#current?.run;
    switch (event.type) {
      case "permission.requested":
        return this.#permission(event);
      case "question.requested":
        return this.#question(event);
      // Nobody here can say yes to these.
      case "approval.requested":
        return this.#replies({ approval_id: event.approval_id, decision: "deny" });
      case "grant.requested":
        return this.#replies({ grant_id: event.grant_id, decision: "deny" });
      case "permission.resolved":
        return this.#isSettled(event.permission_id);
      case "question.resolved":
        return this.#isSettled(event.question_id);
    }
    if (!run) return;
    switch (event.type) {
      case "model.delta":
        if (event.reasoning) run.tells({ type: "thinking", text: event.reasoning });
        if (event.text) run.tells({ type: "text", text: event.text });
        break;
      case "model.retry":
        run.tells({ type: "again" });
        break;
      case "model.error":
        run.problem = event.message;
        break;
      case "model.response": {
        const texts = event.blocks.filter((block: any) => block.type === "text");
        run.answer = texts.map((block: any) => block.text).join("");
        break;
      }
      case "tool.started":
        run.tells({ type: "command", line: event.command, about: event.description });
        break;
      case "tool.finished": {
        const { output_inline: text, exit_code } = event;
        run.tells({ type: "output", text, exitCode: exit_code ?? undefined });
        break;
      }
      case "run.ended": {
        const { reason, stopped_by, result } = event;
        void this.#isOver(run, reason === "completed" ? result : why(reason, stopped_by, run.problem));
      }
    }
  }

  #permission({ permission_id, line, items = [] }: any): void {
    const about = items.flatMap(({ cause }: any) => (cause.type === "start" ? cause.about : []));
    const { onPermission } = this.#with.handlers;
    const signal = this.#asks(permission_id);
    void (async () => {
      let decision: unknown = false;
      try {
        decision = await onPermission?.({ line, about, context: this.#with.context, signal });
      } catch (error) {
        // One that throws did not say yes.
        if (!signal.aborted) console.error("onPermission failed:", error);
      }
      if (signal.aborted) return;
      const reason = (decision as { refuse?: unknown } | undefined)?.refuse;
      const no = { deny: { reason: reason === undefined ? null : String(reason) } };
      this.#replies({ permission_id, answer: decision === true ? "once" : no });
    })();
  }

  #question({ question_id, question, choices = [], multiple = false, steps = [] }: any): void {
    const signal = this.#asks(question_id);
    void (async () => {
      const ask = (one: any) =>
        this.#answerOf({
          text: one.question,
          choices: one.choices ?? [],
          multiple: one.multiple ?? false,
          context: this.#with.context,
          signal,
        });
      let reply: WireReply;
      if (steps.length === 0) reply = await ask({ question, choices, multiple });
      else {
        // One after the other, as a person is asked.
        const replies: WireReply[] = [];
        for (const step of steps) replies.push(signal.aborted ? "unavailable" : await ask(step));
        reply = together(replies);
      }
      if (signal.aborted) return;
      // One that was answered or taken back meanwhile is refused, and so is this then. Any other must
      // not be waited for.
      const refused = () => this.#replies({ question_id, reply: "unavailable" });
      this.#program.callIn(this.#handle, "answer", { question_id, reply }).catch(refused);
    })();
  }

  async #answerOf(asked: Question): Promise<WireReply> {
    const { onQuestion } = this.#with.handlers;
    if (!onQuestion) return "unavailable";
    try {
      return wireReply(await onQuestion(asked), asked.choices, asked.multiple);
    } catch (error) {
      if (!asked.signal.aborted) console.error("onQuestion failed:", error);
      return "unavailable";
    }
  }

  #asks(id: string): AbortSignal {
    const stop = new AbortController();
    this.#asking.set(id, stop);
    return stop.signal;
  }

  /** One that was answered or taken back meanwhile is refused, and nobody waits for it. */
  #replies(answer: Record<string, unknown>): void {
    this.#program.callIn(this.#handle, "answer", answer).catch(() => {});
  }
}

/** What an answer is that was asked for as `schema`, which is `json` as JSON Schema. */
async function typed(
  { text, result }: { text: string; result?: AnswerResult | null | undefined },
  schema: AnySchema | undefined,
  json: JsonSchema,
): Promise<unknown> {
  if (!result) throw new RunFailedError("the answer was not checked");
  const { valid, value, answer, errors = [] } = result;
  if (!valid || value === undefined) throw new MisfitError(answer ?? text, errors);
  const checked = await check(schema, withoutNulls(value, json));
  if ("errors" in checked) throw new MisfitError(text, checked.errors);
  return checked.value;
}

/** Why a run has no answer that ended for `reason`. */
function why(
  reason: string,
  by: { kind?: string | null; reason: string } | null | undefined,
  problem: string | undefined,
): AgentError {
  if (reason === "interrupted") return new InterruptedError();
  if (by) return by.kind === "limit" ? new LimitError(by.reason) : new RunFailedError(by.reason);
  return new RunFailedError(problem ?? "the model gave no answer");
}
