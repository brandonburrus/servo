// The SDK for plugins of Servo. Servo puts this beside a plugin and replaces it when the version
// changes, so edits here do not last.

/** What a tool, a hook, or a slash command may throw to have only its message shown. */
export class PluginError extends Error {}

/** Why the service of a provider did not answer. */
export class ProviderError extends PluginError {
  constructor(
    message: string,
    options?: {
      /** The HTTP status. Servo tries again after one that can pass, and without any. */
      status?: number;
      /** In seconds. */
      retryAfter?: number;
      /** `context_length_exceeded` has Servo shorten the conversation. */
      code?: string;
      cause?: unknown;
    },
  );
}

/** What a plugin adds to a session. */
export interface Plugin {
  /** One line on what the plugin is for. */
  about?: string;
  /** Commands in the model's shell. */
  tools?: Tool[];
  hooks?: Hooks;
  /** Slash commands, by their names. */
  commands?: Record<string, SlashCommand>;
  /** Pages beside the conversation, in the Servo app and the web interface. */
  canvases?: Canvas[];
  /** Services with models. A provider in the config uses one by its `api`. */
  providers?: Provider[];
  /** Places for commands to run in. `sandbox.mode` in the config chooses one by its `mode`. */
  sandboxes?: Sandbox[];
  /** What the model reads about the plugin at the start of each session. */
  prompt?: string;
}

/**
 * Add `plugin` to the session that started this program. It resolves once the session is open,
 * so write to the session after it, and call it within 20 seconds.
 */
export function joinSession(plugin?: Plugin): Promise<Session>;

/** What answers for the providers whose `api` in the config is this one. */
export type Provider = {
  /** Lower-case letters, digits, hyphens, and underscores. */
  api: string;
  /** Which models there are, by their ids or with more about each. */
  models?(at: ProviderAt & { signal: AbortSignal }): Promise<(string | ProviderModel)[]>;
} & (
  | {
      /**
       * Send `request` to the service, and yield the answer in pieces as it comes. When this
       * throws something else than a `PluginError`, Servo tries again.
       */
      ask(
        request: ProviderRequest,
        at: ProviderAt & { signal: AbortSignal },
      ): AsyncIterable<ProviderPiece>;
      speaks?: undefined;
    }
  | {
      /** The format of the service, which Servo then speaks itself. */
      speaks:
        | "chat_completions"
        | "responses"
        | "messages"
        | "generate_content"
        | "interactions";
      /**
       * Say where the next request goes, and with which headers. What is left out stays as the
       * config has it. This runs before each request, so keep a token for as long as it is good.
       */
      connect?(at: ProviderAt & { signal: AbortSignal }): Promise<Partial<ProviderAt>>;
    }
);

/** Where a provider is, from the config of whoever uses it. */
export interface ProviderAt {
  baseUrl?: string;
  apiKey?: string;
  headers: Record<string, string>;
}

export interface ProviderModel {
  id: string;
  name?: string;
  /** In tokens. */
  contextWindow?: number;
  maxOutputTokens?: number;
  /** How much it can be asked to think. An empty list says that it cannot be. */
  efforts?: string[];
  /** Whether it reads images. */
  images?: boolean;
}

/** The conversation so far, as the model is to read it. */
export interface ProviderRequest {
  model: string;
  system: string;
  messages: {
    role: "user" | "assistant" | "tool";
    parts: ProviderPart[];
    /** The `id` of the call that this is the result of. */
    call?: string;
    /** Whether that call failed. */
    failed?: boolean;
  }[];
  tools: { name: string; about: string; input: Record<string, unknown> }[];
  /** How much it is to think, such as `high`. */
  effort?: string;
  maxOutputTokens?: number;
  /** The JSON Schema of the answer, when it has to be JSON. */
  schema?: Record<string, unknown>;
  /** What else the config sets for the request. */
  settings: Record<string, unknown>;
}

/**
 * A piece of a message. What a service needs to get back with one, such as a signature, goes
 * into `keep`, and comes with the piece in each later request.
 */
export type ProviderPart =
  | { type: "text"; text: string; keep?: unknown }
  | { type: "thinking"; text: string; keep?: unknown }
  /** One whole call of a tool, with its arguments as JSON in text. */
  | { type: "call"; id: string; name: string; arguments: string; keep?: unknown }
  /** Only in a request. `data` is in base64. */
  | { type: "file"; media_type: string; name: string; data: string };

