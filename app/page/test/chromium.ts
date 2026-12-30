import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Readable, Writable } from "node:stream";
import type { Wire } from "../src/model/browser/cdp";

export const CHROMIUM = [
  process.env.CHROMIUM, "/opt/pw-browsers/chromium", "/usr/bin/google-chrome", "/usr/bin/chromium",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
].find((it) => it && existsSync(it));

/** An ordinary Chromium without a window, which is asked for tabs over a pipe. */
export class Chromium {
  private readonly folder = mkdtempSync(join(tmpdir(), "servo-chromium-"));
  private readonly child;
  private readonly heard = new Map<string, Set<(message: string) => void>>();
  private readonly within = new Map<string, string>();
  private readonly waiting = new Map<number, (it: { result: Record<string, string> }) => void>();
  private last = 1_000_000_000;

  constructor(program: string) {
    const args = [
      "--headless=new", "--remote-debugging-pipe", `--user-data-dir=${this.folder}`, "--no-first-run", "--window-size=1000,700",
      // No test needs its own services or the keychain, and both can hold up its start.
      "--disable-background-networking", "--disable-component-update", "--disable-sync", "--password-store=basic", "--use-mock-keychain", "about:blank",
    ];
    // A container has no user namespace for Chromium's own sandbox. These pages are the test's.
    if (process.platform === "linux") args.unshift("--no-sandbox");
    this.child = spawn(program, args, { stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"], detached: true });
    let rest = "";
    (this.child.stdio[4] as Readable).setEncoding("utf8").on("data", (it: string) => {
      const all = (rest + it).split("\0");
      rest = all.pop()!;
      for (const message of all) this.hears(message);
    });
  }

  private hears(message: string) {
    const { id, sessionId, ...it } = JSON.parse(message);
    if (!sessionId) return this.waiting.get(id)?.(it);
    // A frame with a process of its own is attached through its tab, which hears what is said there.
    const tab = this.within.get(sessionId) ?? sessionId;
    if (it.method === "Target.attachedToTarget") this.within.set(it.params.sessionId, tab);
    const from = tab === sessionId ? {} : { sessionId };
    for (const listener of this.heard.get(tab) ?? []) listener(JSON.stringify({ id, ...from, ...it }));
  }

  private write(it: object) {
    (this.child.stdio[3] as Writable).write(`${JSON.stringify(it)}\0`);
  }

  private ask(method: string, params: object): Promise<Record<string, string>> {
    const id = ++this.last;
    return new Promise((done) => {
      this.waiting.set(id, ({ result }) => done(result));
      this.write({ id, method, params });
    });
  }

  /** It has started and answers, which can take long when it was not read from the disk yet. */
  async starts() {
    await this.ask("Browser.getVersion", {});
  }

  async tab(): Promise<Wire> {
    const { targetId } = await this.ask("Target.createTarget", { url: "about:blank" });
    const { sessionId } = await this.ask("Target.attachToTarget", { targetId, flatten: true });
    const all = new Set<(message: string) => void>();
    this.heard.set(sessionId!, all);
    return {
      send: (message) => this.write({ sessionId, ...JSON.parse(message) }),
      hear: (listener) => {
        all.add(listener);
        return () => all.delete(listener);
      },
    };
  }

  async end() {
    const gone = new Promise((done) => this.child.on("close", done));
    // Its processes write to the folder for a moment longer than the first one lives.
    process.kill(-this.child.pid!, "SIGKILL");
    await gone;
    rmSync(this.folder, { recursive: true, force: true, maxRetries: 5 });
  }
}
