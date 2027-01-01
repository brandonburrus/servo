import { resolve } from "node:path";

import { describeBelow } from "./below.ts";
import { type BuiltIn, ContextFiles, hide, JOB, Jobs, Mcp, Memory, Web } from "./built-in.ts";
import { InterruptedError, InvalidAgentError, RefusedError } from "./errors.ts";
import { describeHooks, type Hooks } from "./hooks.ts";
import { checkLimits, type Decision, type Limits, type Permission, type Question, type Reply } from "./options.ts";
import { Program } from "./program.ts";
import type { RunResult } from "./result.ts";
import type { AnySchema, JsonSchema, OutputOf, StandardSchema } from "./schema.ts";
import { findServo, makeHome } from "./servo.ts";
import {
  Live,
  type OutputOptions,
  type RunOptions,
  type RunStream,
  Session,
  streamLater,
} from "./session.ts";
import { Shell, userHome } from "./shell.ts";
import { type ToldTool, Tool } from "./tool.ts";

/** @internal The command that opens the skills of an agent. */
export const SKILL = "skill";
/** The command that asks whoever the agent talks to. */
const ASK_USER = "ask-user";

/** What an {@link AgentLoop} is made of. */
export interface LoopOptions {
  /** What you call it, with lower-case letters, digits, and hyphens. */
  name: string;
  /**
   * The model it runs on, which is written `provider/model`. Each agent needs one, but for one that
   * another has: it runs on the model of that one when nothing is said here.
   */
  model?: string;
  /** What the model reads first: what it is, whom it talks to, and what it is for. */
  instructions?: string;
  /**
   * Tools of your own, from `tool`, and those of Servo: {@link Web}, {@link Memory}, {@link Jobs},
   * {@link Mcp}, and {@link ContextFiles}.
   */
  tools?: readonly (Tool | BuiltIn)[];
  /**
   * Agents that the model can start, with its `agent` command. Each works on one task in a
   * conversation of its own, and its answer comes back to this one.
   *
   * The model chooses by what an agent is for, so it needs `about`, and `instructions`. It has its
   * own tools and no others: list the same tool in both when both are to have it. This agent does not
   * get what only that one has.
   *
   * It works in the session and the shell of this one, so a `shell` of its own can only be the same
   * one without writing. The `limits` of this one hold for both together, and its own, when it has
   * some, for each task. Handlers, `hooks`, keys, settings, and further agents belong to this one. No
   * session is opened when the other has such a thing of its own.
   */
  agents?: readonly Agent[];
  /** Functions of yours that run at fixed points of each run. */
  hooks?: Hooks;
  /** The shell that the model has. Without this it is {@link Shell.scratch}. */
  shell?: Shell;
  /**
   * Which lines of the shell run at once. Without this it is `all` in a sandboxed
   * {@link Shell.scratch}, where there is nothing to protect, and `manual` in any other. That one
   * asks `onPermission` about each program that does more than read.
   *
   * The agent's own commands run in every mode, also in a pipe or a script, but for a tool that asks.
   */
  permissions?: "all" | "auto" | "manual";
  /** What each run may use. Without this it is 50 requests. */
  limits?: Limits;
  /**
   * Decide what the model may run when that is not decided yet, such as a tool that asks. Without a
   * handler it is refused. It can take as long as a person needs.
   */
  onPermission?: (asked: Permission) => Decision | Promise<Decision>;
  /**
   * The key of the provider. It goes to Servo over the connection, and is in no file and in the
   * environment of no command.
   */
  apiKey?: string;
  /**
   * The variable that has the key of the provider. Without this it is the usual one of the provider,
   * such as `ANTHROPIC_API_KEY`.
   */
  apiKeyEnv?: string;
  /**
   * Keep the sessions in this folder, so that `resume` can go on with one later. Without this each is
   * deleted once it ends, and the rest, such as what {@link Memory} holds, goes with the program.
   *
   * Name it once, and use {@link Agent.with} for what differs from user to user: each agent that is
   * made with a home starts another `servo`, and one at a time uses a folder. Your own `~/.servo` is
   * not one for an agent.
   */
  home?: string;
  /** The `servo` program to start. Without this it is the one that came with this package. */
  servo?: string;
  /**
   * Settings of Servo's config by their keys, such as `providers.local.base_url`. The files of an
   * installed Servo are not read, so this is all the config there is.
   */
  settings?: Readonly<Record<string, unknown>>;
}

