import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { createServer } from "node:net";

const BROWSER = process.env.WEBKIT_BROWSER ?? "/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/MiniBrowser";
export const KEYS = {
  Backspace: "\uE003", Tab: "\uE004", Enter: "\uE007", Shift: "\uE008", Control: "\uE009", Escape: "\uE00C",
  Left: "\uE012", Up: "\uE013", Right: "\uE014", Down: "\uE015", Home: "\uE011", End: "\uE010", Meta: "\uE03D",
} as const;
export type Key = keyof typeof KEYS;
export type Point = { x: number; y: number };

/**
 * Moves the screen's own pointer onto the toolbar of the browser, which is over the page in a window of any size. It starts in
 * the middle of the screen. From there the page heard of it now and then, as a jump, also while a test dragged something. It
 * can't be beside the window: that has the keyboard, and is in front for the page, only while the pointer is over it.
 */
const ASIDE = `
import ctypes
x = ctypes.CDLL("libX11.so.6")
x.XOpenDisplay.restype = ctypes.c_void_p
screen = ctypes.c_void_p(x.XOpenDisplay(None))
x.XDefaultRootWindow.restype = ctypes.c_ulong
x.XWarpPointer(screen, ctypes.c_ulong(0), ctypes.c_ulong(x.XDefaultRootWindow(screen)), 0, 0, 0, 0, 350, 2)
x.XCloseDisplay(screen)
`;

const freePort = () =>
  new Promise<number>((done) => {
    const it = createServer().listen(0, "127.0.0.1", () => {
      const { port } = it.address() as { port: number };
      it.close(() => done(port));
    });
  });

/** A screen that nobody sees, and the program that drives WebKit on it. */
export class Driver {
  private constructor(private readonly screen: ChildProcess, private readonly program: ChildProcess, private readonly address: string) {}

  static async start(): Promise<Driver> {
    // It picks a number that is free, and says so once it can be used.
    const screen = spawn("Xvfb", ["-displayfd", "3", "-screen", "0", "1600x1100x24", "-nolisten", "tcp", "-noreset"], { stdio: ["ignore", "ignore", "ignore", "pipe"] });
    const display = await new Promise<string>((done, fail) => {
      screen.once("error", () => fail(new Error("Xvfb is missing. Install `xvfb` and `webkitgtk-webdriver`.")));
      screen.stdio[3]!.once("data", (it) => done(String(it).trim()));
    });
    execFileSync("python3", ["-c", ASIDE], { env: { ...process.env, DISPLAY: `:${display}` } });
    const port = await freePort();
    // What it opens is this computer alone, so it takes no proxy.
    const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/_proxy$/i.test(name)));
    // Without a graphics card, drawing in layers takes most of the time and shows the same.
    const program = spawn("WebKitWebDriver", [`--port=${port}`], {
      env: { ...env, DISPLAY: `:${display}`, GDK_BACKEND: "x11", WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS: "1", WEBKIT_DISABLE_COMPOSITING_MODE: "1", NO_AT_BRIDGE: "1" },
      stdio: "ignore",
    });
    const it = new Driver(screen, program, `http://127.0.0.1:${port}`);
    let problem: Error | null = null;
    program.once("error", () => (problem = new Error("WebKitWebDriver is missing. Install `webkitgtk-webdriver`, or `webkit2gtk-driver` before Ubuntu 26.04.")));
    for (let n = 0; ; n += 1) {
      if (problem) throw problem;
      if (await it.ask("GET", "/status").then(() => true, () => false)) return it;
      if (n > 200) throw new Error("WebKitWebDriver does not answer");
      await new Promise((done) => setTimeout(done, 25));
    }
  }
  stop() {
    this.program.kill();
    this.screen.kill();
  }

  async ask<Answer>(method: string, path: string, body?: object): Promise<Answer> {
    const answer = await fetch(this.address + path, { method, ...(body ? { body: JSON.stringify(body) } : {}) });
    const { value } = (await answer.json()) as { value: Answer & { error?: string; message?: string } };
    if (value && value.error) throw new Error(`${path.split("/").slice(3).join("/")}: ${value.error}. ${value.message}`);
    return value;
  }

  async browser(): Promise<Browser> {
    const options = { binary: BROWSER, args: ["--automation"] };
    const { sessionId } = await this.ask<{ sessionId: string }>("POST", "/session", { capabilities: { alwaysMatch: { "webkitgtk:browserOptions": options } } });
    return new Browser(this, `/session/${sessionId}`);
  }
}

/** One window of WebKit. Its pointer and its keys are real ones, which the page cannot tell from an owner's. */
export class Browser {
  constructor(private readonly driver: Driver, private readonly at: string) {}
  private ask<Answer>(method: string, path: string, body?: object) {
    return this.driver.ask<Answer>(method, this.at + path, body);
  }
  close() {
    return this.ask("DELETE", "");
  }
  go(url: string) {
    return this.ask("POST", "/url", { url });
  }
  size(width: number, height: number) {
    return this.ask("POST", "/window/rect", { width, height });
  }
  async picture(): Promise<Buffer> {
    return Buffer.from(await this.ask<string>("GET", "/screenshot"), "base64");
  }
  /** Run `it` in the page. It can use nothing from outside of it but `args`. */
  run<Args extends unknown[], Answer>(it: (...args: Args) => Answer, ...args: Args): Promise<Awaited<Answer>> {
    return this.ask("POST", "/execute/sync", { script: `return (${it})(...arguments)`, args });
  }

  /** Type `text`, one key after the other. */
  type(text: string) {
    return this.keys([...text].flatMap((value) => [{ type: "keyDown", value }, { type: "keyUp", value }]));
  }
  /** Press the last of `keys` while the others are held, such as `"Control", "a"`. */
  press(...keys: (Key | (string & {}))[]) {
    const all = keys.map((it) => KEYS[it as Key] ?? it);
    return this.keys([...all.map((value) => ({ type: "keyDown", value })), ...all.reverse().map((value) => ({ type: "keyUp", value }))]);
  }
  private keys(actions: object[]) {
    return this.ask<void>("POST", "/actions", { actions: [{ type: "key", id: "keys", actions }] });
  }

  move(to: Point, duration = 0) {
    return this.pointer([this.to(to, duration)]);
  }
  /** `button` is 2 for the right one. */
  click(at: Point, count = 1, button = 0) {
    return this.pointer([this.to(at), ...Array.from({ length: count }, () => [{ type: "pointerDown", button }, { type: "pointerUp", button }]).flat()]);
  }
  /** Hold the button at the first of `points`, and go over the others. */
  drag(...points: Point[]) {
    const [from, ...others] = points;
    return this.pointer([this.to(from!), { type: "pointerDown", button: 0 }, ...others.map((it) => this.to(it, 60)), { type: "pointerUp", button: 0 }]);
  }
  private to = ({ x, y }: Point, duration = 0) => ({ type: "pointerMove", x: Math.round(x), y: Math.round(y), duration, origin: "viewport" });
  private pointer(actions: object[]) {
    return this.ask<void>("POST", "/actions", { actions: [{ type: "pointer", id: "mouse", parameters: { pointerType: "mouse" }, actions }] });
  }
  /** Turn the wheel over `at`, down for a positive number of points. */
  wheel(at: Point, by: number) {
    return this.ask<void>("POST", "/actions", { actions: [{ type: "wheel", id: "wheel", actions: [{ type: "scroll", x: Math.round(at.x), y: Math.round(at.y), deltaX: 0, deltaY: by, duration: 0, origin: "viewport" }] }] });
  }
}
