import { afterAll, beforeAll, expect, test } from "vitest";
import { look, wait } from "./app";
import { covered, crooked } from "./level";
import { scenes } from "./shell";
import { type Browser, Driver } from "./webkit";

/**
 * Every screen of the app, played by the scenes of the design, measured for what the eye finds at once: an icon that is
 * lower than its words, and a button that something lies over. A new screen or menu needs a line here.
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
async function click(css: string) {
  for (let n = 0; ; n += 1) {
    const at = await page.run(look, css, null, true);
    if (at) return page.click(at);
    if (n > 100) throw new Error(`never: a click reaches ${css}`);
    await wait(20);
  }
}
async function isLevel(name: string, isOpen = false) {
  await wait(250);
  expect(await page.run(crooked), name).toEqual([]);
  // What is open lies over the others, as it should.
  if (!isOpen) expect(await page.run(covered), name).toEqual([]);
}

test("the conversation, in every state", async () => {
  for (const scene of ["first", "nomodel", "refused", "thought", "working", "files", "agents", "agent-asks", "asking", "question", "failed", "trust", "gfm", "reading", "page"]) {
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
      await click(`aside .segs .sg:nth-child(${n})`);
      await isLevel(`part ${n} of the panel in ${scene}`);
    }
  }
});

test("each page of the settings", async () => {
  for (const name of ["general", "look", "models", "providers", "permissions", "budgets"]) {
    await open(`settings=${name}`);
    await isLevel(name);
  }
});