/** What an {@link Agent} is made of. */
export interface AgentOptions extends LoopOptions {
  /** What it is for, in a sentence. The model of an agent that has it reads this to choose. */
  about?: string;
  /** Folders of skills. Each has a folder for every skill, with a `SKILL.md`. */
  skills?: readonly string[];
  /**
   * Let the model ask whoever it talks to, with its `ask-user` command, and give the answer. It gets
   * questions that are asked together one after the other, and the run always waits for them.
   */
  onQuestion?: (asked: Question) => Reply | Promise<Reply>;
}

export interface SessionOptions {
  /**
   * What the session is about for your program, such as who the user is. The tools, hooks, and
   * handlers get it with each call, and the model does not see it.
   */
  context?: unknown;
}

/** @internal What Servo is told of an agent. */
export interface DescribedAgent {
  model: string;
  instructions: string;
  tools: ToldTool[];
  commands: string[];
  skills: string[];
  settings: Record<string, unknown>;
  memory?: { user?: string | undefined };
  subagents: Record<string, unknown>[];
  only_below: string[];
  hooks: string[];
  web?: Web["told"];
  mcp_servers: Mcp["told"][];
  context_files: boolean;
  shell: ReturnType<Shell["describe"]>;
  key?: string | undefined;
}

/** @internal */
export function listOf<T>(list: readonly T[] | undefined): readonly T[] {
  return list ?? [];
}

/** The `servo` that agents made from each other run their sessions in, once there is one. */
interface Running {
  program?: Promise<Program> | undefined;
}

/** A `servo` whose agents and sessions nobody has any more, which can end. */
const unused = new FinalizationRegistry<Promise<Program>>((starting) => {
  starting.then((program) => program.end()).catch(() => {});
});

abstract class Described<Options extends LoopOptions> {
  /** @internal */
  declare readonly options: Options & AgentOptions;
  /** @internal */
  readonly running: Running;

  /** @internal */
  constructor(options: Options, running: Running = {}) {
    hide(this, "options", { ...options });
    this.running = running;
  }

  /** What you call it. */
  get name(): string {
    return this.options.name;
  }

  /**
   * Say `text`, and wait for the result. The model does not know of any other run: a `session` is for
   * more than one message.
   *
   * It throws an `AgentError` that says why when the agent cannot be built, when there is no `servo`
   * to run it, and when there is no answer.
   */
  run(text: string, options?: SessionOptions & RunOptions): Promise<RunResult>;
  run<S extends StandardSchema>(
    text: string,
    options: SessionOptions & OutputOptions<S>,
  ): Promise<RunResult<OutputOf<S>>>;
  run<T = any>(
    text: string,
    options: SessionOptions & OutputOptions<JsonSchema>,
  ): Promise<RunResult<T>>;
  async run(
    text: string,
    options: SessionOptions & RunOptions & { output?: AnySchema } = {},
  ): Promise<RunResult<any>> {
    const session = await this.#sessionUntil(options.signal, options);
    try {
      return await session.run(text, options as OutputOptions<JsonSchema>);
    } finally {
      await session.close().catch(() => {});
    }
  }