export type ProviderPiece =
  | Exclude<ProviderPart, { type: "file" }>
  /** The tokens: `input` with those that were cached, and `output` with those for thinking. */
  | {
      type: "usage";
      input: number;
      output: number;
      cached?: number;
      cacheWritten?: number;
      thinking?: number;
      costMicros?: number;
    }
  /** Only when the model is not done: it reached its limit, or refused. */
  | { type: "end"; reason: "length" | "refused" };

/** Where commands run when `sandbox.mode` in the config is this `mode`, such as a container. */
export interface Sandbox {
  /** Lower-case letters, digits, hyphens, and underscores. */
  mode: string;
  /** One line on where commands run, for the owner and the model. */
  about: string;
  /**
   * Get it ready, before the first command of a session or of an agent. Commands wait for this.
   * `signal` tells when none does any more.
   */
  open(at: SandboxAt, context: { signal: AbortSignal }): Promise<OpenSandbox>;
}

/**
 * What the commands work with. Every path is one on this computer, and the commands look for it
 * at the same place.
 */
export interface SandboxAt {
  /** The folder that commands start in. */
  workspace: string;
  /** The folder for their temporary files. */
  temp: string;
  /** Everything they need, the two above included. `writes` says whether commands change it. */
  paths: { path: string; writes: boolean }[];
  /** What no command is to read, from `sandbox.read_deny` in the config. */
  closed: string[];
  /** From `sandbox.network` in the config. */
  network: "open" | "allowlist" | "off";
  /** The hosts that `allowlist` lets commands reach. */
  hosts: string[];
}

/** A sandbox that is ready. */
export interface OpenSandbox {
  /**
   * The program that brings a command into the sandbox, with its arguments. Servo puts the
   * command after them. `{cwd}` becomes the folder that the command runs in, and the word
   * `{env}` becomes `--env` and a name for each of its variables. Without `{env}`, the program is
   * given the variables itself.
   */
  command: string[];
  /** The variables that stay out, such as `HOME`, or `XDG_*` for all that begin with it. */
  without?: string[];
  /** Variables for the program only, such as `DOCKER_HOST`. */
  variables?: Record<string, string>;
  /**
   * End a command with everything it started. Each of its processes has `run` as the variable
   * `SERVO_RUN`. The command can be over already. Without this, Servo ends only the program that
   * brought it there.
   */
  stop?(run: string, signal: "INT" | "TERM" | "KILL"): Promise<void>;
  /** Take the sandbox down. No command uses it any more. */
  close?(): Promise<void>;
}

/** A command in the model's shell. */
export interface Tool {
  /** Lower-case letters, digits, and hyphens. */
  name: string;
  /** What it is for: one line for the list of commands, and the rest for `--help`. */
  about: string;
  /** The JSON Schema of the arguments, which is an object. Each property is a flag. */
  input?: Record<string, unknown>;
  /** It changes nothing, so nobody is asked about it and a read-only session has it too. */
  reads?: boolean;
  /** Ask the person before each call, whatever the permissions say. */
  asks?: boolean;
  /** Subcommands. A tool with any takes nothing itself. */
  tools?: Tool[];
  /** What the model reads. Anything but a string is written as JSON. */
  run?(args: any, context: ToolContext): unknown;
}

export interface ToolContext {
  session: Session;
  /** Aborted when the call is stopped. */
  signal: AbortSignal;
}

/** Define a tool, with `Args` as the type of its arguments. */
export function defineTool<Args = Record<string, any>>(
  name: string,
  tool: Omit<Tool, "name" | "run"> & {
    run?(args: Args, context: ToolContext): unknown;
  },
): Tool;

export interface HookContext extends ToolContext {
  /** Whether it is about an agent that the session started. */
  subagent: boolean;
}

type Answer<T> = T | undefined | void | Promise<T | undefined | void>;

/** Each can look at what happens and say nothing, which lets it through. */
export interface Hooks {
  /** Before a line of the shell runs. When this throws, the line does not run. */
  toolBefore?(
    input: { line: string; about?: string },
    context: HookContext,
  ): Answer<{ refuse: string } | { line: string }>;
  /** Before the model reads what a line printed. When this throws, the model reads none of it. */
  toolAfter?(
    output: { line: string; text: string; exitCode?: number },
    context: HookContext,
  ): Answer<{ text: string }>;
  /** Before each request to the model. */
  modelBefore?(
    request: { model: string; messages: number },
    context: HookContext,
  ): Answer<{ refuse: string }>;
}

