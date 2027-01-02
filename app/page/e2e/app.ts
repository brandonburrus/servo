import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { afterAll, expect } from "vitest";
import { Desk } from "../src/model/desk";
import { NodeHost, type Reply, SERVO, World, until } from "../test/world";
import { Shell } from "./shell";
import { type Browser, Driver, type Point } from "./webkit";

/** Where a failed test leaves a picture of the window. */
const PICTURES = new URL("failed/", import.meta.url).pathname;

export interface Box extends Point {
  left: number; top: number; right: number; bottom: number; width: number; height: number;
}

let driver: Promise<Driver> | null = null;
afterAll(async () => (await driver)?.stop());

export interface Setup {
  /** What the model answers, one after the other. */
  replies?: Reply[];
  /** The permission mode of Servo's config. In `all` nothing is asked. */
  mode?: string;
  /** What else Servo's config says. */
  config?: object;
  /** Files of the project, by their paths. */
  files?: Record<string, string | Uint8Array>;
  /** The folder of a plugin that its sessions have, in the project. */
  plugin?: string;
  /** Without it, the app opens as for somebody who never used it. */
  hasProject?: boolean;
  /** The system whose keys the page has, when a test is about those that WebKit has here. */
  platform?: string;
  /** The buttons that the page draws for the window, which makes the app the one of Linux. */
  buttons?: { left: string[]; right: string[] };
  size?: [width: number, height: number];
}

/** Open the app with a real `servo rpc` and a scripted model, and end all of it after `test`. */
export async function inApp(setup: Setup, test: (app: App) => Promise<void>) {
  if (!SERVO) throw new Error("SERVO_BIN must name a `servo`");
  const world = new World();
  let app: App | null = null;
  try {
    await world.begin(setup.replies ?? [], setup.mode ?? "all");
    if (setup.config) writeFileSync(world.config, JSON.stringify({ ...JSON.parse(readFileSync(world.config, "utf8")), ...setup.config }));
    for (const [path, text] of Object.entries(setup.files ?? {})) {
      const file = join(world.project, path);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, text);
    }
    app = await App.open(world, setup);
    await test(app);
    expect(await app.page.run(() => (window as never as { problems: string[] }).problems), "what went wrong in the page").toEqual([]);
  } catch (error) {
    await app?.keepPicture();
    throw error;
  } finally {
    await app?.close();
    await world.end();
  }
}

/** The same with the keys that WebKit has here, such as `Ctrl+A`, for a test that types. */
export const inAppWithKeys: typeof inApp = (setup, test) => inApp({ platform: "Linux x86_64", ...setup }, test);

/** The app in a window, for a test to use as an owner does: it looks for what is there, clicks on it, and types. */
export class App {
  private constructor(readonly world: World, readonly shell: Shell, readonly page: Browser, private readonly host: NodeHost, private readonly url: string) {}

