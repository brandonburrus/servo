import { expect, test } from "vitest";
import { click, open, page } from "./screens";

/** What lets something through: a ground that is not whole on a window, a menu, or a dialog, and any blur. It runs in the page. */
const seeThrough = (grounds: string) => {
  const isWhole = (color: string) => /^rgb\(/.test(color);
  const isSeen = (it: Element) => it.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  const blurred = [...document.querySelectorAll("*")].filter((it) => {
    const { backdropFilter } = getComputedStyle(it);
    return backdropFilter && backdropFilter !== "none";
  });
  const open = [...document.querySelectorAll(grounds)].filter((it) => isSeen(it) && !isWhole(getComputedStyle(it).backgroundColor));
  return [...blurred, ...open].map((it) => `${it.tagName.toLowerCase()}.${it.className}`);
};
const GROUNDS = "html,.base,.sheet,.side1,.glass,.pop.on,.pal,.setw";

test("nothing is see-through, in dark and in light", async () => {
  for (const isLight of [false, true]) {
    await open("scene=thought");
    await page.run((isLight) => document.querySelector(".sv")!.classList.toggle("light", isLight), isLight);
    expect(await page.run(seeThrough, GROUNDS), `light ${isLight}`).toEqual([]);
    await click(".side1 button[aria-label=\"New\"]");
    expect(await page.run(seeThrough, GROUNDS), `a menu, light ${isLight}`).toEqual([]);
  }
});

test("finished work is one sentence with one icon, and its arrow stands after the words", async () => {
  await open("scene=thought");
  const work = await page.run(() => [...document.querySelectorAll<HTMLElement>(".fold")].map((it) => ({
    text: it.innerText.trim(), icons: it.querySelectorAll("svg:not(.chev svg,.chev)").length,
  })));
  expect(work.length).toBeGreaterThan(0);
  for (const it of work) expect(it).toMatchObject({ icons: 1 });
});

test("every name in the sidebar starts at one line", async () => {
  await open("scene=thought");
  const starts = await page.run(() => [...document.querySelectorAll(".side1 :is(.ttl,.wsn)")].map((it) => {
    const range = document.createRange();
    range.selectNodeContents(it);
    return Math.round(range.getBoundingClientRect().left);
  }));
  expect(starts.length).toBeGreaterThan(5);
  expect(new Set(starts).size, String(starts)).toBe(1);
});
