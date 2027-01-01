import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { existsSync, linkSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import type { Conversation } from "../src/model/conversation";
import { Desk } from "../src/model/desk";
import type { Host, Notice, Standing } from "../src/model/host";

export const SERVO = process.env.SERVO_BIN;

export interface Reply {
  text?: string;
  thought?: string;
  run?: string[];
  pause?: number;
  /** The input tokens it reports, which are 1,200 otherwise. */
  used?: number;
  /** The status of an answer that refuses, such as 401. */
  refuse?: number;
  /** Words of the first message of the session that it is for, such as an agent's task. */
  to?: string;
}

/** A host that runs `servo rpc` as a child, as the Tauri shell does. */
export class NodeHost implements Host {
  child: ChildProcess | null = null;
  /** Settles when the program that was started last has ended. */
  gone: Promise<void> = Promise.resolve();
  /** What the owner picks in the dialog of the system. */
  chosen: string | null = null;
  constructor(private readonly program: string, readonly env: NodeJS.ProcessEnv, readonly folder: string, private readonly args: string[] = []) {
    mkdirSync(folder, { recursive: true });
  }
  async start(heard: (lines: string[]) => void, over: (said: string) => void) {
    const child = spawn(this.program, ["rpc", ...this.args], { env: this.env, cwd: this.folder });
    this.child = child;
    let said = "";
    child.stderr.on("data", (it) => (said = (said + it).slice(-4096)));
    child.stdin.on("error", () => {});
    createInterface({ input: child.stdout, crlfDelay: Infinity }).on("line", (it) => heard([it]));
    this.gone = new Promise((done) => child.on("close", () => done()));
    void this.gone.then(() => over(said.trim()));
  }
  send(line: string) {
    this.child?.stdin?.write(`${line}\n`);
  }
  /** As in the app, it is over only once the process is. */
  async close() {
    const { child } = this;
    if (!child || child.exitCode !== null || child.signalCode !== null) return;
    const ended = new Promise((done) => child.once("exit", done));
    child.stdin?.end();
    await ended;
  }
  kill() {
    this.child?.kill();
  }
  async read(file: string) {
    try {
      return readFileSync(join(this.folder, `${file}.json`), "utf8");
    } catch {
      return null;
    }
  }
  async write(file: string, text: string) {
    writeFileSync(join(this.folder, `${file}.json`), text);
  }
  async chooseFolder() {
    return this.chosen;
  }
  async look() {
    return { glass: false, lights: "monotone" as const, theme: "system" as const };
  }
  async prefer() {}
  async fonts() {
    return { text: [], code: [] };
  }
  openSettings() {}
  settingsChanged() {}
  writeMessage() {}
  drawn() {}
  /** Each notice that is there now, and the text of each that ever was. */
  readonly notices = new Map<string, Notice>();
  readonly said: string[] = [];
  standing: Standing | null = "on";
  answers: (id: string, act: string | null, text?: string) => void = () => {};
  comes: (isFront: boolean) => void = () => {};
  shown = 0;
  async notifying() {
    return this.standing;
  }
  async allowNotices() {
    return (this.standing = "on" as const);
  }
  noticeSettings() {}
  notify(it: Notice) {
    this.notices.set(it.id, it);
    this.said.push(it.body);
  }
  withdraw(id: string) {
    this.notices.delete(id);
  }
  acted(heard: (id: string, act: string | null, text?: string) => void) {
    this.answers = (id, act, text) => {
      // The system takes it away once it was used.
      this.notices.delete(id);
      heard(id, act, text);
    };
  }
  fronts(heard: (isFront: boolean) => void) {
    this.comes = heard;
    heard(true);
  }
  show() {
    this.shown += 1;
  }
  /** As the app does: the new file waits beside an old one until it is whole. */
  async chooseSave() {
    const { chosen } = this;
    return chosen && existsSync(chosen) ? `${chosen}.new` : chosen;
  }
  async saved(out: string) {
    if (out !== `${this.chosen}.new`) return out;
    renameSync(out, this.chosen!);
    return this.chosen!;
  }
  async chooseFiles() {
    return [];
  }
  async copiedFiles() {
    return [];
  }
  drops() {
    return () => {};
  }
  openLink() {}
  reveal() {}
  edit() {}
  picks() {}
  fills() {}
  quit() {}
}

/** A home of its own with a scripted model, and the real `servo` that `SERVO_BIN` names. */
export class World {
  // Short, because a socket's path is.
  readonly home = realpathSync(mkdtempSync("/tmp/servo-app-"));
  readonly project = join(this.home, "work");
  readonly desks: { desk: Desk; host: NodeHost }[] = [];
  readonly config = join(this.home, ".servo/config.json");
  env: Record<string, string> = {};
  /** Where the model is, for a test that sets it up itself. */
  address = "";
  private model!: ChildProcess;

  static async with(replies: Reply[], mode: string, test: (world: World) => Promise<void>) {
    const world = new World();
    try {
      await world.begin(replies, mode);
      await test(world);
    } finally {
      await world.end();
    }
  }

  async begin(replies: Reply[], mode: string) {
    mkdirSync(this.project);
    mkdirSync(join(this.home, ".servo"));
    writeFileSync(
      join(this.home, ".servo/config.json"),
      JSON.stringify({ sandbox: { mode: "none" }, permissions: { mode } }),
    );
    this.sharesProgram();
    const script = join(this.home, "script.json");
    writeFileSync(script, JSON.stringify(replies));
    const program = new URL("model.py", import.meta.url).pathname;
    this.model = spawn("python3", [program, script], { stdio: ["pipe", "pipe", "ignore"] });
    const port = await new Promise<string>((done) =>
      this.model.stdout!.once("data", (it) => done(String(it).trim())),
    );
    this.env = {
      PATH: process.env.PATH ?? "/usr/bin:/bin", HOME: this.home, SERVO_MODEL: "mock/scenario",
      SERVO_BASE_URL: `http://127.0.0.1:${port}/v1`, SERVO_API_KEY_ENV: "MOCK_API_KEY",
      MOCK_API_KEY: "scenario-key", SERVO_MODELS_DEV_URL: "",
    };
  }

  /** Link the copy of `servo` that `program.ts` had made, where Servo looks for the one of this home. */
  private sharesProgram() {
    const made = process.env.SERVO_PROGRAMS;
    if (!made) return;
    for (const name of readdirSync(made)) {
      const folder = join(this.home, ".servo/programs", name);
      mkdirSync(folder, { recursive: true, mode: 0o700 });
      for (const file of readdirSync(join(made, name))) linkSync(join(made, name, file), join(folder, file));
    }
  }

  /** What the model was asked for its replies, oldest first. */
  requests(): string[] {
    return readFileSync(join(this.home, "asked.jsonl"), "utf8").trim().split("\n");
  }

  async opens(name = "app") {
    const host = new NodeHost(SERVO!, this.env, join(this.home, name));
    const desk = new Desk(host);
    this.desks.push({ desk, host });
    await desk.start();
    await until("the sessions are listed", () => desk.isListed);
    return { desk, host };
  }
  async desk(name = "app") {
    return (await this.opens(name)).desk;
  }

  async end() {
    for (const { desk, host } of this.desks) {
      await desk.stop(desk.working.map((it) => it.id));
      await desk.leave();
      // Until it is, it can still write to the home that is removed below.
      await host.gone;
      // A message that was not sent comes back to the field then, and is saved a moment later.
      await desk.leave();
    }
    if (this.env.HOME)
      execFileSync(SERVO!, ["session", "stop", "--all"], { env: this.env, stdio: "ignore" });
    this.model?.kill();
    // Programs that `servo` leaves behind, such as a session's host, make a lock file as they end, also
    // while the home is being removed. So it is removed until it is gone.
    await until("the home is removed", () => {
      try {
        rmSync(this.home, { recursive: true, force: true });
        return true;
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code === "ENOTEMPTY") return false;
        throw error;
      }
    });
  }
}

export async function until(what: string, it: () => boolean, limit = 10_000) {
  const giveUp = Date.now() + limit;
  while (!it()) {
    if (Date.now() > giveUp) throw new Error(`never: ${what}`);
    await new Promise((done) => setTimeout(done, 5));
  }
}

/** Each row as a line, for a test to compare. */
export const linesOf = (it: Conversation) =>
  it.transcript.rows.map((row) => {
    if (row.kind === "fold") return `fold: ${row.fold.line.replace(/[\d.]+m?s/, "…")}`;
    const { block } = row;
    switch (block.kind) {
      case "user": return `user: ${block.message}`;
      case "reply": return `reply: ${block.markdown}`;
      case "command": return `command: ${block.command} (${block.ran})`;
      case "turn_end": return `end: ${block.reason}`;
      default: return block.text;
    }
  });