  /** The same, with what happens until the result is there. */
  stream(text: string, options: SessionOptions & RunOptions = {}): RunStream {
    const stop = new AbortController();
    const signal = AbortSignal.any([stop.signal, ...(options.signal ? [options.signal] : [])]);
    const opening = this.#sessionUntil(signal, options).then((session) => {
      const run = session.stream(text, { signal });
      const close = () => session.close().catch(() => {});
      run.result().then(close, close);
      return run;
    });
    return streamLater(opening, () => stop.abort());
  }

  /**
   * Begin a conversation. It throws an `AgentError` when the agent cannot be built, or there is no
   * `servo` to run it.
   */
  session(options: SessionOptions = {}): Promise<Session> {
    return this.#open(undefined, options);
  }

  /**
   * Go on with the session `id`, which is in the `home` of this agent. It fails as `session` does, and
   * when there is no such session.
   */
  resume(id: string, options: SessionOptions = {}): Promise<Session> {
    return this.#open(id, options);
  }

  /**
   * End all sessions of this agent, and of those that were made from it, with the `servo` they run in.
   * That happens by itself when your program ends, or has no use for the agent any more. Another run
   * starts a new one.
   */
  async close(): Promise<void> {
    const { program } = this.running;
    this.running.program = undefined;
    unused.unregister(this.running);
    await (await program?.catch(() => undefined))?.end();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }

  /** @internal What {@link Agent.with} makes the other one of. */
  protected changed(more: Partial<Options>): [Options, Running] {
    const old = { ...this.options };
    // One key takes the place of the other.
    if (more.apiKeyEnv !== undefined) old.apiKey = undefined;
    if (more.apiKey !== undefined) old.apiKeyEnv = undefined;
    const options = {
      ...old,
      ...more,
      tools: [...listOf(old.tools), ...listOf(more.tools)],
      agents: [...listOf(old.agents), ...listOf(more.agents)],
      settings: { ...old.settings, ...more.settings },
    };
    // These are of the program.
    const isOther = "home" in more || "servo" in more || "shell" in more;
    return [options, isOther ? {} : this.running];
  }

  /** A session, unless `signal` is aborted first. */
  async #sessionUntil(signal: AbortSignal | undefined, options: SessionOptions): Promise<Session> {
    if (signal?.aborted) throw new InterruptedError();
    const opening = this.session(options);
    if (!signal) return opening;
    let stop = () => {};
    const aborted = new Promise<undefined>((resolve) => {
      stop = () => resolve(undefined);
      signal.addEventListener("abort", stop, { once: true });
    });
    const session = await Promise.race([opening, aborted]);
    signal.removeEventListener("abort", stop);
    if (session) return session;
    opening.then((late) => late.close()).catch(() => {});
    throw new InterruptedError();
  }

  async #open(id: string | undefined, { context }: SessionOptions): Promise<Session> {
    const agent = this.#describe();
    const { workspace } = agent.shell;
    const started = workspace === undefined ? { chat: true } : { cwd: workspace };
    const program = await this.#program();
    const which = id === undefined ? { new: started } : { id };
    const opening = await program.call("sessions.open", { ...which, agent });
    if (!opening.opened) throw needs(opening.needs?.kind);
    const { limits = {}, hooks = {}, tools, agents, onPermission, onQuestion } = this.options;
    const below = listOf(agents).flatMap(({ options }) => listOf(options.tools));
    const all = [...listOf(tools), ...below].filter((it) => it instanceof Tool);
    const handlers = { onPermission, onQuestion };
    const made = { limits, hooks, tools: all, handlers, context };
    const live = await Live.begin(program, opening.opened, id !== undefined, made);
    // The session keeps its `servo` from ending.
    return new Session(live, this.running);
  }

  /** The `servo` that runs, or a new one. */
  async #program(): Promise<Program> {
    const { running } = this;
    while (running.program) {
      const last = running.program;
      const program = await last.catch(() => undefined);
      if (program && !program.isOver) return program;
      // Another session can have started one meanwhile.
      if (running.program === last) running.program = undefined;
    }
    const { servo, home, shell } = this.options;
    const starting = (async () => {
      const found = findServo(servo);
      // Without a sandbox its commands are those of whoever runs this.
      return Program.start(found, makeHome(home), shell?.unsandboxed ? userHome() : undefined);
    })();
    running.program = starting;
    unused.unregister(running);
    unused.register(running, starting, running);
    return starting;
  }

  /** What Servo is told of it. */
  #describe(): DescribedAgent {
    const { name, model, instructions = "", skills, onQuestion, permissions } = this.options;
    if (!model) throw new InvalidAgentError(`the agent ${name} has no model`);
    checkLimits(name, this.options.limits);
    const told: DescribedAgent = {
      model,
      instructions,
      tools: [],
      commands: [],
      skills: listOf(skills).map((folder) => resolve(folder)),
      settings: { ...this.options.settings },
      subagents: [],
      only_below: [],
      hooks: describeHooks(this.options.hooks ?? {}),
      mcp_servers: [],
      context_files: false,
      shell: (this.options.shell ?? Shell.scratch()).describe(),
      key: keyOf(this.options),
    };
    if (told.skills.length > 0) told.commands.push(SKILL);
    if (onQuestion) told.commands.push(ASK_USER);
    if (permissions) told.settings["permissions.mode"] = permissions;
    for (const one of listOf(this.options.tools)) {
      if (one instanceof Tool) told.tools.push(one.told);
      else if (one instanceof Memory) {
        told.memory = { user: one.user };
        told.settings["memory.remind"] = one.remind;
      } else if (one instanceof Jobs) told.commands.push(JOB);
      else if (one instanceof Web) told.web = one.told;
      else if (one instanceof Mcp) told.mcp_servers.push(one.told);
      else if (one instanceof ContextFiles) told.context_files = true;
      else throw new InvalidAgentError(`one of the tools of ${name} is none: make it with tool()`);
    }
    for (const one of listOf(this.options.agents)) describeBelow(one.options, this.options, told);
    return told;
  }
}

