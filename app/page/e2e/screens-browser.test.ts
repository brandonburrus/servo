import { existsSync } from "node:fs";
import { expect, test } from "vitest";
import { look, wait } from "./app";
import { QUESTION, ask, click, isLevel, isUnder, open, page, tab, showPanel, until } from "./screens";

/** The browser in the side panel. */

// The browser comes with a branch of its own.
const HAS_BROWSER = existsSync(new URL("../src/ui/Web.tsx", import.meta.url));
/** Have the model use the browser. */
const uses = (...args: string[]) =>
  page.run((args) => (window as never as { ask: (method: string, it: object) => void }).ask("browser.run", { run: 1, args, cwd: "/Users/sam/web" }), args);

test.skipIf(!HAS_BROWSER)("the browser in the side panel", async () => {
  await open("scene=page");
  await showPanel();
  await tab("Browser");
  await isLevel("what there is to open");
  await click(".wnew .lrow", "localhost");
  await isLevel("a page");
  await click('.wad button[aria-label="More"]');
  await isLevel("the menu of a page", true);
  await page.press("Escape");
  await click(".wbar .wcm");
  await isLevel("a page that is annotated");
  await click('aside button[aria-label="New tab"]');
  await isLevel("two tabs");
  await click('button[aria-label="Browse in the whole window"]');
  await isLevel("the browser in the whole window");
});

test.skipIf(!HAS_BROWSER).each([800, 700, 600, 540, 400])("the row under a page %i wide has its buttons first, and what it says gives way", async (width) => {
  /** What is seen in the row, from the left, and how much of the text is cut off. */
  const row = () => page.run(() => {
    const row = document.querySelector<HTMLElement>(".wbar")!;
    const { left, right } = row.getBoundingClientRect();
    const seen = [...row.querySelectorAll<HTMLElement>("button,.wsaid")].filter((it) => it.checkVisibility({ visibilityProperty: true }) && it.offsetWidth);
    return {
      has: seen.map((it) => it.innerText.trim() || it.title),
      isInside: seen.every((it) => it.getBoundingClientRect().left >= left && it.getBoundingClientRect().right <= right),
      cut: seen.filter((it) => it.scrollWidth > it.clientWidth + 1).map((it) => it.className),
      annotate: Math.round(row.querySelector(".wcm")!.getBoundingClientRect().left - left),
    };
  });
  await open("scene=page");
  await page.run((width) => localStorage.setItem("panel", String(width)), width);
  await open("scene=page");
  await showPanel();
  await tab("Browser");
  await click(".wnew .lrow", "localhost");
  await wait(400);
  const before = await row();
  expect(before.has, `at ${width}`).toEqual(["Share with Servo", "Annotate", "Only you see this tab"]);
  expect(before.isInside, `at ${width}`).toBe(true);
  expect(before.cut, `nothing is cut at ${width}`).toEqual([]);
  await isLevel(`the row under a page at ${width}`);
  await click(".wbar .wcm");
  await wait(300);
  const during = await row();
  expect(during.isInside, `annotating at ${width}`).toBe(true);
  expect(during.has.slice(0, 3), `annotating at ${width}`).toEqual([...(width > 550 ? ["Share with Servo"] : []), "Annotate", "Element", "Area"].slice(0, 3));
  if (width > 550) expect(during.annotate, "it stays under the pointer").toBe(before.annotate);
  expect(during.has.at(-1)).toBe("Done");
  expect(during.cut, `nothing is cut at ${width}`).toEqual([]);
  await isLevel(`the row while annotating at ${width}`);
  await page.run(() => localStorage.removeItem("panel"));
});