  static async open(world: World, { hasProject = true, size = [1280, 860], plugin, buttons, platform }: Setup): Promise<App> {
    const host = new NodeHost(SERVO!, world.env, join(world.home, "app"), plugin ? ["--plugin", join(world.project, plugin)] : []);
    if (hasProject) await addProject(world, host);
    const shell = new Shell(host);
    if (platform) shell.platform = platform;
    if (buttons) Object.assign(shell, { platform: "Linux x86_64", buttons });
    const url = await shell.open();
    const page = await (await (driver ??= Driver.start())).browser();
    const app = new App(world, shell, page, host, url);
    await page.size(...size);
    await page.go(url);
    if (hasProject) await app.box(FIELD);
    return app;
  }
  /** Whether this window started a Servo. */
  get hasServo() {
    return this.host.child !== null;
  }
  /** Open the settings in a window of their own, beside this one. Without `isOpen` it is ready, and nobody sees it yet. */
  async settings({ isOpen = true } = {}): Promise<App> {
    const host = new NodeHost(SERVO!, this.world.env, join(this.world.home, "app"));
    const shell = new Shell(host);
    shell.look = this.shell.look;
    if (!isOpen) shell.settings = null;
    this.shell.windows.push(shell);
    shell.windows = this.shell.windows;
    const url = await shell.open();
    // A driver has one window.
    const driver = await Driver.start();
    const it = new App(this.world, shell, await driver.browser(), host, url);
    this.others.push(it);
    this.beside.push(async () => {
      await it.close();
      driver.stop();
    });
    await it.page.go(`${url}?settings=`);
    await it.box('[aria-label="Settings pages"]');
    return it;
  }
  /** Open the panel over other apps, with the quick window or the menu of the item in the menu bar. */
  async panel(shows: "quick" | "menu"): Promise<App> {
    const host = new NodeHost(SERVO!, this.world.env, join(this.world.home, "panel"));
    const shell = new Shell(host);
    shell.look = this.shell.look;
    this.shell.windows.push(shell);
    shell.windows = this.shell.windows;
    const url = await shell.open();
    const driver = await Driver.start();
    const it = new App(this.world, shell, await driver.browser(), host, url);
    this.beside.push(async () => {
      await it.close();
      driver.stop();
    });
    await it.page.size(800, 560);
    await it.page.go(`${url}?quick`);
    await until("the panel can open", () => shell.asked.includes("quick_hide"));
    shell.emit("opens", shows);
    await it.box(shows === "quick" ? ".quick" : ".bmenu");
    return it;
  }
  private readonly others: App[] = [];
  private readonly beside: (() => Promise<void>)[] = [];
  async close() {
    for (const end of this.beside) await end();
    await this.page.close().catch(() => {});
    await this.host.close();
    await this.host.gone;
    this.shell.close();
  }
  /** Quit the app and open it again. `early` runs before the app shows anything. */
  async again(early?: () => Promise<void>) {
    // The app is quit first, as an owner does it: it writes what it keeps a moment after it changes, and all of it then.
    const asked = this.shell.asked.length;
    const hasQuit = () => this.shell.asked.slice(asked).includes("quit");
    this.shell.menu("quit");
    // With a session at work, the app asks first.
    await expect.poll(async () => hasQuit() || await this.isThere("dialog.quit")).toBe(true);
    if (!hasQuit()) {
      await this.click("dialog.quit button", "Leave");
      await expect.poll(hasQuit).toBe(true);
    }
    await this.page.go("about:blank");
    await this.host.close();
    await this.host.gone;
    await this.page.go(this.url);
    await early?.();
    await this.box(FIELD);
  }
  /** Show the window for the settings, which is the same page, in place of the main one. */
  async openSettings() {
    await this.page.go("about:blank");
    await this.host.close();
    await this.host.gone;
    await this.page.go(`${this.url}?settings=`);
    await this.box('[aria-label="Settings pages"]');
  }
  /**
   * Wait until Servo has kept the files as the first turn found them, which it does beside the reply. What is written
   * after this is a change of the session. The panel shows the files then, since it reads the changes for each look.
   */
  async turnIsKept() {
    this.shell.menu("changes");
    await this.until("nothing is different yet", () => document.body.innerText.includes("No file is different."));
    this.shell.menu("files");
    await this.box(".nd");
  }
  /** What the app keeps in the file called `name`. */
  async kept(name: string): Promise<string> {
    return (await this.host.read(name)) ?? "";
  }
  async keepPicture(of = "") {
    const name = (expect.getState().currentTestName ?? "test").replace(/\W+/g, "-") + of;
    mkdirSync(PICTURES, { recursive: true });
    await this.page.picture().then((it) => writeFileSync(join(PICTURES, `${name}.png`), it), () => {});
    for (const it of this.others) await it.keepPicture("-settings");
  }

