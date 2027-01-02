import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { FIELD, inApp } from "./app";
import { covered } from "./level";

const SIDEBAR = 'nav[aria-label="Sessions"] [data-id]';

test("a window opens empty, and soon has the logo", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    app.shell.slow = 400;
    app.shell.isSeen = false;
    await app.again(async () => {
      await app.box(".load canvas");
      expect(app.shell.isSeen).toBe(true);
      expect(await app.isThere(".sk")).toBe(false);
      expect(await app.isThere("[data-id]")).toBe(false);
    });
    await app.says("Hello.");
  }));

test("the settings are ready before they are asked for, and stay so", () =>
  inApp({}, async (app) => {
    const settings = await app.settings({ isOpen: false });
    const { page, shell } = settings;
    // The page is drawn, and nothing is started for somebody who may never look.
    expect(await page.run(() => document.body.innerText)).toMatch(/General[^]*Models/);
    await settings.box('[aria-label="Loading"] i');
    expect(settings.hasServo).toBe(false);
    shell.shows("");
    await settings.box(".lb", "When Servo opens");
    // What only the main window draws is not read.
    const scripts = await page.run(() =>
      (performance.getEntriesByType("resource") as PerformanceResourceTiming[]).filter((it) => it.name.endsWith(".js")).reduce((sum, it) => sum + it.decodedBodySize, 0));
    expect(scripts).toBeGreaterThan(0);
    expect(scripts).toBeLessThan(800_000);
    await settings.click('[aria-label="Settings pages"] button', "Models");
    await settings.click('[aria-label="Search settings"]');
    await page.type("zoom");
    await settings.box("h2", "Results");
    shell.shows(null);
    await settings.box("h2", "General");
    // Slow or not, all of it is there the next time.
    shell.slow = 2000;
    shell.shows("providers");
    await settings.box("h2", "Providers");
    expect(await settings.isThere('[aria-label="Loading"]')).toBe(false);
    // Each choice of the menu is still heard once.
    shell.menu("zoom-in");
    await expect.poll(() => shell.look.zoom).toBe(1.1);
    await settings.frames(5);
    expect(shell.look.zoom).toBe(1.1);
  }));

for (const panel of [false, true]) {
  test(`every button in view can be clicked, at each size of the window${panel ? " with the panel" : ""}`, () =>
    inApp({ replies: [{ run: ["echo hello"] }, { text: "Hello." }], files: { "a.md": "# A\n" } }, async (app) => {
      await app.send("Hi");
      await app.says("Hello.");
      if (panel) app.shell.menu("files");
      for (const width of [1500, 1280, 1000, 780]) {
        await app.page.size(width, 760);
        await app.frames(25);
        expect(await app.page.run(covered), `at ${width}`).toEqual([]);
        const [all, own] = await app.page.run(() => [document.documentElement.scrollWidth, innerWidth]);
        expect(all, `the page fits at ${width}`).toBeLessThanOrEqual(own!);
      }
    }));
}

test("each menu opens with a click, and closes with Escape and with a click beside it", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    await app.box(SIDEBAR, "The title");
    const menus: [button: string, shown: string, text: string][] = [
      ["New", '[role="menu"][aria-label="New"].on .opt', "New Session"],
      ["Group, sort and filter", ".pop.on", ""],
      ["Add to the message", ".plus .pop.on .opt", "File or image"],
      ["Model", '.pop.on[aria-label="Model"] .opt', "scenario"],
      ["Permission mode", '.pop.on[aria-label="Permission mode"] .opt', "Auto"],
    ];
    for (const [button, shown, text] of menus) {
      await app.click("button", button);
      await app.box(shown, text);
      await app.page.press("Escape");
      await app.gone(shown);
      await app.click("button", button);
      await app.box(shown, text);
      await app.page.click({ x: 900, y: 420 });
      await app.gone(shown);
    }
  }));

test("sessions are switched, renamed, and opened again", () =>
  inApp({ replies: [{ text: "First answer." }, { text: "Second answer." }] }, async (app) => {
    await app.send("One");
    await app.says("First answer.");
    await app.box(SIDEBAR, "The title");
    await app.click("h1", "The title", 2);
    await app.box(".renm");
    await app.page.press("Control", "a");
    await app.page.type("Kept name");
    await app.page.press("Enter");
    await app.box(SIDEBAR, "Kept name");
    await app.click("nav button", "New");
    await app.click('[role="menu"] .opt', "New Session");
    await app.box("h2", "New session in work");
    // The field takes what is typed right away.
    await app.page.type("Two");
    await app.page.press("Enter");
    await app.says("Second answer.");
    // Its row comes in above the other one, which moves down then.
    await app.box(SIDEBAR, "The title");
    await app.click(SIDEBAR, "Kept name");
    await app.says("First answer.");
    await app.click("button", "Back");
    await app.says("Second answer.");
    await app.again();
    await app.says("Second answer.");
    await app.box(SIDEBAR, "Kept name");
  }));

test("everything is searched from the keyboard", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    app.shell.menu("search");
    await app.box(".pal input");
    await app.page.type("appearance");
    await app.box(".pal .hit");
    await app.page.press("Escape");
    await app.gone(".pal");
    await app.page.type("typed on");
    expect((await app.field()).text).toBe("typed on");
  }));

