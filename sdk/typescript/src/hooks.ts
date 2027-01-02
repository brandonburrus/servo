import type { AgentError } from "./errors.ts";
import type { Usage } from "./result.ts";

interface At<Context> {
  /** Whether one of the agents below does it. */
  readonly subagent: boolean;
  /** What the session was given as its context. */
  readonly context: Context;
  /** Aborted once the answer does not count any more. */
  readonly signal: AbortSignal;
}

/** A line that the model wants to run. */
export interface ToolBefore<Context = any> extends At<Context> {
  readonly line: string;
  /** What it does, in the model's words. */
  readonly about: string;
}

/** A line that ran. */
export interface ToolAfter<Context = any> extends At<Context> {
  readonly line: string;
  /** What it printed. */
  readonly text: string;
  /** How it exited. Absent for one that was stopped. */
  readonly exitCode?: number | undefined;
}

/** A request that is about to go to the model. */
export interface ModelBefore<Context = any> extends At<Context> {
  /** The model, as `provider/model`. */
  readonly model: string;
  /** How many messages of the conversation it has. */
  readonly messages: number;
}

/** A run that is over. */
export interface RunEnd<Context = any> {
  /** What the model answered. Absent when there is no answer. */
  readonly output?: string | undefined;
  /** Why there is no answer. */
  readonly error?: AgentError | undefined;
  /** What it used. */
  readonly usage: Usage;
  /** What the session was given as its context. */
  readonly context: Context;
}

type Answer<T> = T | undefined | null | void;
type Said<T> = Answer<T> | Promise<Answer<T>>;

/**
 * Functions that run at fixed points of every run. One that returns nothing lets the work go on.
 *
 * They see what the agents below do too, where `subagent` says so. The run waits for each, for a
 * minute at most. One that throws or takes longer stops what it was asked about: the line does not
 * run, the output is left out, or the run ends.
 */
export interface Hooks {
  /**
   * Look at each line before it runs, and run another `line` instead or refuse it. Whether the model
   * may run what comes of it is decided after that.
   *
   * A line is a program in the language of a shell, so what it does can be written in many ways. To
   * keep the model from something, do not give it the tool.
   */
  toolBefore?(at: ToolBefore): Said<{ line: string } | { refuse: string }>;
  /** Look at what each line printed, and have the model read another `text` instead. */
  toolAfter?(at: ToolAfter): Said<{ text: string }>;
  /** Know of each request before it goes to the model. Refusing it ends the run. */
  modelBefore?(at: ModelBefore): Said<{ refuse: string }>;
  /** Know how each run ended. Whoever waits for its result gets it once this is done. */
  runEnd?(at: RunEnd): unknown;
}

/** What Servo asks of a hook. */
export interface AskedHook {
  call: number;
  subagent?: boolean;
  at:
    | { point: "tool_before"; line: string; about: string }
    | { point: "tool_after"; line: string; text: string; exit_code?: number | null }
    | { point: "model_before"; model: string; messages: number };
}

/** Where Servo has to ask this program. */
export function describeHooks(hooks: Hooks): string[] {
  const all = [
    [hooks.toolBefore, "tool_before"],
    [hooks.toolAfter, "tool_after"],
    [hooks.modelBefore, "model_before"],
  ] as const;
  return all.filter(([hook]) => hook).map(([, name]) => name);
}

/** What `hooks` say to `asked`. What cannot be understood is an error, which lets nothing through. */
export async function answerHook(
  hooks: Hooks,
  { at, subagent = false }: AskedHook,
  context: unknown,
  signal: AbortSignal,
): Promise<Record<string, string>> {
  const shared = { subagent, context, signal };
  switch (at.point) {
    case "tool_before": {
      const { line, about } = at;
      return answerOf(await hooks.toolBefore?.({ line, about, ...shared }), "line");
    }
    case "tool_after": {
      const { line, text, exit_code } = at;
      const ran = { line, text, exitCode: exit_code ?? undefined, ...shared };
      return answerOf(await hooks.toolAfter?.(ran), "text");
    }
    case "model_before": {
      const { model, messages } = at;
      return answerOf(await hooks.modelBefore?.({ model, messages, ...shared }));
    }
    default:
      throw new TypeError("there is no such hook");
  }
}

/** `said` as Servo takes it, where `change` names what the hook can put something else in place of. */
function answerOf(said: unknown, change?: "line" | "text"): Record<string, string> {
  if (said === undefined || said === null) return { answer: "continue" };
  if (typeof said === "object") {
    if ("refuse" in said && change !== "text") return { answer: "refuse", reason: String(said.refuse) };
    const other = change && (said as Record<string, unknown>)[change];
    if (typeof other === "string") return { answer: "change", text: other };
  }
  throw new TypeError("a hook returned something that is not one of its answers");
}