  /** Ask the page until `it` gives something else than `null` or `false`. */
  async until<Args extends unknown[], Answer>(what: string, it: (...args: Args) => Answer, ...args: Args): Promise<Exclude<Awaited<Answer>, null | false>> {
    const giveUp = Date.now() + 10_000;
    for (;;) {
      const got = await this.page.run(it, ...args);
      if (got !== null && got !== false) return got as Exclude<Awaited<Answer>, null | false>;
      if (Date.now() > giveUp) throw new Error(`never: ${what}`);
      await wait(20);
    }
  }
  /** Where the first thing in view is that `css` names and whose text or label is, or starts with, `text`. */
  box(css: string, text?: string): Promise<Box> {
    return this.until(`${css} ${text ?? ""} is there`, look, css, text ?? null, false);
  }
  async isThere(css: string, text?: string): Promise<boolean> {
    return (await this.page.run(look, css, text ?? null, false)) !== null;
  }
  gone(css: string, text?: string) {
    return this.until(`${css} ${text ?? ""} is gone`, (css, text) => {
      const all = [...document.querySelectorAll<HTMLElement>(css)];
      return !all.some((it) => it.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && !it.closest("[inert]") && (text === null || it.innerText.includes(text)));
    }, css, text ?? null);
  }
  /**
   * Click in the middle of it, once it stands still and the click would reach it. Something that lies over it,
   * or a button that is off, fails the test, as it would fail the owner.
   */
  async click(css: string, text?: string, count = 1) {
    const at = await this.until(`a click reaches ${css} ${text ?? ""}`, look, css, text ?? null, true);
    await this.page.click(at, count);
    return at;
  }
  async hover(css: string, text?: string) {
    const at = await this.box(css, text);
    await this.page.move(at);
    return at;
  }
  /** The text of all that is in the conversation. */
  talk(): Promise<string> {
    return this.page.run(() => document.querySelector<HTMLElement>('[role="log"]')?.innerText ?? "");
  }
  says(text: string) {
    return this.until(`the conversation says ${text}`, (text) => !!document.querySelector<HTMLElement>('[role="log"]')?.innerText.includes(text), text);
  }
  /** Type a message and send it with Return. */
  async send(text: string) {
    await this.click(FIELD);
    await this.page.type(text);
    await this.page.press("Enter");
  }
  /** What the message field holds, as the owner sees it. */
  async field(): Promise<{ text: string; height: number; hint: string; hasFocus: boolean }> {
    await this.frames(2);
    return this.page.run((css) => {
      const it = document.querySelector<HTMLElement>(css)!;
      const { content } = getComputedStyle(it, "::before");
      return { text: it.innerText.replace(/\n$/, ""), height: it.offsetHeight, hint: content === "none" ? "" : content, hasFocus: document.activeElement === it };
    }, FIELD);
  }
  /** Wait until `count` frames were drawn. */
  async frames(count: number) {
    const from = await this.page.run(() => {
      const own = window as never as { drawn?: number };
      if (own.drawn === undefined) {
        own.drawn = 0;
        const next = () => {
          own.drawn! += 1;
          requestAnimationFrame(next);
        };
        requestAnimationFrame(next);
      }
      return own.drawn;
    });
    await this.until("frames are drawn", (to) => (window as never as { drawn: number }).drawn >= to, from + count);
  }
}

/** Add the project as the app does, so that it is there when the window opens. */
async function addProject(world: World, host: NodeHost) {
  const desk = new Desk(host);
  await desk.start();
  await desk.add(world.project);
  await desk.leave();
  await host.gone;
}

export const FIELD = ".mdin";
export const wait = (time: number) => new Promise((done) => setTimeout(done, time));

/** Runs in the page. `isFree` also wants it to stand still, to be on, and to be what a click there reaches. */
export function look(css: string, text: string | null, isFree: boolean): Box | null {
  const own = window as never as { before?: { it: Element; at: string } };
  for (const it of document.querySelectorAll<HTMLElement>(css)) {
    if (!it.checkVisibility({ opacityProperty: true, visibilityProperty: true }) || it.closest("[inert]")) continue;
    const words = [it.getAttribute("aria-label"), it.innerText?.trim()];
    if (text !== null && !words.some((one) => one?.startsWith(text))) continue;
    const { left, top, right, bottom, width, height } = it.getBoundingClientRect();
    if (!width || !height) continue;
    const box = { left, top, right, bottom, width, height, x: left + width / 2, y: top + height / 2 };
    if (!isFree) return box;
    const at = `${left} ${top} ${width} ${height}`;
    // Something that slides can stand in one place for two looks, when no picture was drawn between them.
    const slides = document.getAnimations().some((one) => {
      const effect = one.effect as KeyframeEffect | null;
      return one.playState === "running" && effect?.getTiming().iterations !== Infinity && effect?.target?.contains(it);
    });
    const isStill = !slides && own.before?.it === it && own.before.at === at;
    own.before = { it, at };
    const hit = document.elementFromPoint(box.x, box.y);
    if (!isStill || !hit || !(it.contains(hit) || hit.contains(it) && hit.closest("button") === it.closest("button")) || it.matches(":disabled,[aria-disabled=true]")) return null;
    return box;
  }
  return null;
}
