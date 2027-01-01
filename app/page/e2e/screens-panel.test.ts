import { expect, test } from "vitest";
import { look, wait } from "./app";
import { ask, click, isLevel, open, page, until } from "./screens";

/** The side panel beside a session. */

test("the terminals: one, two of them, what is pointed at, what is selected, and the question before one closes", async () => {
  await open("scene=files");
  await click('button[aria-label="Show the side panel"]');
  await click("aside .segs .sg", "Terminal");
  await isLevel("a terminal");
  const area = await page.run(() => {
    const { left: x, top: y } = document.querySelector(".tscr")!.getBoundingClientRect();
    return { x, y };
  });
  await page.move({ x: area.x + 80, y: area.y + 100 });
  await isLevel("the output under the pointer", true);
  await page.drag({ x: area.x + 10, y: area.y + 80 }, { x: area.x + 200, y: area.y + 130 });
  await isLevel("selected lines", true);
  await click('button[aria-label="New terminal"]');
  await isLevel("two terminals");
  await click('aside [aria-label="Terminals"] .tbn', null, 2);
  await isLevel("a terminal's name", true);
  await page.press("Escape");
});

test("each part of the side panel", async () => {
  for (const scene of ["files", "agents"]) {
    await open(`scene=${scene}`);
    if (scene === "files") await click('button[aria-label="Show the side panel"]');
    else if (await page.run(look, 'button[aria-label="Show the side panel"]', null, false)) await click('button[aria-label="Show the side panel"]');
    for (const n of [1, 2, 3, 4, 5]) {
      await click(`aside .segs .sg:nth-of-type(${n})`);
      await isLevel(`part ${n} of the panel in ${scene}`);
    }
    if (scene !== "files") continue;
    await click("aside .segs .sg:nth-of-type(1)");
    await click('aside button[aria-label="More"]');
    await isLevel("the menu of the files", true);
    await click("aside .pop .opt:nth-of-type(1)");
    await isLevel("the search in a file");
    await click('input[aria-label="Find a file"]');
    await page.type("r");
    await isLevel("the files that were found");
  }
});

test("a side question beside each part of the panel", async () => {
  await page.size(1600, 900);
  await open("scene=files");
  await click('button[aria-label="Show the side panel"]');
  await ask();
  for (const name of ["Files", "Changes", "Agents"]) {
    await click("aside .segs .sg", name);
    await isLevel(`a side question beside ${name}`);
  }
  for (const [width, name] of [[1300, "without the sidebar"], [1100, "over the panel"], [780, "over the conversation"]] as const) {
    await page.size(width, 900);
    // What it lies over can't be clicked, as it should.
    await isLevel(`a side question ${name}`, width < 1200);
  }
  await page.size(1440, 900);
});

test("a button under the pointer stands out from its card in light", async () => {
  /** How far the colors of the button and of what is under it are apart, from 0 to 255. */
  const apart = () => page.run(() => {
    const button = document.querySelector<HTMLElement>("button.ch:hover");
    if (!button) return null;
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 1;
    const to = canvas.getContext("2d", { willReadFrequently: true })!;
    const under: string[] = [];
    for (let at = button.parentElement; at; at = at.parentElement) under.unshift(getComputedStyle(at).backgroundColor);
    const paint = (all: string[]) => {
      for (const it of all) { to.fillStyle = it; to.fillRect(0, 0, 1, 1); }
      return [...to.getImageData(0, 0, 1, 1).data];
    };
    const card = paint(["#fff", ...under]);
    const own = paint([getComputedStyle(button).backgroundColor]);
    return Math.max(...card.map((it, n) => Math.abs(it - own[n]!)));
  });
  const over = async (css: string, text: string) => {
    await page.move((await page.run(look, css, text, false))!);
    await wait(250);
    expect(await apart(), text).toBeGreaterThan(20);
  };
  await open("settings=github&github=out");
  await click(".srow .ch", "Sign in…");
  // The pointer stays where the next button comes.
  await over(".srow .ch", "Copy and open GitHub");
  await open("scene=reading&github=servo");
  await click('button[aria-label="Show the side panel"]');
  await click("aside .segs .sg", "Pull requests");
  await over("aside .gate .ch", "Ask to fix");
});

test("the tabs give up their names before anything beside them is cut off", async () => {
  await open("scene=flowworks&github=servo");
  if (await page.run(look, 'button[aria-label="Show the side panel"]', null, false)) await click('button[aria-label="Show the side panel"]');
  await click("aside .segs .sg", "Pull requests");
  const fits = new Set<string>();
  for (const width of [1440, 1200, 1100, 980]) {
    await page.size(width, 900);
    await wait(400);
    const { fit, isOnSeen, cut } = await page.run(() => {
      const row = document.querySelector<HTMLElement>(".ptop")!;
      const end = document.querySelector("aside")!.getBoundingClientRect().right;
      const [tabs, on] = [".tabs", ".sg.on"].map((css) => row.querySelector(css)!.getBoundingClientRect());
      return { fit: row.dataset.fit!, isOnSeen: on!.left >= tabs!.left && on!.right <= tabs!.right + 0.5, cut: [...row.querySelectorAll("button")].filter((it) => it.getBoundingClientRect().right > end).length };
    });
    fits.add(fit);
    expect(isOnSeen, `the one that is on at ${width}`).toBe(true);
    expect(cut, `at ${width}`).toBe(0);
    await isLevel(`the tabs of the panel at ${width}`);
  }
  expect([...fits].sort()).toEqual(["1", "2"]);
  await page.size(1440, 900);
});

test("a canvas, what went wrong in one, the ones that were closed, and the question before a link of it opens", async () => {
  await open("scene=thought&canvas=errors");
  await isLevel("the line of a canvas");
  await click(".cvk");
  await until("the page is drawn", () => !!document.querySelector(".cve"));
  await isLevel("a canvas");
  await click(".cvb .tx");
  await isLevel("the errors of a canvas");
  await click(".cvr", null, 1);
  await isLevel("one error of a canvas");
  await click("aside .cvt");
  await until("the icon that it has is in view", () => !!document.querySelector(".cvp .ic.on"));
  await isLevel("the icons of a canvas", true);
  await click('.cvp .ic[aria-label="Activity"]');
  await until("they are gone", () => !document.querySelector(".cvp"));
  await click("aside .cvt");
  await click(".cvp button", "Use the usual icon");
  await until("they are gone again", () => !document.querySelector(".cvp"));
  await click('aside button[aria-label="Open a canvas"]');
  await isLevel("the canvases that were closed", true);
  await click('aside .pop [role="menuitem"]', "Release board");
  await isLevel("the canvas of a plugin");
  await click('aside button[aria-label="Close Release board"]');
  await isLevel("without the canvas of the plugin");
});
