import { expect, test } from "vitest";
import { look, wait } from "./app";
import { ask, click, isLevel, open, page, until, tab, showPanel } from "./screens";

/** The side panel beside a session. */

test("the terminals: one, two of them, what is pointed at, what is selected, and the question before one closes", async () => {
  await open("scene=files");
  await showPanel();
  await tab("Terminal");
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

test("the scripts of a project, how they run, and the apps its folder opens in", async () => {
  await open("scene=files");
  await showPanel();
  const scripts = async () => {
    await click('button[aria-label="Scripts"]');
    await until("the menu is open", () => !!document.querySelector('.lmenu.on[aria-label="Scripts"] .lscr'));
  };
  const point = (name: string) => page.run((name) => {
    const row = [...document.querySelectorAll(".lmenu.on .lscr")].find((it) => it.querySelector(".lnm")?.textContent === name)!.getBoundingClientRect();
    return { x: row.x + 30, y: row.y + row.height / 2 };
  }, name);
  await scripts();
  await isLevel("the scripts", true);
  await page.move(await point("test:load"));
  await wait(150);
  await isLevel("a script under the pointer", true);
  await click('button[aria-label="Pin test:load"]');
  await isLevel("a pinned script", true);
  await page.click(await point("test:load"));
  await until("it failed", () => !!document.querySelector<HTMLElement>(".lfoot")?.innerText.includes("failed with exit code 1"));
  await isLevel("a script that failed");
  await scripts();
  await page.click(await point("dev"));
  await until("its page is open", () => !!document.querySelector('button[aria-label="Stop dev"]') && !document.querySelector(".tscr"));
  await isLevel("a script that runs");
  await scripts();
  await isLevel("the scripts while one runs", true);
  await click(".lmenu.on .opt", "Add a script…");
  await until("the dialog is open", () => !!document.querySelector("dialog .lcode"));
  await isLevel("the dialog for a script", true);
  await page.press("Escape");
  await click('button[aria-label="More"]');
  await until("the menu has the other apps", () => !!document.querySelector(".pop.on .lopen"));
  await isLevel("Open in, in the menu", true);
  await click(".pop.on .lopen .opt");
  await until("the apps are there", () => !!document.querySelector('.lmenu.on[aria-label="Open in"]')?.textContent?.includes("Zed"));
  await isLevel("the other apps", true);
});

test("each part of the side panel", async () => {
  for (const scene of ["files", "agents"]) {
    await open(`scene=${scene}`);
    await showPanel();
    for (const name of ["Files", "Changes", "Terminal", "Browser", "Agents"]) {
      await tab(name);
      await isLevel(`${name} in the panel in ${scene}`);
    }
    if (scene !== "files") continue;
    await tab("Files");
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
  await showPanel();
  await ask();
  for (const name of ["Files", "Changes", "Agents"]) {
    await tab(name);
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
  await showPanel();
  await tab("Pull requests");
  await over("aside .gate .ch", "Ask to fix");
});

test("the tabs give up their names before anything beside them is cut off", async () => {
  await open("scene=flowworks&github=servo");
  await showPanel();
  await tab("Pull requests");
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
  await click('aside button[aria-label="Open a tab"]');
  await isLevel("the canvases that were closed", true);
  await click('aside .pop [role="menuitem"]', "Release board");
  await isLevel("the canvas of a plugin");
  await click('aside button[aria-label="Close Release board"]');
  await isLevel("without the canvas of the plugin");
});

test("the view of an MCP server, in the whole window, pinned, and what it asks for", async () => {
  const isThere = () => !!document.querySelector(".mvp iframe") && !document.querySelector(".mvc");
  // A session that is only looked at is not open, so its views are lines until one is pressed.
  const opens = async (scene: string, lines = 1) => {
    await open(scene);
    await until("the lines are there", lines === 1 ? () => document.querySelectorAll("button.mvf").length === 1 : () => document.querySelectorAll("button.mvf").length === 2);
    await page.run(() => [...document.querySelectorAll<HTMLElement>("button.mvf")].at(-1)!.click());
  };
  await opens("scene=views");
  await until("the view is drawn", isThere);
  await isLevel("a view");
  await click('.mv button[aria-label="Show in the whole window"]');
  await isLevel("a view in the whole window", true);
  await page.press("Escape");
  await until("it is back", () => !document.querySelector("[data-whole]"));
  await click('button[aria-label="Pin above the message field"]');
  await until("the view is docked", () => !!document.querySelector(".mvd .mvds iframe"));
  await isLevel("a pinned view");
  await opens("scene=viewstwo&pinned=errors,release", 2);
  await until("the views are drawn", isThere);
  await isLevel("two pinned views");
  await click('.mvd [role="tab"]', "Errors");
  await isLevel("the other pinned view");
  await click('.mvd button[aria-label="Minimize"]');
  await isLevel("pinned views out of the way");
  await opens("scene=viewsagain", 2);
  await until("the newer view is drawn", isThere);
  // It is over the part that is in view.
  await page.run(() => document.querySelector<HTMLElement>("button.mvf")!.click());
  await until("the older one opens", () => document.querySelectorAll(".mvp iframe").length === 2 && !document.querySelector(".mvc"));
  await isLevel("an older view");
  await open("scene=viewsask&pinned=errors");
  await isLevel("a view that wants something done");
  await opens("scene=views&sites");
  await isLevel("a view that wants a site");
  await opens("scene=views&broken");
  await isLevel("a view that did not load");
});

test("the sites that a canvas wants, and marking things on it", async () => {
  await open("scene=thought&canvas=both");
  await click(".cvk");
  await until("the page is drawn", () => document.querySelectorAll(".cvb .tx").length === 2);
  await isLevel("a canvas with errors and sites");
  await click(".cvb .tx", null, 1);
  await isLevel("the sites of a canvas");
  await click(".cvb .wcm");
  await isLevel("marking things on a canvas");
  await click('.cvb .sg[title="Area"]');
  await isLevel("marking an area on a canvas");
});

test("a panel without tabs shows the canvases, ideas for more, and the parts, and writes the start of a message", async () => {
  await open("scene=thought&canvas=page");
  for (const name of ["Slow requests", "Files", "Changes"]) {
    await until(`${name} has a tab`, () => !!document.querySelector("aside .tabs"));
    await click("aside .tabs .sg", name);
    await click(`aside button[aria-label="Close ${name}"]`);
  }
  await until("the pages are drawn small", () => [...document.querySelectorAll<HTMLElement>(".emc iframe")].filter((it) => it.style.opacity === "1").length === 2);
  expect(await page.run(() => document.querySelectorAll("aside .ptop :is(.tabs,[aria-label='Open a tab'])").length)).toBe(0);
  await isLevel("a panel without tabs");
  const middle = await page.run(look, 'aside button[aria-label="What is a canvas?"]', null, false);
  await page.move(middle!);
  await wait(500);
  expect(await page.run(() => document.querySelector("#what-is-a-canvas")!.checkVisibility({ visibilityProperty: true }))).toBe(true);
  await isLevel("what a canvas is", true);

  const draft = () => page.run(() => document.querySelector<HTMLElement>(".fbox .mdin")!.innerText.trim());
  await click(".emi button", "Chart");
  await expect.poll(draft).toBe("Show this as a chart on a canvas");
  await click(".emi button", "Diagram");
  await expect.poll(draft).toBe("Show how this works as a diagram on a canvas");

  await click(".emb button", "Files");
  await until("the files are there", () => document.querySelector("aside .sg.on")?.textContent === "Files");
  await click('aside button[aria-label="Close Files"]');
  await click('.emc button[aria-label="Slow requests"]');
  await until("it is open again", () => document.querySelector("aside .sg.on")?.textContent === "Slow requests" && !document.querySelector(".em"));
});

test("a chat has the panel too, with the terminal and the browser", async () => {
  await open("scene=chat");
  await click('button[aria-label="Show the side panel"]');
  await until("it says what there is", () => [...document.querySelectorAll(".emb button")].map((it) => it.textContent).join() === "Terminal,Browser");
  await isLevel("the panel of a chat");
  await click(".emb button", "Terminal");
  await until("the terminal is there", () => document.querySelector("aside .sg.on")?.textContent === "Terminal");
  await click('aside button[aria-label="Close Terminal"]');
  await until("nothing is open again", () => !!document.querySelector(".em"));
});
