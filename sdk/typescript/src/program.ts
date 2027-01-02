// The `servo rpc` that the sessions of an agent run in, and what is said to it.

import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { once } from "node:events";
import { rm } from "node:fs/promises";

import { NoServoError, RefusedError, SessionGoneError, WrongServoError } from "./errors.ts";
import { messageOf } from "./schema.ts";
import { type Home, isProgram } from "./servo.ts";
import { VERSION } from "./version.ts";

/** What of `servo rpc` this speaks. */
const PROTOCOL = 1;

/**
 * The variables that `servo` gets of this program's. The rest can hold keys, and no command of the
 * model's needs them.
 */
const PASSED = [
  "PATH",
  "LANG",
  "LC_ALL",
  "LC_CTYPE",
  "TZ",
  "TMPDIR",
  "USER",
  "LOGNAME",
  "SHELL",
  "HTTP_PROXY",
  "HTTPS_PROXY",
  "NO_PROXY",
  "http_proxy",
  "https_proxy",
  "no_proxy",
  "SSL_CERT_FILE",
  "SSL_CERT_DIR",
  "SERVO_MODELS_DEV_URL",
];

/**
 * Runs `servo`, and removes its temporary home once it has ended, however this program went. A
 * session that is ending can still write there, and would make the folder anew, so somebody looks
 * after it for a while.
 */
const WITH_TEMPORARY_HOME = `
"$1" rpc
code=$?
{
  tries=0
  while [ "$tries" -lt 60 ]; do
    [ ! -e "$2" ] || rm -rf -- "$2"
    sleep 0.1
    tries=$((tries + 1))
  done
} </dev/null >/dev/null 2>&1 &
exit "$code"
`;

/** How many bytes of a message go on one line. */
const PIECE_SIZE = 256 * 1024;
/** The most of a message that `servo` may still be sending. */
const MESSAGE_MOST = 64 * 1024 * 1024;
/** How long `servo` may take to say that it is there. */
const TO_START_MS = 30_000;
/** How long `servo` may take to end its sessions once this program lets it go. */
const TO_END_MS = 2_000;
/** How much of what `servo` says went wrong is kept. */
const LAST_WORDS = 4 * 1024;

/** Who hears what a session says. */
export interface Listener {
  /** It asks something, with the `id` of a call, or tells it. */
  hears(method: string, params: any, id: unknown): void;
  /** Nothing more comes. */
  ends(why: string | undefined): void;
}

interface Waiting {
  resolve(result: any): void;
  reject(error: Error): void;
}

interface Message {
  id?: unknown;
  method?: string;
  params?: any;
  result?: unknown;
  error?: { message: string; data?: { code?: string; hint?: string | null } | null };
}

/** A connection to `servo rpc`. */
export class Program {
  readonly home: Home;
  #process: ChildProcessWithoutNullStreams;
  #waiting = new Map<number, Waiting>();
  #sessions = new Map<string, Listener>();
  #last = 0;
  #lastPiece = 0;
  /** What came of a line that has no end yet. */
  #line: Buffer[] = [];
  #pieces = new Map<number, string>();
  #held = 0;
  #lastWords = "";
  #over: string | undefined;
  /** How much goes on that this program has to stay for. */
  #holds = 0;

