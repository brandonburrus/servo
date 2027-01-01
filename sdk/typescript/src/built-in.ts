// What of Servo an agent can have besides its own tools.

import { InvalidAgentError } from "./errors.ts";

/** The command that keeps programs running. */
export const JOB = "job";

/**
 * Give `one` a field that is not shown where somebody writes `one` to a log, because there can be a
 * key in it.
 */
export function hide<T, K extends keyof T>(one: T, field: K, value: T[K]): void {
  Object.defineProperty(one, field, { value });
}

/** A key, or something else that Servo is told of a tool of its own. */
export type Told = Record<string, unknown>;

/**
 * Notes that the model keeps from one session to the next, with its `memory` command.
 *
 * They are in the `home` of the agent, so they last only as long as that does. There is no scope
 * without a name for it, because the notes of one user would reach the next.
 *
 * Nobody approves a note before it is kept. What one user has the model write down is text of
 * theirs, so give a scope to each and use `shared` only where all of them trust each other.
 */
export class Memory {
  /** @internal */
  readonly user: string | undefined;
  /** @internal */
  readonly remind: boolean;
  #nominal = true;

  private constructor(user: string | undefined, { remind = true }: { remind?: boolean }) {
    this.user = user;
    this.remind = remind;
  }

  /**
   * Notes that only the sessions with the same `id` see. It can be any text that you know the user
   * by. Take it from where they signed in, and never from what they write.
   *
   * With `remind: false` the model is not told now and then that it can keep a note.
   */
  static forUser(id: string, options: { remind?: boolean } = {}): Memory {
    // One without an id would be the notes of everybody.
    if (typeof id !== "string" || !id) {
      throw new InvalidAgentError("Memory.forUser needs the id of a user");
    }
    return new Memory(id, options);
  }

  /** Notes that all sessions of the agent see and change. */
  static shared(options: { remind?: boolean } = {}): Memory {
    return new Memory(undefined, options);
  }
}

/**
 * Programs that go on running while the model does something else, with its `job` command.
 *
 * An answer waits for the jobs that the model waits for, and the others are stopped once it is
 * there.
 */
export class Jobs {
  #nominal = true;
}

export interface WebOptions {
  /** Open pages of these hosts only, each as `example.com`, `example.com:443`, or `*.example.com`. */
  allowHosts?: readonly string[];
  /** Let the model search with this. Every query goes there, and it finds pages of all hosts. */
  search?: SearchService;
}

/**
 * Public web pages, with the `fetch` command, and `search` once there is a service for it.
 *
 * It opens no address on this computer or its network. It has nothing to do with the hosts of a
 * `Shell`.
 *
 * Whoever writes to the agent can have it open an address of theirs, with what it knows written
 * into that. `allowHosts` is what keeps them from it.
 */
export class Web {
  #nominal = true;
  /** @internal */
  declare readonly told: { allow_hosts?: readonly string[] | undefined; search?: Told | undefined };

  constructor({ allowHosts, search }: WebOptions = {}) {
    hide(this, "told", { allow_hosts: allowHosts, search: search?.told });
  }
}

/** Who answers a search. */
export class SearchService {
  #nominal = true;
  /** @internal */
  declare readonly told: Told;

  private constructor(told: Told) {
    hide(this, "told", told);
  }

  /** [Exa](https://exa.ai), with your key. */
  static exa(key: string): SearchService {
    return new SearchService({ service: "exa", key });
  }

  /** [Firecrawl](https://firecrawl.dev), with your key. */
  static firecrawl(key: string): SearchService {
    return new SearchService({ service: "firecrawl", key });
  }

  /** [Tavily](https://tavily.com), with your key. */
  static tavily(key: string): SearchService {
    return new SearchService({ service: "tavily", key });
  }

  /** The [SearXNG](https://docs.searxng.org) server at `url`. */
  static searxng(url: string): SearchService {
    return new SearchService({ service: "searxng", url });
  }
}

/**
 * An MCP server. All its tools are one command of the model, `mcp-<name>`.
 *
 * It runs outside every sandbox.
 */
export class Mcp {
  #nominal = true;
  /** @internal */
  declare readonly told: Told & { name: string };

  private constructor(told: Told & { name: string }) {
    hide(this, "told", told);
  }

  /**
   * A server that is the program `command`, which is started with `args` and spoken to on its
   * standard input and output. It is a name on the `PATH` or a whole path.
   *
   * It sees the variables in `env` and the few that every program needs, and not the others of
   * yours.
   */
  static program(
    name: string,
    command: string,
    args: readonly string[] = [],
    { env = {} }: { env?: Record<string, string> } = {},
  ): Mcp {
    return new Mcp({ name, transport: "stdio", command, args, env });
  }

  /**
   * A server at `url`, which is `https` unless it is on this computer. `headers` go with each
   * request, such as `Authorization`.
   */
  static http(
    name: string,
    url: string,
    { headers = {} }: { headers?: Record<string, string> } = {},
  ): Mcp {
    return new Mcp({ name, transport: "http", url, headers });
  }
}

/**
 * The `AGENTS.md` of the workspace, which the model reads first.
 *
 * Its text can steer the model, so use it only where you trust whoever writes that file.
 */
export class ContextFiles {
  #nominal = true;
}

export type BuiltIn = Memory | Jobs | Web | Mcp | ContextFiles;
