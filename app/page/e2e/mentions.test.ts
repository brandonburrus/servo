import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { type App, FIELD, inApp, inAppWithKeys, wait } from "./app";
import { SERVO } from "../test/world";

/** Files that a message names: how they look, and that they open in `Files`. */
const CODE = Array.from({ length: 80 }, (_, n) => `const value${n + 1} = ${n + 1};`).join("\n") + "\n";
const FILES = { "src/limit.ts": CODE, "src/deep/inner.ts": "one\n", "notes.md": "# Hello\n" };
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64");
const IN = `${FIELD} .fm`;

/** The mentions that `css` names, by the words of them that are seen. */
const seen = (app: App, css: string) =>
  app.page.run((css) => [...document.querySelectorAll<HTMLElement>(css)].map((it) => {
    const clone = it.cloneNode(true) as HTMLElement;
    for (const one of clone.querySelectorAll(".hid")) one.remove();
    return clone.textContent;
  }), css);
const isSeen = (app: App, css: string, names: string[]) => expect.poll(() => seen(app, css), { timeout: 5000 }).toEqual(names);
/** A picture in the project, and one elsewhere. */
function pictures({ world }: App) {
  mkdirSync(join(world.project, "docs"), { recursive: true });
  writeFileSync(join(world.project, "docs/shot.png"), PNG);
  const other = join(world.home, "other.png");
  writeFileSync(other, PNG);
  return other;
}
const drops = (app: App, ...paths: string[]) => app.shell.emit("tauri://drag-drop", { paths });
const tabs = (app: App) => app.page.run(() => [...document.querySelectorAll<HTMLElement>('[aria-label="Open files"] .tbn')].map((it) => it.innerText.trim()));

