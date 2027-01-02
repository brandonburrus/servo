import { expect, test } from "vitest";
import { type App, FIELD, inApp } from "./app";
import { covered } from "./level";

const RIGHT = { left: [], right: ["minimize", "maximize", "close"] };
const OWN = '[aria-label="Window"] button';
const asks = (app: App, what: string) => expect.poll(() => app.shell.asked).toContain(what);

test("on Linux the page draws the window's buttons, and leaves them their room", () =>
  inApp({ buttons: RIGHT, replies: [{ text: "Hello." }], files: { "a.md": "# A\n" } }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    for (const [name, press] of [["Minimize", "minimize"], ["Maximize", "maximize"]] as const) {
      await app.click(OWN, name);
      await asks(app, `window_press ${press}`);
    }
    // The field keeps the keyboard.
    expect(await app.page.run((css) => document.activeElement?.matches(css), FIELD)).toBe(true);
    app.shell.emit("maximized", true);
    await app.box(OWN, "Restore");
    for (const menu of ["files", "panel", "sidebar"]) {
      app.shell.menu(menu);
      await app.frames(40);
      expect(await app.page.run(covered), menu).toEqual([]);
    }
    await app.page.size(780, 760);
    await app.frames(25);
    expect(await app.page.run(covered), "small").toEqual([]);
    app.shell.emit("full", true);
    await app.gone(OWN);
  }));

test("a desktop with its buttons on the left has them there", () =>
  inApp({ buttons: { left: ["close", "minimize"], right: [] } }, async (app) => {
    const [close, side] = [await app.box(OWN, "Close"), await app.box('[aria-label="Hide the sidebar"]')];
    expect(close.left).toBeLessThan(40);
    expect(side.left).toBeGreaterThan(close.left + 60);
    app.shell.menu("sidebar");
    await app.frames(40);
    expect(await app.page.run(covered)).toEqual([]);
  }));

test("without menus the page has the keys, and a terminal keeps those that are for the shell", () =>
  inApp({ buttons: RIGHT }, async (app) => {
    const { page } = app;
    await page.press("Control", "k");
    await app.box('[aria-label="Search everything"]');
    await page.press("Escape");
    await page.press("Control", ",");
    await asks(app, "open_settings");
    await page.press("Control", "`");
    await app.box(".tscr");
    await expect.poll(() => app.shell.printed.join("")).toContain("$ ");
    await app.frames(5);
    // The shell takes a word back, and the window stays.
    await page.type("echo no");
    await page.press("Control", "w");
    await page.type("y$((40+2))");
    await page.press("Enter");
    await expect.poll(() => app.shell.printed.join("")).toContain("y42");
    expect(app.shell.asked.join()).not.toContain("close");
    await page.press("Control", "`");
    await app.gone(".tscr");
    await page.press("Control", "w");
    await asks(app, "window_press close");
  }));

test("closing the window asks only when a terminal still runs something", () =>
  inApp({ buttons: RIGHT }, async (app) => {
    await app.page.press("Control", "`");
    await expect.poll(() => app.shell.printed.join("")).toContain("$ ");
    // The keyboard is in it once the page has drawn the prompt.
    await app.frames(3);
    await app.page.type("sleep 50");
    await app.page.press("Enter");
    await app.box('[aria-label="Something runs in it"]');
    app.shell.menu("close");
    await app.box("dialog.quit h2", "A command in a terminal still runs");
    expect(app.shell.asked).not.toContain("quit");
    await app.click("dialog.quit button", "Stop and Quit");
    await asks(app, "quit");
  }));
