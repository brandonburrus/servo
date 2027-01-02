// Where the `servo` is that runs the sessions, and where it keeps its files.

import { accessSync, constants, mkdirSync, mkdtempSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";

import { NoServoError } from "./errors.ts";
import { messageOf } from "./schema.ts";

/** How the folders begin that go with a program. */
const PREFIX = "servo-agent-home-";

/**
 * The `servo` to start: the one that was named, the one that came with this package, or the one on
 * the `PATH`.
 */
export function findServo(named: string | undefined): string {
  if (named?.includes("/")) return resolve(named);
  if (!named) {
    const carried = `servo-agent-sdk-${process.platform}-${process.arch}/bin/servo`;
    try {
      return createRequire(import.meta.url).resolve(carried);
    } catch {
      // A package manager can leave out what is optional.
    }
  }
  const name = named ?? "servo";
  for (const folder of (process.env["PATH"] ?? "").split(delimiter)) {
    const program = resolve(folder, name);
    if (folder && isProgram(program)) return program;
  }
  if (named) throw new NoServoError(`there is no ${named} on the PATH`);
  throw new NoServoError(
    `none came with this package for ${process.platform} on ${process.arch}. Install ` +
      "servo-agent-sdk with its optional dependencies, or name a program with `servo`",
  );
}

export function isProgram(path: string): boolean {
  try {
    accessSync(path, constants.X_OK);
    return statSync(path).isFile();
  } catch {
    return false;
  }
}

/** A folder for the files of Servo. One that is temporary goes with its `servo`. */
export interface Home {
  path: string;
  isTemporary: boolean;
}

/** The folder at `kept`, which stays, or a new one that nobody else can read. */
export function makeHome(kept: string | undefined): Home {
  try {
    if (kept === undefined) return { path: mkdtempSync(join(tmpdir(), PREFIX)), isTemporary: true };
    const path = resolve(kept);
    mkdirSync(path, { recursive: true, mode: 0o700 });
    return { path, isTemporary: false };
  } catch (error) {
    throw new NoServoError(`the folder for its files cannot be made: ${messageOf(error)}`);
  }
}