export interface SlashCommand {
  /** One line on what it does. */
  about: string;
  /** The arguments that it takes, such as `[branch]`. */
  usage?: string;
  /** `args` is what was typed after the name. A string that it returns is printed. */
  run(args: string, context: CommandContext): unknown;
}

export interface CommandContext extends ToolContext {
  ui: CommandUi;
}

/** Ways to ask the person. An answer is `undefined` when there is none. */
export interface Ui {
  ask(question: string): Promise<string | undefined>;
  confirm(question: string): Promise<boolean>;
  choose(question: string, choices: string[]): Promise<string | undefined>;
  chooseSeveral(question: string, choices: string[]): Promise<string[]>;
}

/** What a slash command can also do, where it was typed. */
export interface CommandUi extends Ui {
  /** Print Markdown below the command. */
  print(text: string): Promise<void>;
  /** Put text into the message field. */
  fill(text: string): Promise<void>;
  /** Have the person choose one of a list. */
  pick<Item extends string | { label: string; detail?: string }>(
    title: string,
    items: Item[],
  ): Promise<Item | undefined>;
  /** Show a page of text until the person closes it. */
  page(title: string, text: string): Promise<void>;
}

/**
 * A page beside the conversation. The person opens it with the + beside the tabs, the model with
 * `canvas open`, and the plugin with `session.canvas.open`.
 */
export interface Canvas<Input = any> {
  /** Lower-case letters, digits, and hyphens. */
  name: string;
  /** What its tab says. */
  title?: string;
  /**
   * The icon of its tab, by its name in https://lucide.dev/icons, such as `rocket`. The app has
   * some three hundred of them, and its usual one for any other name. The person can choose another.
   */
  icon?: string;
  /** One line on what it is for, for the person and the model. */
  about: string;
  /**
   * A folder with an `index.html`, or an HTML file, in the folder of the plugin. The page
   * reaches no network, and uses `servo` to talk to the plugin. Leave it out when the plugin
   * has a server of its own for the page, and return its address from `open`.
   */
  page?: string;
  /** The JSON Schema of what it can be opened with, which is an object. */
  input?: Record<string, unknown>;
  /**
   * With a `page`, what it returns is `servo.data` there. Without one, it returns where the page
   * is, as `{ url: "http://127.0.0.1:4000/" }` ({@link CanvasAddress}): a server of the plugin on this computer, such as
   * one that `listen(0, "127.0.0.1")` started. The page reaches that server and nothing else,
   * with `fetch`, `EventSource`, and `WebSocket` as in a browser.
   *
   * It is called again while the canvas is open when somebody opens it with other input, and
   * with the same input after the plugin or the session was started again.
   */
  open?(input: Input, context: CanvasContext): unknown;
  /** Its tab was closed, so a server that it has can end. */
  close?(context: CanvasContext): unknown;
  /** What the page can do with `servo.call`, and the model with `canvas do`, by their names. */
  actions?: Record<string, CanvasAction>;
}

/** Where a server of the plugin has the page of a canvas. */
export interface CanvasAddress {
  /** It starts with `http://127.0.0.1:` or `http://localhost:`. */
  url: string;
  /** What the tab says from now on. */
  title?: string;
}

export interface CanvasAction {
  /** One line on what it does. */
  about: string;
  /** The JSON Schema of its input, which is an object. */
  input?: Record<string, unknown>;
  /** It changes nothing, so the person is not asked when the model uses it. */
  reads?: boolean;
  /** What it returns goes to whoever ran it, as JSON. */
  run(input: any, context: CanvasContext): unknown;
}

export interface CanvasContext {
  session: Session;
  /** The canvas that it is about. */
  canvas: {
    /** Give the page other data. */
    update(data: unknown): Promise<void>;
    close(): Promise<void>;
  };
}

/** Define a canvas, with `Input` as the type of what it is opened with. */
export function createCanvas<Input = Record<string, any>>(canvas: Canvas<Input>): Canvas;