  private constructor(process: ChildProcessWithoutNullStreams, home: Home) {
    this.#process = process;
    this.home = home;
    process.stdout.on("data", (data: Buffer) => this.#read(data));
    process.stdout.on("end", () => {
      // What it said last can come a moment later.
      const ended = () => this.#ends("servo has ended");
      const late = setTimeout(ended, 200);
      process.once("close", () => {
        clearTimeout(late);
        ended();
      });
    });
    process.stderr.setEncoding("utf8").on("data", (words: string) => {
      this.#lastWords = (this.#lastWords + words).slice(-LAST_WORDS);
    });
    process.on("error", (error) => this.#ends(error.message));
    // One that reads no more is over, which its output says.
    process.stdin.on("error", () => {});
    this.#refer(false);
  }

  /** Start `servo rpc` from `servo`, with its files in `home`. */
  static async start(servo: string, home: Home, userHome: string | undefined): Promise<Program> {
    const env: Record<string, string> = {};
    for (const name of PASSED) {
      const value = process.env[name];
      if (value !== undefined) env[name] = value;
    }
    env["HOME"] = userHome ?? home.path;
    env["SERVO_HOME"] = home.path;
    const [command, args] = home.isTemporary
      ? ["/bin/sh", ["-c", WITH_TEMPORARY_HOME, "servo", servo, home.path]]
      : [servo, ["rpc"]];
    let program: Program | undefined;
    try {
      if (!isProgram(servo)) throw new NoServoError(`${servo} is no program`);
      // What a terminal tells a whole group, such as with Ctrl-C, is for this program to act on.
      const child = spawn(command as string, args as string[], { env, detached: true, stdio: "pipe" });
      if (child.pid === undefined) {
        // Too many files or processes, for one. It has no pipes then.
        const [error] = await once(child, "error");
        throw new NoServoError(messageOf(error));
      }
      program = new Program(child, home);
      await program.#greet();
      return program;
    } catch (error) {
      if (program) await program.end();
      else if (home.isTemporary) await rm(home.path, { recursive: true, force: true });
      if (error instanceof SessionGoneError) {
        throw new NoServoError(error.message.replace(/^the session is over: /, ""));
      }
      throw error;
    }
  }

  /** Say hello, and hold the other side to this package's version. */
  async #greet(): Promise<void> {
    const hello = { protocol: PROTOCOL, client: { name: "servo-agent-sdk", version: VERSION } };
    let late: NodeJS.Timeout | undefined;
    const silence = new Promise<never>((_, reject) => {
      late = setTimeout(() => reject(new NoServoError("it does not answer")), TO_START_MS);
    });
    try {
      const { version } = await Promise.race([this.call("hello", hello), silence]);
      const wanted = minorOf(VERSION);
      if (minorOf(version) !== wanted) throw new WrongServoError(version, wanted);
    } finally {
      clearTimeout(late);
    }
  }

  get isOver(): boolean {
    return this.#over !== undefined;
  }

  get whyOver(): string {
    const words = this.#lastWords.trim();
    const why = this.#over ?? "servo has ended";
    return words ? `${why}: ${words}` : why;
  }

  call(method: string, params: unknown = {}): Promise<any> {
    if (this.isOver) return Promise.reject(new SessionGoneError(this.whyOver));
    const id = ++this.#last;
    const release = this.hold();
    const answer = new Promise((resolve, reject) => this.#waiting.set(id, { resolve, reject }));
    this.#say({ id, method, params });
    return answer.finally(release);
  }

  /** Call the session that is open as `handle`. */
  callIn(handle: string, method: string, params: unknown = {}): Promise<any> {
    return this.call(`session.${method}`, { handle, params });
  }

  /** Answer the call `id` of the other side. */
  answer(id: unknown, result: unknown): void {
    this.#say({ id, result });
  }

  /** Say that the call `id` of the other side has no answer. */
  refuse(id: unknown, message: string, code = -32000): void {
    this.#say({ id, error: { code, message } });
  }

  /** Hear what the session that is open as `handle` says, from here on. */
  listen(handle: string, listener: Listener): void {
    if (this.isOver) listener.ends(undefined);
    else this.#sessions.set(handle, listener);
  }

  forget(handle: string): void {
    this.#sessions.delete(handle);
  }

  /** Keep this program from ending by itself until what this returns is called. */
  hold(): () => void {
    if (this.#holds++ === 0) this.#refer(true);
    let isHeld = true;
    return () => {
      if (isHeld && --this.#holds === 0) this.#refer(false);
      isHeld = false;
    };
  }

  /** Let go of `servo`, which ends its sessions, and wait until it is gone. */
  async end(): Promise<void> {
    const { exitCode, signalCode, pid } = this.#process;
    if (pid === undefined) return;
    if (exitCode === null && signalCode === null) {
      this.#refer(true);
      const gone = once(this.#process, "exit");
      this.#process.stdin.end();
      const late = setTimeout(() => {
        try {
          // All that it started together, with the shell around it.
          process.kill(-pid, "SIGKILL");
        } catch {
          // It went just now.
        }
      }, TO_END_MS);
      await gone.catch(() => {});
      clearTimeout(late);
    }
    this.#ends("servo has ended");
    if (this.home.isTemporary) {
      await rm(this.home.path, { recursive: true, force: true, maxRetries: 10 }).catch(() => {});
    }
  }

  #refer(isNeeded: boolean): void {
    const { stdin, stdout, stderr } = this.#process;
    for (const one of [this.#process, stdin, stdout, stderr] as unknown as NodeJS.Timeout[]) {
      if (isNeeded) one.ref?.();
      else one.unref?.();
    }
  }

  /** Send `message`, in pieces when it is too long for a line. */
  #say(message: object): void {
    if (this.isOver || !this.#process.stdin.writable) return;
    const json = JSON.stringify({ jsonrpc: "2.0", ...message });
    const bytes = Buffer.from(json);
    if (bytes.length <= PIECE_SIZE) {
      this.#process.stdin.write(`${json}\n`);
      return;
    }
    const id = ++this.#lastPiece;
    for (let sent = 0; sent < bytes.length; ) {
      let end = Math.min(sent + PIECE_SIZE, bytes.length);
      // Not within a character.
      while (end < bytes.length && (bytes[end]! & 0xc0) === 0x80) end--;
      const params = { id, data: bytes.toString("utf8", sent, end), last: end === bytes.length };
      this.#process.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", method: "piece", params })}\n`);
      sent = end;
    }
  }

  #read(data: Buffer): void {
    let from = 0;
    // By its bytes: other characters end a line of text in JavaScript too.
    for (let end = data.indexOf(10); end >= 0; end = data.indexOf(10, from)) {
      this.#line.push(data.subarray(from, end));
      const line = Buffer.concat(this.#line).toString("utf8");
      this.#line = [];
      from = end + 1;
      try {
        if (line.trim() && !this.isOver) this.#take(JSON.parse(line));
      } catch (error) {
        this.#breaks(`servo said what cannot be read: ${messageOf(error)}`);
      }
    }
    if (from < data.length) this.#line.push(data.subarray(from));
  }

  #take(said: Message): void {
    const { method, id, params } = said;
    if (method === "piece") return this.#join(params);
    if (method === undefined) {
      const waits = this.#waiting.get(id as number);
      this.#waiting.delete(id as number);
      if (said.error) {
        const { message, data } = said.error;
        waits?.reject(new RefusedError(data?.code ?? "other", message, data?.hint ?? ""));
      } else waits?.resolve(said.result);
      return;
    }
    if (method === "sessions.ended") {
      const session = this.#sessions.get(params.handle);
      this.#sessions.delete(params.handle);
      session?.ends(params.problem?.message);
      return;
    }
    const session = method.startsWith("session.") && this.#sessions.get(params?.handle);
    if (session) session.hears(method.slice("session.".length), params.params, id);
    // A question that this side has no answer to must not be waited for.
    else if (id !== undefined) this.refuse(id, `no ${method} here`, -32601);
  }

  #join({ id, data, last }: { id: number; data: string; last?: boolean }): void {
    this.#held += data.length;
    if (this.#held > MESSAGE_MOST) return this.#breaks("a message of servo is over the limit");
    const message = (this.#pieces.get(id) ?? "") + data;
    if (!last) {
      this.#pieces.set(id, message);
      return;
    }
    this.#pieces.delete(id);
    this.#held -= message.length;
    this.#take(JSON.parse(message));
  }

  /** It cannot be understood any more. */
  #breaks(why: string): void {
    this.#ends(why);
    this.#process.stdin.end();
  }

  #ends(why: string): void {
    if (this.isOver) return;
    this.#over = why;
    const [waiting, sessions] = [[...this.#waiting.values()], [...this.#sessions.values()]];
    this.#waiting.clear();
    this.#sessions.clear();
    for (const { reject } of waiting) reject(new SessionGoneError(this.whyOver));
    for (const session of sessions) session.ends(this.whyOver);
  }
}

/** The version up to its last number, which has to be the same on both sides until 1.0. */
function minorOf(version: string): string {
  return version.split(".").slice(0, 2).join(".");
}
