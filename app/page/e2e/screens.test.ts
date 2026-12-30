import { existsSync } from "node:fs";
import { afterAll, beforeAll, expect, test } from "vitest";
import { look, wait } from "./app";
import { covered, crooked, unlike } from "./level";
import { scenes } from "./shell";
import { type Browser, Driver } from "./webkit";

/**
 * Every screen of the app, played by the scenes of the design, measured for what the eye finds at once: an icon that is
 * lower than its words, buttons side by side that have two shapes, and a button that something lies over. A new screen or menu needs a line here.
 */
let driver: Driver;
let page: Browser;
let served: Awaited<ReturnType<typeof scenes>>;
beforeAll(async () => {
  [driver, served] = await Promise.all([Driver.start(), scenes()]);
  page = await driver.browser();
  await page.size(1440, 900);
});
afterAll(async () => {
  await page?.close();
  driver?.stop();
  served?.close();
});

async function open(query: string) {
  await page.go(`${served.url}?${query}`);
  await wait(400);
}
/** Click on the first `css` in view. It is there soon, or the test fails. */
async function click(css: string, text: string | null = null) {
  const giveUp = Date.now() + 10_000;
  for (;;) {
    const at = await page.run(look, css, text, true);
    if (at) return page.click(at);
    if (Date.now() > giveUp) throw new Error(`never: a click reaches ${css}`);
    await wait(20);
  }
}
async function isLevel(name: string, isOpen = false) {
  await wait(250);
  // What still slides, on a slow machine, lies over others for that long.
  const giveUp = Date.now() + 5_000;
  const slides = () => document.getAnimations().some((it) => it.playState === "running" && it.effect?.getTiming().iterations !== Infinity);
  while ((await page.run(slides)) && Date.now() < giveUp) await wait(50);
  expect(await page.run(crooked), name).toEqual([]);
  expect(await page.run(unlike), name).toEqual([]);
  // What is open lies over the others, as it should.
  if (!isOpen) expect(await page.run(covered), name).toEqual([]);
}

test("the conversation, in every state", async () => {
  for (const scene of ["first", "nomodel", "refused", "thought", "working", "files", "agents", "agent-asks", "asking", "question", "failed", "trust", "gfm", "reading"]) {
    await open(`scene=${scene}`);
    await isLevel(scene);
  }
});

test("each menu, the search, and the page with all sessions", async () => {
  await open("scene=thought");
  for (const name of ["New", "Group, sort and filter", "Model", "Effort", "Permission mode", "Add to the message", "Search"]) {
    await click(`button[aria-label="${name}"]`);
    await isLevel(name, true);
    await page.press("Escape");
    await wait(250);
  }
  await click(".hgo");
  await isLevel("all sessions");
  await click(".wsn");
  await isLevel("the sessions of one workspace");
  for (const name of ["Workspace", "State", "Group by"]) {
    await click(`button[aria-label^="${name}:"]`);
    await isLevel(name, true);
    await page.press("Escape");
    await wait(250);
  }
});

test("each part of the side panel", async () => {
  for (const scene of ["files", "agents"]) {
    await open(`scene=${scene}`);
    if (scene === "files") await click('button[aria-label="Show the side panel"]');
    else if (await page.run(look, 'button[aria-label="Show the side panel"]', null, false)) await click('button[aria-label="Show the side panel"]');
    for (const n of [1, 2, 3]) {
      await click(`aside .segs .sg:nth-of-type(${n})`);
      await isLevel(`part ${n} of the panel in ${scene}`);
    }
  }
});

// The browser comes with a branch of its own.
const HAS_BROWSER = existsSync(new URL("../src/ui/Web.tsx", import.meta.url));
test.skipIf(!HAS_BROWSER)("the browser in the side panel", async () => {
  await open("scene=page");
  await click('button[aria-label="Show the side panel"]');
  await click("aside .segs .sg", "Browser");
  await isLevel("what there is to open");
  await click(".wnew .lrow", "localhost");
  await isLevel("a page");
  await click('.wad button[aria-label="More"]');
  await isLevel("the menu of a page", true);
  await page.press("Escape");
  await click(".wad .wcm");
  await isLevel("a page that is annotated");
  await click('aside button[aria-label="New tab"]');
  await isLevel("two tabs");
  await click('button[aria-label="Browse in the whole window"]');
  await isLevel("the browser in the whole window");
});

test("each page of the settings", async () => {
  for (const name of ["general", "look", "models", "providers", "permissions", "budgets", "provider/", "provider/anthropic"]) {
    await open(`settings=${name}`);
    await isLevel(name);
  }
  await click(".wsp");
  await isLevel("a workspace");
});

/** Open the menu of one of the sessions in the sidebar. */
const menuOf = (n: number) =>
  page.run((n) => {
    const it = document.querySelectorAll("nav [data-id]")[n]!;
    const { left, top } = it.getBoundingClientRect();
    it.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: left + 40, clientY: top + 10 }));
  }, n);

test("each dialog", async () => {
  await open("scene=thought");
  await click('button[aria-label="New"]');
  await click("button", "New Project…");
  await isLevel("a new project", true);
  // One that works can't be deleted, so its menu has no such line.
  for (const [name, n] of [["Export…", 0], ["Delete…", 1]] as const) {
    await open("scene=thought");
    await menuOf(n);
    await isLevel("the menu of a session", true);
    await click("button", name);
    await wait(300);
    expect(await page.run(look, "dialog[open] .sbtns", null, false), name).toBeTruthy();
    await isLevel(name, true);
  }
  for (const name of ["memory", "goal", "usage"]) {
    await open("scene=thought");
    await click('[aria-label="Message"]');
    await page.type(`/${name}`);
    await wait(200);
    await page.press("Enter");
    await wait(500);
    expect(await page.run(look, "dialog[open]", null, false), name).toBeTruthy();
    await isLevel(`/${name}`, true);
  }
});
