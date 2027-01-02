import { realpathSync } from "node:fs";
import { homedir } from "node:os";
import { isAbsolute } from "node:path";
import { isDeepStrictEqual } from "node:util";

import { InvalidAgentError } from "./errors.ts";
import { messageOf } from "./schema.ts";

export interface ShellOptions {
  /** The hosts it reaches, each as `example.com`, `example.com:443`, or `*.example.com`. */
  allowHosts?: readonly string[];
  /**
   * Run it without a sandbox.
   *
   * The model can then do all that the user of your program can. That includes reading the memory
   * and the environment of your program, with every key in them. Use it only where something else
   * holds the program, such as a container that has nothing to lose.
   */
  unsandboxed?: boolean;
}

export interface WorkspaceOptions extends ShellOptions {
  /** Keep it from writing in the workspace. It still has a folder for temporary files. */
  readOnly?: boolean;
}

/**
 * A real shell for the model, with the programs of the system.
 *
 * Servo's sandbox holds it to the folder that you name here and one for temporary files. A session
 * cannot be opened on a system where that sandbox does not run.
 *
 * Everything runs in a `scratch` shell. In any other the model needs a yes for a program that does
 * more than read: give the agent `onPermission`, or let everything run with `permissions: "all"`.
 */
export class Shell {
  #folder: string | undefined;
  #options: WorkspaceOptions;

  private constructor(folder: string | undefined, options: WorkspaceOptions) {
    this.#folder = folder;
    this.#options = options;
  }

  /**
   * A shell in an empty folder of the session, which is deleted with it. It reaches no other file
   * of anybody's, and no network.
   */
  static scratch(options: ShellOptions = {}): Shell {
    return new Shell(undefined, options);
  }

  /**
   * A shell that reads and writes `folder`, which all sessions of the agent share. It reaches no
   * file beside that one, and no network.
   *
   * What is in the folder is data: an `AGENTS.md`, a skill, or a hook in it is not read by Servo.
   */
  static workspace(folder: string, options: WorkspaceOptions = {}): Shell {
    return new Shell(folder, options);
  }

  /** @internal */
  get readOnly(): boolean {
    return this.#options.readOnly ?? false;
  }

  /** @internal */
  get unsandboxed(): boolean {
    return this.#options.unsandboxed ?? false;
  }

  /** @internal Whether it is `above`, or that one without writing. */
  isWithin(above: Shell): boolean {
    const same = (one: Shell) => [one.#folder, one.#options.allowHosts ?? [], one.unsandboxed];
    return isDeepStrictEqual(same(this), same(above)) && (this.readOnly || !above.readOnly);
  }

  /** @internal What Servo is told of it. */
  describe() {
    if (this.#folder === undefined && this.readOnly) {
      throw new InvalidAgentError(
        "a scratch shell has only its own folder, so it cannot be read-only",
      );
    }
    return {
      workspace: this.#folder === undefined ? undefined : realFolder(this.#folder),
      read_only: this.readOnly,
      allow_hosts: this.#options.allowHosts ?? [],
      unsandboxed: this.unsandboxed,
      home: userHome(),
    };
  }
}

function realFolder(folder: string): string {
  try {
    return realpathSync(folder);
  } catch (error) {
    throw new InvalidAgentError(`${folder}: ${messageOf(error)}`);
  }
}

/** The home folder of whoever runs this program. */
export function userHome(): string | undefined {
  const home = homedir();
  return isAbsolute(home) ? home : undefined;
}