test("the sidebar hides and comes back", () =>
  inApp({}, async (app) => {
    const wide = await app.box("main");
    await app.click("button", "Hide the sidebar");
    await app.gone('nav[aria-label="Sessions"]');
    await app.frames(20);
    expect((await app.box("main")).width).toBeGreaterThan(wide.width + 200);
    await app.click("button", "Show the sidebar");
    await app.box('nav[aria-label="Sessions"]');
    await app.click(".rf-grid");
    await app.click(".rf-pages .opt", "Settings");
    await expect.poll(() => app.shell.asked).toContain("open_settings");
  }));

test("the first start leads from a folder to an answer", () =>
  inApp({ hasProject: false, replies: [{ text: "Welcome." }] }, async (app) => {
    app.shell.chosen = app.world.project;
    await app.click("button", "Choose a folder");
    // Nobody is signed in to GitHub here, and it can be left for later.
    await app.click("button", "Not now");
    await app.box(FIELD);
    await app.send("Hi");
    await app.says("Welcome.");
  }));

test("a folder that servo app opens has a new session, in an app that runs and in one that starts", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    const { shell, world } = app;
    const [one, two] = ["one", "two"].map((name) => join(world.home, name));
    for (const it of [one!, two!]) mkdirSync(it);
    await app.send("Hi");
    await app.says("Hello.");
    await app.box(SIDEBAR, "The title");

    shell.opens(one!);
    await app.box("h2", "New session in one");
    expect((await app.field()).hasFocus).toBe(true);
    // What was typed goes along to the next one.
    await app.page.type("Look here");
    shell.opens(two!);
    await app.box("h2", "New session in two");
    expect((await app.field()).text).toBe("Look here");
    await app.box('nav[aria-label="Sessions"]');

    shell.opened = [one!];
    await app.again();
    await app.box("h2", "New session in one");
    expect(shell.opened).toEqual([]);
  }));

test("a folder that servo app opens is the first one of the app", () =>
  inApp({ hasProject: false, replies: [{ text: "Welcome." }] }, async (app) => {
    app.shell.opens(app.world.project);
    await app.click("button", "Not now");
    await app.box(FIELD);
    await app.box("h2", "New session in work");
    await app.send("Hi");
    await app.says("Welcome.");
  }));

test("the sidebar is dragged to another width, keeps it, and gets its usual one back with a double click", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    const { page } = app;
    const edge = async () => (await app.box('nav[aria-label="Sessions"]')).right;
    const drag = async (to: number) => {
      const from = { x: (await edge()) + 2, y: 400 };
      await page.drag(from, { x: from.x + (to - (await edge())) / 2, y: 410 }, { x: from.x + to - (await edge()), y: 420 });
      await app.frames(3);
    };
    const usual = await edge();
    await drag(usual + 120);
    expect(await edge()).toBe(usual + 120);
    // What is beside it begins where it ends.
    expect((await app.box("main")).left).toBe(usual + 120);
    expect(await page.run(covered)).toEqual([]);
    await drag(20);
    expect(await edge()).toBe(200);
    expect(await page.run(covered)).toEqual([]);
    await drag(900);
    expect(await edge()).toBe(480);
    await app.again();
    expect(await edge()).toBe(480);
    // The panel in the whole window begins beside it too.
    await app.click("button", "Show the side panel");
    await app.click("button", "Review in the whole window");
    await app.until("the panel is as wide as it can be", () => Math.abs(document.querySelector('aside[aria-label="Side panel"]')!.getBoundingClientRect().left - 488) < 1);
    await app.click("button", "Back to the conversation");
    await app.click("button", "Hide the side panel");
    await app.frames(30);
    await app.click("button", "Hide the sidebar");
    await app.until("it is hidden", () => document.querySelector("main")!.getBoundingClientRect().left === 0);
    await app.click("button", "Show the sidebar");
    await app.until("it is back", () => document.querySelector("main")!.getBoundingClientRect().left === 480);
    await app.frames(30);
    // In a small window it leaves room for the conversation.
    await page.size(780, 760);
    await app.until("it gives way", () => document.querySelector("main")!.getBoundingClientRect().left === 380);
    await page.size(1280, 860);
    await app.until("it is wide again", () => document.querySelector("main")!.getBoundingClientRect().left === 480);
    await page.click({ x: (await edge()) + 2, y: 400 }, 2);
    await app.until("it is as at first", (usual) => document.querySelector("main")!.getBoundingClientRect().left === usual, usual);
  }));

test("what is pinned at the bottom of the sidebar is there again after a start, and a search is not", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    await app.click(".rf-grid");
    await app.hover(".rf-pages .opt", "Usage");
    await app.click('[aria-label="Pin Usage"]');
    await app.page.press("Escape");
    await app.click(".nfind input");
    await app.page.type("zebra");
    await app.gone(SIDEBAR);
    await app.again();
    await app.box(".at-foot .at-nav", "Usage");
    await app.box(SIDEBAR);
    await app.click(".at-foot .at-nav", "Usage");
    await app.until("its page is there", () => document.querySelector(".hall, .hin, main")!.textContent!.includes("Usage"));
  }));
