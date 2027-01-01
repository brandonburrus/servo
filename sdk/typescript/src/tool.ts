// The commands that run in the developer's own program.

import { InvalidAgentError, ToolError } from "./errors.ts";
import {
  type AnySchema,
  check,
  type JsonSchema,
  jsonSchemaOf,
  messageOf,
  type OutputOf,
  type StandardSchema,
} from "./schema.ts";

/** How long a function that was told to stop may still take. */
const TO_STOP_MS = 2_000;

/** One call of a tool. */
export interface Call<Context = any> {
  /**
   * What the session was given as its context. This is where the identity of a user belongs: an
   * argument is written by the model, and so by whoever writes to it.
   */
  readonly context: Context;
  /** Aborted when the call is to stop: the run was interrupted, or the call took too long. */
  readonly signal: AbortSignal;
}

interface Named {
  /** Lower-case letters, digits, and hyphens. */
  name: string;
}

interface About {
  /** What it is for: one line for the list of commands, and the rest for `--help`. */
  about: string;
  /**
   * Ask `onPermission` before each call. On a tool with subtools this holds for all of them.
   * Without it a call needs nobody's yes.
   */
  asks?: boolean;
}

/** What it takes is described by a schema of Zod, ArkType, or the like, which gives `run` its type. */
export interface RunsChecked<S extends StandardSchema> extends About {
  input: S;
  /** What it returns is printed: text as it is, the rest as JSON. */
  run(args: OutputOf<S>, call: Call): unknown;
}

/** What it takes is described by a JSON Schema, which is an object. Each property is a flag. */
export interface Runs<Args = any> extends About {
  input?: JsonSchema;
  /** What it returns is printed: text as it is, the rest as JSON. */
  run(args: Args, call: Call): unknown;
}

/** Only has subcommands, by their names. */
export interface Group extends About {
  subtools: Record<string, Subtool>;
}

type Run = (args: Record<string, unknown>, call: Call) => Promise<string>;

/** What Servo is told of a tool. */
export interface ToldTool {
  name: string;
  about: string;
  input: JsonSchema;
  asks?: boolean | undefined;
  subtools?: ToldTool[];
}

/** A command of the model's that runs in this program, from {@link tool}. */
export class Tool {
  #nominal = true;
  /** @internal */
  readonly told: ToldTool;
  /** @internal */
  readonly runs: ReadonlyMap<string | undefined, Run>;

  /** @internal */
  constructor(told: ToldTool, runs: ReadonlyMap<string | undefined, Run>) {
    this.told = told;
    this.runs = runs;
  }
}

/** A subcommand of a tool, from {@link subtool}. */
export class Subtool {
  #nominal = true;
  /** @internal */
  readonly made: Runs & { input?: AnySchema };

  /** @internal */
  constructor(made: Runs & { input?: AnySchema }) {
    this.made = made;
  }
}

/**
 * Make a function a command of the model's, which writes `name --flag value`.
 *
 * It runs with everything that this program can do, whatever the model's own commands can reach.
 * The model writes the arguments, and whoever writes to the agent can talk it into any of them.
 *
 * The model reads the message of a {@link ToolError} that it throws, so that should hold nothing
 * that the user may not read. Any other error is written to the console, and the model learns only
 * that the tool failed.
 */
export function tool<S extends StandardSchema>(made: Named & RunsChecked<S>): Tool;
export function tool<Args = any>(made: Named & Runs<Args>): Tool;
export function tool(made: Named & Group): Tool;
export function tool(made: Named & (Group | (Runs & { input?: AnySchema }))): Tool {
  const { name, about, asks } = made;
  if (!("subtools" in made)) {
    return new Tool(told(name, made), new Map([[undefined, runOf(name, made)]]));
  }
  const below = Object.entries(made.subtools);
  const subtools = below.map(([own, { made: one }]) =>
    told(own, { ...one, asks: Boolean(asks || one.asks) }, `${name} ${own}`),
  );
  const runs = below.map(([own, { made: one }]) => [own, runOf(`${name} ${own}`, one)] as const);
  return new Tool({ name, about, asks, input: {}, subtools }, new Map(runs));
}

/** One of the `subtools` of a {@link tool}, made in the same way. */
export function subtool<S extends StandardSchema>(made: RunsChecked<S>): Subtool;
export function subtool<Args = any>(made: Runs<Args>): Subtool;
export function subtool(made: Runs & { input?: AnySchema }): Subtool {
  return new Subtool(made);
}

function told(name: string, made: Runs & { input?: AnySchema }, whole = name): ToldTool {
  if (typeof made.run !== "function") {
    throw new InvalidAgentError(`the tool ${whole} has no function to run`);
  }
  const input = made.input ? jsonSchemaOf(made.input, `the tool ${whole}`) : {};
  return { name, about: made.about, asks: made.asks, input };
}

function runOf(name: string, made: Runs & { input?: AnySchema }): Run {
  return async (given, call) => {
    const args = await check(made.input, given);
    if ("errors" in args) {
      const wrong = args.errors.map(({ path, message }) => (path ? `${path}: ${message}` : message));
      throw new ToolError(`the arguments do not fit: ${wrong.join("; ")}`);
    }
    const returned = await made.run(args.value, call);
    if (returned === undefined || returned === null) return "";
    if (typeof returned === "string") return returned;
    try {
      return JSON.stringify(returned) ?? "";
    } catch (error) {
      throw new ToolError(`the result of ${name} could not be written as JSON: ${messageOf(error)}`);
    }
  };
}

/** What a call comes to, for Servo. */
export interface Done {
  text: string;
  is_error?: boolean;
}

/** Run what was asked for, and give up on it a moment after `call` is to stop. */
export async function runTool(
  tools: readonly Tool[],
  asked: { command: string; subcommand?: string | null; arguments?: Record<string, unknown> },
  call: Call,
): Promise<Done> {
  const { command, subcommand, arguments: args = {} } = asked;
  const run = tools.find(({ told }) => told.name === command)?.runs.get(subcommand ?? undefined);
  if (!run) return { text: "this program has no such tool", is_error: true };
  const ran = run(args, call).then(
    (text): Done => ({ text }),
    (error: unknown): Done => {
      if (error instanceof ToolError) return { text: error.message, is_error: true };
      // The program's own log has the details, which are not for whoever writes to the agent.
      if (!call.signal.aborted) console.error(`the tool ${command} failed:`, error);
      return { text: "the tool failed", is_error: true };
    },
  );
  return Promise.race([ran, stopped(call.signal)]);
}

/** Settles a while after `signal`, and never without it. */
function stopped(signal: AbortSignal): Promise<Done> {
  return new Promise((resolve) => {
    const stop = () => {
      const late = setTimeout(() => resolve({ text: "it was stopped", is_error: true }), TO_STOP_MS);
      late.unref();
    };
    if (signal.aborted) stop();
    else signal.addEventListener("abort", stop, { once: true });
  });
}