test("a file turns into its icon and name once the text goes on, with its lines on hover", () =>
  inApp({ files: FILES }, async (app) => {
    const { page } = app;
    const { height } = await app.field();
    await page.type("See @src/limit.ts:22-26");
    await wait(600);
    expect(await seen(app, IN), "while it is typed").toEqual([]);
    await page.type(" now");
    await isSeen(app, IN, ["limit.ts:22-26"]);
    expect(await app.field()).toMatchObject({ text: "See @src/limit.ts:22-26 now", height, hasFocus: true });
    const styleOf = () => page.run((css) => {
      const it = document.querySelector(css)!;
      return { line: getComputedStyle(it).textDecorationLine, icon: getComputedStyle(it, "::before").backgroundImage };
    }, IN);
    const { line, icon } = await styleOf();
    expect(line).toBe("none");
    expect(icon).toMatch(/^url\(/);
    await app.hover(IN);
    expect((await app.box(".lkc:has(.lkcode)")).width).toBe(332);
    expect(await page.run(() => document.querySelector<HTMLElement>(".lkc")!.innerText)).toMatch(/^\s*limit\.ts\s+22const value22 = 22;[^]*26const value26 = 26;\s+src\/limit\.ts\s+Lines 22 to 26\s*$/);
    expect((await styleOf()).line).toBe("underline");
    await page.move({ x: 700, y: 100 });
    await app.gone(".lkc");
  }));

// The shell zooms the whole page, so places in it stay in its own points, and only this value tells it of the zoom.
test("a card says what a folder, a picture, a skill, and an agent are", () =>
  inApp({ files: { ...FILES, ".servo/skills/sync-main/SKILL.md": "---\nname: sync-main\ndescription: Takes what is new on main\n---\nDo it.", ".servo/agents/reviewer.md": "---\nname: reviewer\ndescription: Reads a change\n---\nRead it." } }, async (app) => {
    const { page } = app;
    pictures(app);
    execFileSync(SERVO!, ["trust", "grant"], { cwd: app.world.project, env: app.world.env });
    await app.again();
    await page.type("See @docs/shot.png and @src/ with /sync-main and @reviewer now");
    await isSeen(app, IN, ["shot.png", "src"]);
    await app.hover(IN);
    // It is a picture that the page can load.
    await app.until("the picture is in the card", () => document.querySelector<HTMLImageElement>(".lkc img")?.naturalWidth === 1);
    await app.hover(`${FIELD} .stk.cmd2`);
    await app.until("the card of the skill", () => !!document.querySelector<HTMLElement>(".lkc")?.innerText.includes("Takes what is new on main"));
    await app.hover(`${FIELD} .stk.agt`);
    await app.until("the card of the agent", () => !!document.querySelector<HTMLElement>(".lkc")?.innerText.includes("Reads a change"));
  }));

test("the path of a folder stands right over its name at any zoom", () =>
  inApp({ files: FILES }, async (app) => {
    const { page, shell } = app;
    await page.type("See @src/deep/ now");
    await isSeen(app, IN, ["deep"]);
    for (const zoom of [1, 1.25, 0.8, 2]) {
      shell.look = { ...shell.look, zoom };
      shell.emit("look", shell.look);
      await app.until(`the zoom is ${zoom}`, (zoom) => Number(getComputedStyle(document.querySelector(".sv")!).getPropertyValue("--zoom")) === zoom, zoom);
      await page.move({ x: 700, y: 100 });
      await app.gone(".ftip");
      const name = await app.hover(IN);
      const tip = await app.box(".ftip", "src/deep");
      expect(name.top - tip.bottom, `over it at ${zoom}`).toBeCloseTo(7, 0);
      expect(name.left - tip.left, `beside it at ${zoom}`).toBeCloseTo(9, 0);
    }
  }));

test("a mention is one thing for the caret and the keys", () =>
  inAppWithKeys({ files: FILES }, async (app) => {
    const { page } = app;
    const text = async () => (await app.field()).text;
    await page.type("a @notes.md b");
    await isSeen(app, IN, ["notes.md"]);
    // To right behind the mention, where no list opens for it.
    await page.press("Backspace");
    await page.press("Backspace");
    expect(await text()).toBe("a @notes.md");
    expect(await seen(app, IN)).toEqual(["notes.md"]);
    await wait(300);
    expect(await app.isThere(".lst.open .lrow")).toBe(false);
    await page.type("x");
    expect(await text()).toBe("a @notes.md x");
    await page.press("Left");
    await page.press("Left");
    await page.type(",");
    expect(await text()).toBe("a @notes.md, x");
    await page.press("Left");
    await page.press("Left");
    await page.type("y");
    expect(await text(), "a letter right before it").toBe("a y @notes.md, x");
    await page.press("Right");
    await page.press("Right");
    await page.press("Backspace");
    expect(await text(), "all of it goes").toBe("a y , x");
    app.shell.menu("undo");
    await wait(100);
    expect(await text()).toBe("a y @notes.md, x");
    await isSeen(app, IN, ["notes.md"]);
    await page.press("Control", "a");
    await page.press("Backspace");
    expect(await text()).toBe("");
  }));

test("a click opens the file at its lines, in the tab that nobody kept", () =>
  inApp({ files: FILES }, async (app) => {
    const { page } = app;
    app.shell.menu("files");
    // Not while the panel still slides in.
    await app.click(".nd", "notes.md", 2);
    await page.run((css) => document.querySelector<HTMLElement>(css)!.focus(), FIELD);
    await page.type("See @src/limit.ts:42-44 and @src/deep/ and @notes.md ok");
    await isSeen(app, IN, ["limit.ts:42-44", "deep", "notes.md"]);
    await app.click(IN);
    const first = await app.box(".hit1", "const value42 =");
    const pane = await app.box(".cme");
    expect(first.top).toBeGreaterThan(pane.top);
    expect(first.bottom).toBeLessThan(pane.bottom);
    expect(await page.run(() => [...document.querySelectorAll<HTMLElement>(".hit1")].map((it) => it.innerText))).toEqual([42, 43, 44].map((n) => `const value${n} = ${n};`));
    expect(await tabs(app)).toEqual(["notes.md", "limit.ts"]);
    // The caret is where it was.
    expect((await app.field()).hasFocus).toBe(true);
    // A folder opens in the tree, and the file stays.
    await app.click(`${IN}.fd`);
    await app.box(".nd", "inner.ts");
    expect(await tabs(app)).toEqual(["notes.md", "limit.ts"]);
    // One that has a tab is shown in it.
    await app.click(`${IN}:nth-last-of-type(1)`);
    await app.box(".md.doc", "Hello");
    expect(await tabs(app)).toEqual(["notes.md", "limit.ts"]);
    // The lines are marked until something is picked.
    await app.click('[aria-label="Open files"] .tbn', "limit.ts");
    await app.box(".hit1");
    await app.click(".cm-line", "const value40 =");
    await app.gone(".hit1");
  }));

test("only a picture stands over the field, which goes with its mention", () =>
  inApp({ files: FILES }, async (app) => {
    const { page } = app;
    const other = pictures(app);
    drops(app, join(app.world.project, "notes.md"));
    await isSeen(app, IN, ["notes.md"]);
    expect(await app.isThere(".apv")).toBe(false);
    drops(app, join(app.world.project, "docs/shot.png"), other);
    await isSeen(app, IN, ["notes.md", "shot.png", "other.png"]);
    await wait(400);
    expect(await app.box(".apv")).toMatchObject({ width: 96, height: 56 });
    expect(await app.isThere(".apx")).toBe(false);
    await app.hover(".apb", "Show other.png");
    await app.click(".apx", "Remove other.png");
    await isSeen(app, IN, ["notes.md", "shot.png"]);
    await app.click(".apb", "Show shot.png");
    await app.until("the picture is shown", () => [...document.querySelectorAll<HTMLImageElement>("aside .paper img")].some((it) => it.naturalWidth === 1));
    await app.box(".nd.on", "shot.png");
    await app.click(FIELD);
    await page.press("Down");
    await page.press("Backspace");
    await page.press("Backspace");
    await isSeen(app, IN, ["notes.md"]);
    await app.gone(".apv");
    // One from elsewhere has a tab with its path, and no place in the tree.
    drops(app, other);
    await isSeen(app, IN, ["notes.md", "other.png"]);
    await app.click(".apb", "Show other.png");
    await app.box("aside .codec bdi", other);
    expect(await app.isThere(".nd.on")).toBe(false);
  }));

test("a sent message and one that waits show files the same way", () =>
  inApp({ files: FILES, replies: [{ text: "One.", pause: 1.5 }, { text: "Two." }] }, async (app) => {
    const { page } = app;
    pictures(app);
    await page.type("Look at @src/limit.ts:22-26 and @docs/shot.png please");
    await isSeen(app, IN, ["limit.ts:22-26", "shot.png"]);
    await page.press("Enter");
    await isSeen(app, ".me .fm", ["limit.ts:22-26", "shot.png"]);
    await page.type("Then @notes.md too");
    await isSeen(app, IN, ["notes.md"]);
    await page.press("Meta", "Enter");
    await app.box(".waits", "Next");
    await isSeen(app, ".waits .fm", ["notes.md"]);
    await app.says("Two.");
    await isSeen(app, ".me .fm", ["limit.ts:22-26", "shot.png", "notes.md"]);
    await app.hover(".me .fm");
    await app.box(".lkc .lkcode");
    await app.click(".me .fm");
    await app.box(".hit1", "const value22 =");
    // It is the picture that was sent.
    await page.run(() => document.querySelectorAll<HTMLElement>(".me .fm")[1]!.click());
    await app.until("the picture is shown", () => [...document.querySelectorAll<HTMLImageElement>("aside .paper img")].some((it) => it.naturalWidth === 1));
  }));