/**
 * An agent with what most need: your tools, the skills you name, and a way to ask whoever it talks
 * to.
 */
export class Agent extends Described<AgentOptions> {
  constructor(options: AgentOptions);
  /** @internal */
  constructor(options: AgentOptions, running?: Running);
  constructor(options: AgentOptions, running?: Running) {
    super(options, running);
  }

  /**
   * The same agent with `more`, such as the {@link Memory} of one user. Its `tools`, `agents`, and
   * `settings` are added to those that are there, and the rest takes their place.
   *
   * Both run their sessions in one `servo`, unless the other has a `home`, a `servo`, or a `shell` of
   * its own.
   */
  with(more: Partial<AgentOptions>): Agent {
    return new Agent(...this.changed(more));
  }
}

/** What only an {@link Agent} has. */
const NOT_OF_A_LOOP = ["about", "skills", "onQuestion"];

/**
 * An agent that has only what you give it. {@link Agent} is the same with a few commands of Servo.
 *
 * Without any tool the model has the programs of the system and nothing of yours.
 */
export class AgentLoop extends Described<LoopOptions> {
  constructor(options: LoopOptions);
  /** @internal */
  constructor(options: LoopOptions, running?: Running);
  constructor(options: LoopOptions, running?: Running) {
    const other = NOT_OF_A_LOOP.find((name) => name in options);
    if (other) throw new InvalidAgentError(`an AgentLoop has no ${other}, which an Agent has`);
    super(options, running);
  }

  /** The same with `more`, as {@link Agent.with} has it. */
  with(more: Partial<LoopOptions>): AgentLoop {
    return new AgentLoop(...this.changed(more));
  }
}

/** The key of the provider. Servo says so when it needs one and has none. */
function keyOf({ name, apiKey, apiKeyEnv, model = "" }: LoopOptions): string | undefined {
  if (apiKey !== undefined && apiKeyEnv !== undefined) {
    throw new InvalidAgentError(`the agent ${name} has both apiKey and apiKeyEnv`);
  }
  if (apiKey !== undefined) return apiKey;
  if (apiKeyEnv !== undefined) {
    const key = process.env[apiKeyEnv];
    if (!key) throw new InvalidAgentError(`the variable ${apiKeyEnv} has no key in it`);
    return key;
  }
  const names = keyVariables(model.split("/")[0] ?? "");
  return names.map((name) => process.env[name]).find(Boolean);
}

/** The variables that the key of `provider` is looked for in, the first one first. */
export function keyVariables(provider: string): string[] {
  const others: Record<string, string[]> = {
    google: ["GEMINI_API_KEY", "GOOGLE_API_KEY"],
    "opencode-go": ["OPENCODE_API_KEY"],
    vercel: ["AI_GATEWAY_API_KEY"],
    zai: ["ZHIPU_API_KEY"],
    "zai-coding": ["ZHIPU_API_KEY"],
  };
  return others[provider] ?? [`${provider.toUpperCase().replaceAll("-", "_")}_API_KEY`];
}

/** Why nothing was opened, where an app would ask its owner. */
function needs(kind: string | undefined): RefusedError {
  const [problem, hint] =
    kind === "provider"
      ? [
          "the provider of the model is not set up",
          "give the agent a key with apiKey, and a provider that Servo does not know its " +
            "providers.<name>.base_url in settings",
        ]
      : kind === "locked" || kind === "stop_old"
        ? ["the session is open in another program", "close it there first"]
        : ["the session needs something that a program cannot give it", ""];
  return new RefusedError("not_available", problem, hint);
}