/** `servo` in the page of a canvas. */
export interface CanvasPage<Data = any, Saved = any> {
  /** What the plugin gave it last. */
  readonly data: Data | null;
  /** Calls `listener` with the data now, and each time that it changes. */
  onData(listener: (data: Data | null) => void): () => void;
  /** Runs an action of the plugin. */
  call(action: string, input?: unknown): Promise<any>;
  /** What the page kept with `save`, in this session. */
  readonly saved: Saved | null;
  /** Keep this, as JSON, for the next time that the page is shown. */
  save(value: Saved): void;
}

export interface Events {
  "turn.started": {};
  /** `reason` is `completed`, or why the turn did not get to its end. */
  "turn.ended": { reason: string };
  /** A message to the model. */
  message: { text: string };
  "session.ended": {};
}

/** The session that the plugin is in. */
export interface Session {
  readonly id: string;
  /** The folder that the session works in. */
  readonly cwd: string;
  /** The model at the start, as `provider/model`. */
  readonly model?: string;
  /** The version of Servo. */
  readonly servo: string;
  /** Start a turn with this message. `cause` says what it is about, for the person. */
  send(text: string, options?: { cause?: string }): Promise<void>;
  /** Have the model read this with the next request, without a turn of its own. */
  tell(text: string): Promise<void>;
  /** Read the conversation. */
  context(): Promise<Context>;
  /** Leave the messages with these ids out of what the model reads from now on. */
  dropMessages(ids: string[]): Promise<void>;
  /** Have the model read `text` in place of the messages with these ids. */
  summarizeMessages(ids: string[], text: string): Promise<void>;
  /** Keep the messages with these ids from being dropped or summarized. */
  pinMessages(ids: string[]): Promise<void>;
  unpinMessages(ids: string[]): Promise<void>;
  rename(title: string): Promise<void>;
  /** Keep a line in the session for the person. With `hint`, it is a warning. */
  log(message: string, options?: { hint?: string }): Promise<void>;
  /** Call `listener` each time this happens. Call what it returns to stop that. */
  on<Name extends keyof Events>(
    event: Name,
    listener: (details: Events[Name]) => unknown,
  ): () => void;
  status: {
    /** Show this beside the message field, or nothing. */
    set(text?: string): Promise<void>;
  };
  ui: Ui;
  models: {
    /** Ask a model beside the conversation. Without `model`, it is a small one. */
    ask(question: {
      instructions?: string;
      input: string;
      /** The JSON Schema of the answer. */
      schema?: Record<string, unknown>;
      /** As `provider/model`. */
      model?: string;
      maxOutputTokens?: number;
    }): Promise<{ text: string; complete: boolean; model: string; costMicros?: number }>;
  };
  shell: {
    /**
     * Run a line of `bash` in the sandbox of the session, under its permissions. Servo's own
     * commands, such as `memory` and `agent`, are there too.
     */
    run(
      line: string,
      options?: {
        /** What it is for, when the person is asked about it. */
        about?: string;
        /** In seconds. */
        timeout?: number;
        input?: string;
      },
    ): Promise<{
      exitCode?: number;
      stdout: string;
      stderr: string;
      /** Whether it printed more than what is here. */
      cut: boolean;
      /** Why it was stopped, or why it did not run. */
      problem?: string;
    }>;
  };
  agents: {
    /** Start an agent. It works on its own until it is done or stopped. */
    start(
      task: string,
      options?: { label?: string; model?: string; instructions?: string; readOnly?: boolean },
    ): Promise<Agent>;
  };
  /** The canvases of the plugin, by their names. */
  canvas: {
    /** Open one, in an app that has the session open. */
    open(name: string, input?: Record<string, unknown>): Promise<void>;
    /** Give the page of an open one other data. */
    update(name: string, data: unknown): Promise<void>;
    close(name: string): Promise<void>;
  };
  /** What the plugin keeps, as JSON: for the session, the project, or all sessions. */
  store: { session: Store; project: Store; user: Store };
}

export interface Agent {
  readonly id: string;
  wait(): Promise<{ state: string; answer?: string }>;
  send(text: string): Promise<void>;
  stop(): Promise<void>;
}

export interface Store {
  get<Value = any>(key: string): Promise<Value | undefined>;
  set(key: string, value: unknown): Promise<void>;
  delete(key: string): Promise<void>;
}

export interface Context {
  messages: { id: string; role: "user" | "assistant" | "outside"; text: string }[];
  /** The tokens of the last request. */
  tokens?: number;
  /** The most tokens that the model takes. */
  limit?: number;
}