test.skipIf(!HAS_BROWSER)("the model's first page, its pictures, and a file that a page gives", async () => {
  await open("scene=page");
  await uses("open", "localhost:5173/billing");
  await click(".brp");
  await isLevel("the first page of the model");
  await uses("open", "localhost:5173/invoices.zip");
  await click(".wdl button", "Cancel");
  await uses("open", "localhost:5173/invoices.zip");
  await expect.poll(() => page.run(() => document.querySelector(".wdl")?.textContent)).toContain("12 of 48 MB");
  await isLevel("a file that loads");
  await page.run(() => (window as never as { comes: () => void }).comes());
  await click(".wdl button", "Show in Finder");
  await isLevel("a file that is there");
  await isUnder(".wold");
  await isUnder('.wad button[aria-label="More"]');

  await open("scene=pictures");
  await click("button.fold");
  await isLevel("pictures in the conversation");
  await click(".shots button");
  await isLevel("a picture as large as the window", true);

  await open("scene=shown");
  await isLevel("pictures that the model shows");
  const slider = () => page.run(() => document.querySelector(".shws")?.getAttribute("aria-valuenow"));
  expect(await slider()).toBe("50");
  await page.run(() => document.querySelector<HTMLElement>(".shws")!.focus());
  await page.press("Left");
  expect(await slider()).toBe("45");
  await page.press("End");
  expect(await slider()).toBe("100");
  await page.move(await page.run(() => {
    const slider = document.querySelector(".shws")!;
    slider.scrollIntoView({ block: "center" });
    const { left, top, width, height } = slider.getBoundingClientRect();
    return { x: left + width / 4, y: top + height / 2 };
  }));
  await wait(300);
  await click('button[aria-label="Side by side"]');
  await isLevel("before and after beside each other");
  expect(await slider()).toBeNull();
  await click('button[aria-label="Larger"]');
  await isLevel("before and after as large as the window", true);

  await open("scene=gives");
  await isLevel("a file to allow");
});

test.skipIf(!HAS_BROWSER)("a file in a tab of the owner", async () => {
  const says = (text: string) => expect.poll(() => page.run(() => document.querySelector(".wdl")?.textContent)).toContain(text);
  const does = (what: "comes" | "breaks" | "gives") => page.run((what) => (window as never as Record<string, () => void>)[what]!(), what);
  await open("scene=page");
  await showPanel();
  await tab("Browser");
  await click(".wnew .lrow", "localhost");
  await wait(300);
  await does("gives");
  await says("price-list.pdf");
  await isLevel("a file of the owner that loads");
  await does("breaks");
  await says("The download stopped");
  await isLevel("a file of the owner that stopped");
  await click('.wdl button[aria-label="Close"]');
  await does("gives");
  await until("it loads", () => [...document.querySelectorAll(".wdl button")].some((it) => it.textContent === "Cancel"));
  await does("comes");
  await says("in your Downloads folder");
  await isLevel("a file of the owner that is there");
  await click('.wdl button[aria-label="Close"]');
  // Long after they did something in the page.
  await page.run(() => {
    const now = Date.now;
    Date.now = () => now() + 60_000;
  });
  await does("gives");
  await says("The page gives you this by itself");
  await isLevel("a file that the page gives by itself");
  await click(".wdl button", "No");
  await until("the row is gone", () => !document.querySelector(".wdl"));
  await does("gives");
  await click(".wdl button", "Download");
  await until("it loads", () => [...document.querySelectorAll(".wdl button")].some((it) => it.textContent === "Cancel"));
});

test.skipIf(!HAS_BROWSER)("the page of the browser never lies over a side question", async () => {
  for (const width of [1600, 1300, 1100]) {
    await page.size(width, 900);
    await open("scene=page");
    await showPanel();
    await tab("Browser");
    await click(".wnew .lrow", "localhost");
    await wait(400);
    await page.run(() => {
      const it = window as never as { places: { x: number; width: number; is_shown: boolean }[]; over: number[] };
      it.over = [];
      const look = () => {
        const last = it.places.at(-1)!;
        const question = document.querySelector<HTMLElement>(".aside")!;
        if (last.is_shown && question.checkVisibility({ visibilityProperty: true })) {
          const over = Math.min(innerWidth, last.x + last.width) - question.getBoundingClientRect().left;
          if (over > 0 && last.x >= 0) it.over.push(Math.round(over));
        }
        requestAnimationFrame(look);
      };
      look();
    });
    await ask();
    const last = () => page.run(() => {
      const { x, width, is_shown } = (window as never as { places: { x: number; width: number; is_shown: boolean }[] }).places.at(-1)!;
      return { isShown: is_shown && x >= 0, right: x + width };
    });
    const { isShown, right } = await last();
    expect(isShown, `the page is in view at ${width}`).toBe(width > 1168);
    if (isShown) expect(right).toBeLessThan((await page.run(look, QUESTION, null, false))!.left);
    await click(`${QUESTION} [data-hide]`);
    await wait(700);
    expect((await last()).isShown, "it is there again").toBe(true);
    expect(await page.run(() => (window as never as { over: number[] }).over), `over the question at ${width}`).toEqual([]);
  }
  await page.size(1440, 900);
});
