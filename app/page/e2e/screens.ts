import { mkdirSync, writeFileSync } from "node:fs";
import { afterAll, beforeAll, expect } from "vitest";
import { look, PICTURES, wait } from "./app";
import { covered, cramped, crooked, uneven, unlike } from "./level";
import { scenes } from "./shell";
import { small } from "./small";
import { type Browser, Driver } from "./webkit";

/**
 * What `screens*.test.ts` share. They show every screen of the app, played by the scenes of the design, and measure what the eye finds at once: an
 * icon that is lower than its words, buttons side by side that have two shapes, and a button that something lies over. Most of the time
 * they wait until something stands still, so there are several files, each with a window of its own, and they run side by side.
 */
let driver: Driver;
export let page: Browser;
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

/**
 * Where the buttons and rows are, or null while nothing is drawn. With `hasPanel` it is also null until the side panel has opened by itself or will
 * not, which the scene says. A test that goes on before that finds buttons and the field somewhere else when it clicks. Settings have no panel.
 */
const places = (hasPanel: boolean) => {
  if (hasPanel && (window as { unsettled?: number }).unsettled !== 0) return null;
  const all = [...document.querySelectorAll(".sv button, .sv .glide")].map((it) => it.getBoundingClientRect());
  return all.length ? all.map((it) => [it.x, it.y, it.width, it.height].map(Math.round).join()).join(" ") : null;
};
/** What did not come, with a picture of the page, which the log of a failed check can't show. */
async function never(what: string) {
  const name = (expect.getState().currentTestName ?? "test").replace(/\W+/g, "-");
  mkdirSync(PICTURES, { recursive: true });
  await page.picture().then((it) => writeFileSync(`${PICTURES}/${name}.png`, it), () => {});
  return new Error(`never: ${what}`);
}
/** Open a scene, and wait until it is drawn and stands still: a slow machine takes longer than any fixed time. */
export async function open(query: string) {
  await page.go(`${served.url}?${query}`);
  await wait(400);
  const giveUp = Date.now() + 10_000;
  for (let was: string | null = null; ; ) {
    const is = await page.run(places, query.includes("scene="));
    if (is !== null && is === was) return;
    if (Date.now() > giveUp) throw await never(`${query} is drawn and stands still`);
    was = is;
    await wait(150);
  }
}
/** Wait until `it` holds in the page. */
export async function until(what: string, it: () => boolean) {
  const giveUp = Date.now() + 10_000;
  while (!(await page.run(it))) {
    if (Date.now() > giveUp) throw await never(what);
    await wait(50);
  }
}
/** Click on the first `css` in view. It is there soon, or the test fails. */
export async function click(css: string, text: string | null = null, count = 1) {
  const giveUp = Date.now() + 10_000;
  for (;;) {
    const at = await page.run(look, css, text, true);
    if (at) return page.click(at, count);
    if (Date.now() > giveUp) throw await never(`a click reaches ${css}`);
    await wait(20);
  }
}
/** Pick something in the menus of the app, by its name in `App.tsx`. */
export const pick = (name: string) => page.run((name: string) => (window as unknown as { pick: (name: string) => void }).pick(name), name);
/** Not texts of Servo's: what somebody wrote into a memory, the names of who attached something, and those of Agent Plugins with their versions. */
const OF_OTHERS = new Set(["mara reviews everything in src/webhook", "github-actions, 2m ago", "servo, 2m ago", "release-helper 1.4.0", "pdf-tools 0.9.2", "team-style 2.0.1", "release-notes, changelog, version-bump", "fill-form, join-pages"]);

export async function isLevel(name: string, isOpen = false) {
  await wait(250);
  // What still slides, on a slow machine, lies over others for that long.
  const giveUp = Date.now() + 5_000;
  const slides = () => document.getAnimations().some((it) => it.playState === "running" && it.effect?.getTiming().iterations !== Infinity);
  while ((await page.run(slides)) && Date.now() < giveUp) await wait(50);
  if (process.env.SCREEN_PICTURES) {
    mkdirSync(process.env.SCREEN_PICTURES, { recursive: true });
    writeFileSync(`${process.env.SCREEN_PICTURES}/${name.replace(/\W+/g, " ")}.png`, await page.picture());
  }
  expect(await page.run(crooked), name).toEqual([]);
  expect((await page.run(small)).filter((it) => !OF_OTHERS.has(it)), name).toEqual([]);
  expect(await page.run(unlike), name).toEqual([]);
  expect(await page.run(uneven), name).toEqual([]);
  expect(await page.run(cramped), name).toEqual([]);
  // What is open lies over the others, as it should.
  if (isOpen) return;
  let found = await page.run(covered);
  // The side panel opens by itself once changes are found, which can be between the last look and this one.
  while (found.length && (await page.run(slides)) && Date.now() < giveUp) {
    await wait(50);
    found = await page.run(covered);
  }
  // It can have come to rest between the two looks, so what was covered on its way is looked at once more where it stands.
  if (found.length) found = await page.run(covered);
  expect(found, name).toEqual([]);
}

/** Click the button and measure how its menu stands to it: 6 below, or below the group of the button, and at one line with a side of it. */
export async function isUnder(css: string, side: "left" | "right" = "right") {
  await click(css);
  await isLevel(css, true);
  const off = await page.run((css: string, side: "left" | "right") => {
    const button = [...document.querySelectorAll(css)].find((it) => it.getBoundingClientRect().width)!;
    const menu = document.querySelector(".pop.on")!.getBoundingClientRect();
    return { below: menu.top - (button.closest(".cap") ?? button).getBoundingClientRect().bottom, aside: menu[side] - button.getBoundingClientRect()[side] };
  }, css, side);
  expect(Math.round(off.below), css).toBe(6);
  expect(Math.abs(off.aside), css).toBeLessThan(1);
  await page.press("Escape");
  await until("the menu closes", () => !document.querySelector(".pop.on"));
}

export const QUESTION = 'aside[aria-label="Side question"]';
/** Ask one, by the menu of the message field. */
export async function ask() {
  await click('button[aria-label="Add to the message"]');
  await click('[role="menuitem"],.plus .opt', "Ask a side question");
  await wait(400);
}

/** Show the side panel, unless it opened by itself. */
export async function showPanel() {
  const button = 'button[aria-label="Show the side panel"]';
  if (await page.run(look, button, null, false)) await click(button);
}
/** Show a part of the side panel, by its tab or with the `+`. */
export async function tab(name: string) {
  // The panel can still be on its way.
  await until("the side panel has tabs", () => !!document.querySelector("aside .tabs .sg"));
  const isThere = (name: string) => [...document.querySelectorAll<HTMLElement>("aside .tabs .sg")].some((it) => it.title === name);
  if (await page.run(isThere, name)) return click("aside .tabs .sg", name);
  await click('aside button[aria-label="Open a tab"]');
  await click('aside .pop.on [role="menuitem"]', name);
}

/** Opens a scene with the pull requests in the panel. */
export async function pulls(query = "") {
  await open(`scene=reading&github=servo${query}`);
  await showPanel();
  await wait(400);
  await tab("Pull requests");
}
export const texts = (css: string) => page.run((css) => [...document.querySelectorAll<HTMLElement>(css)].map((it) => it.innerText.replace(/\s+/g, " ").trim()), css);
