import { expect, test } from "vitest";
import { type App, FIELD, inApp } from "./app";

const FILES = { "a.ts": "const a = 1;\n", "b.ts": "const b = 2;\n" };
const closes = (app: App) => app.shell.asked.filter((it) => it.includes("close_window")).length;
const inFront = (app: App, css: string) => app.page.run((css) => document.querySelector<HTMLElement>(css)?.innerText.trim() ?? "", css);
const focused = (app: App) => app.page.run(() => document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.tagName);
const title = '.side1 [data-id][aria-current="true"]';
/** Two sessions, the second in view. */
const two = async (app: App) => {
  await app.send("First");
  await app.says("One.");
  app.shell.menu("new");
  await app.gone('[role="log"] .px');
  await app.send("Second");
  await app.says("Two.");
  await app.until("both are listed", () => document.querySelectorAll(".side1 .row").length === 2);
};

test("⌘W closes the tab in use, then that of the panel, and the window from the conversation", () =>
  inApp({ files: FILES, size: [1500, 860] }, async (app) => {
    app.shell.menu("files");
    for (const name of ["a.ts", "b.ts"]) {
      await app.click(".nd", name);
      await app.page.press("Meta", "Enter");
      await app.click(".nd", name);
    }
    const open = () => app.page.run(() => document.querySelectorAll("aside .tabrow .tmt").length);
    const before = await open();
    expect(before).toBeGreaterThan(0);
    app.shell.menu("close-tab");
    await expect.poll(open).toBe(before - 1);
    for (let left = before - 1; left > 0; left -= 1) app.shell.menu("close-tab");
    await expect.poll(open).toBe(0);
    app.shell.menu("close-tab");
    await app.gone("aside .tabs .sg");
    expect(closes(app)).toBe(0);
    await app.click(FIELD);
    app.shell.menu("close-tab");
    await expect.poll(() => closes(app)).toBe(1);
  }));

test("⌃Tab goes through the tabs of the panel, around its ends", () =>
  inApp({ files: FILES, size: [1500, 860] }, async (app) => {
    for (const name of ["changes", "files"]) app.shell.menu(name);
    await app.box("aside .tabs .sg.on", "Files");
    await app.click(FIELD);
    const at = () => inFront(app, "aside .tabs .sg.on");
    app.shell.menu("next-tab");
    await expect.poll(at).toBe("Changes");
    app.shell.menu("next-tab");
    await expect.poll(at).toBe("Files");
    app.shell.menu("previous-tab");
    await expect.poll(at).toBe("Changes");
  }));

test("the sessions of the sidebar are next to each other for the keyboard, which renames and archives them", () =>
  inApp({ replies: [{ text: "One." }, { text: "Two." }] }, async (app) => {
    await two(app);
    /** Where the one in view stands in the list. */
    const at = () => app.page.run((css) => [...document.querySelectorAll(".side1 .row")].sort((a, b) => a.getBoundingClientRect().top - b.getBoundingClientRect().top).findIndex((it) => it.matches(css)), title);
    for (const [key, index] of [["previous-session", 0], ["previous-session", 0], ["next-session", 1], ["next-session", 1]] as const) {
      app.shell.menu(key);
      await app.frames(5);
      await expect.poll(at).toBe(index);
    }
    // What was typed in one is marked there while another is in view.
    const marked = () => app.page.run(() => document.querySelectorAll('.side1 .row[aria-label*="Unsent message"][aria-current="false"]').length);
    await app.click(FIELD);
    await app.page.type("Not yet");
    expect(await marked()).toBe(0);
    app.shell.menu("previous-session");
    await expect.poll(marked).toBe(1);
    app.shell.menu("next-session");
    await expect.poll(async () => (await app.field()).text).toBe("Not yet");

    // The list keeps the keyboard, and Return renames the one in view.
    const toRow = () => app.page.run((css) => document.querySelector<HTMLElement>(css)!.focus(), title);
    await app.page.press("Shift", "Tab");
    await toRow();
    await app.page.press("Up");
    await expect.poll(at).toBe(0);
    await app.frames(10);
    expect(await app.page.run((css) => document.activeElement!.matches(css), title)).toBe(true);
    await app.page.press("Enter");
    await expect.poll(() => focused(app)).toBe("Name of the session");
    await app.page.type("Better name");
    await app.page.press("Enter");
    await app.box(".side1 .row", "Better name");
    await toRow();
    await app.page.press("Meta", "Backspace");
    await app.box(".toast", "Archived “Better name”");
    await app.click(".toast button", "Undo");
    await app.box(".side1 .row", "Better name");
  }));

test("a double click on the name of a project renames it, and the conversation stays", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    await app.page.run(() => {
      const it = [...document.querySelectorAll(".wsn")].at(-1)!;
      for (const detail of [1, 2]) it.dispatchEvent(new MouseEvent("click", { bubbles: true, detail }));
      it.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, detail: 2 }));
    });
    await expect.poll(() => focused(app)).toBe("Name of the project");
    await app.box('[role="log"] .px', "Hello.");
  }));

test("a menu goes to what is typed, and to its ends", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    await app.click(".under button, .dock button", "All");
    const at = () => app.page.run(() => (document.activeElement as HTMLElement).innerText.split("\n")[0]);
    await app.page.type("m");
    expect(await at()).toBe("Manual");
    await app.page.press("Home");
    expect(await at()).toBe("All");
    await app.page.press("End");
    expect(await at()).toBe("Manual");
  }));

test("a message and the end of its turn say when that was, to whoever points at them", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    await app.box(".fin time");
    expect(await app.page.run(() => [".mact time", ".fin time"].map((css) => document.querySelector(css)!.textContent))).toEqual([
      expect.stringMatching(/^\d{1,2}:\d\d [AP]M$/u), expect.stringMatching(/^ at \d{1,2}:\d\d [AP]M$/u),
    ]);
    // All of it is of today, which needs no line.
    expect(await app.isThere(".day")).toBe(false);
  }));

test("Escape in the side panel is not for the card, and the arrows stay in the list when a session asks", () =>
  inApp({ files: FILES, mode: "manual", size: [1500, 860], replies: [{ text: "One." }, { run: ["touch made.txt"] }, { text: "Not made." }] }, async (app) => {
    await app.send("First");
    await app.says("One.");
    app.shell.menu("new");
    await app.gone('[role="log"] .px');
    await app.send("Make a file");
    await app.box(".ask .cmdp");
    app.shell.menu("files");
    await app.click(".nd", "a.ts");
    await app.click("aside .tabs");
    await app.page.press("Escape");
    await app.frames(10);
    await app.box(".ask .cmdp");

    app.shell.menu("next-session");
    await app.gone(".ask");
    await app.page.press("Shift", "Tab");
    await app.page.run((css) => document.querySelector<HTMLElement>(css)!.focus(), title);
    await app.page.press("Up");
    await app.frames(10);
    await app.box(".ask .cmdp");
    expect(await app.page.run(() => !!document.activeElement?.closest(".side1"))).toBe(true);
  }));

test("the search opens that of the conversation", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    app.shell.menu("search");
    await app.box(".pal");
    await app.page.type("conversation find");
    await app.box(".hit.on", "Find in the conversation");
    await app.page.press("Enter");
    await app.gone(".pal");
    await app.box("main [data-find]");
  }));
