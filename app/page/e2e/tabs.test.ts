import { execFileSync } from "node:child_process";
import { expect, test } from "vitest";
import { type App, inApp } from "./app";

const FILES = { "README.md": "# Work\n", "a.ts": "const a = 1;\n" };
/** The tabs of the side panel, and the one in front with `<`. */
const tabs = (app: App) => app.page.run(() => [...document.querySelectorAll<HTMLElement>("aside .tabs .sg")].map((it) => `${it.title}${it.matches(".on") ? " <" : ""}`));
const are = (app: App, ...all: string[]) => expect.poll(() => tabs(app), { timeout: 5000 }).toEqual(all);

test("a new session has its files in the panel, and the + opens the other parts", () =>
  inApp({ files: FILES, size: [1500, 860] }, async (app) => {
    await app.click("button", "Show the side panel");
    await are(app, "Files <");
    const open = async (name: string) => {
      await app.click('aside button[aria-label="Open a tab"]');
      await app.click('aside .pop.on [role="menuitem"]', name);
    };
    await open("Terminal");
    await are(app, "Files", "Terminal <");
    await open("Changes");
    await are(app, "Files", "Changes <", "Terminal");
    await app.click('aside button[aria-label="Open a tab"]');
    expect(await app.page.run(() => [...document.querySelectorAll<HTMLElement>('aside .pop.on [role="menuitem"]')].map((it) => it.innerText.trim()))).not.toContain("Changes");
    await app.page.press("Escape");
    await app.click('aside button[aria-label="Close Changes"]');
    await are(app, "Files <", "Terminal");
    await app.click("aside .tabs .sg", "Terminal");
    await app.click('aside button[aria-label="Close Terminal"]');
    await are(app, "Files <");
    // What ran in it goes on, and is there when it is opened again.
    await open("Terminal");
    await app.box('aside [aria-label="Terminals"] .tmt');
    await app.click('aside button[aria-label="Close Terminal"]');
    await app.click('aside button[aria-label="Close Files"]');
    await are(app);
    await app.click(".emb button", "Files");
    await are(app, "Files <");
  }));

test("a part comes by itself once there is something in it, and not to the front", () =>
  inApp({ files: FILES, replies: [{ text: "Hello." }, { run: ["echo 2 >> a.ts"] }, { text: "Changed." }], size: [1500, 860] }, async (app) => {
    const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@b.c", ...args], { cwd: app.world.project, stdio: "ignore" });
    git("init");
    git("add", ".");
    git("commit", "-m", "first");
    await app.send("Hi");
    await app.click(".ask button", "Trust this folder");
    await app.says("Hello.");
    app.shell.menu("files");
    await are(app, "Files <");
    await app.send("Change it");
    await app.says("Changed.");
    await are(app, "Files <", "Changes");
  }));

test("the tabs keep still while the panel is dragged", () =>
  inApp({ files: FILES, size: [1500, 860] }, async (app) => {
    for (const name of ["changes", "terminal", "files"]) app.shell.menu(name);
    await are(app, "Files <", "Changes", "Terminal");
    await app.click('aside button[aria-label="Open a tab"]');
    await app.click('aside .pop.on [role="menuitem"]', "Agents");
    await are(app, "Files", "Changes", "Terminal", "Agents <");
    await app.frames(30);
    const grip = await app.box(".slot.panel>.grip");
    await app.page.run(() => {
      const own = window as never as { fits: string[] };
      own.fits = [];
      const top = document.querySelector<HTMLElement>(".ptop")!;
      new MutationObserver((all) => own.fits.push(...all.map((it) => it.oldValue!))).observe(top, { attributeFilter: ["data-fit"], attributeOldValue: true });
    });
    const at = (by: number) => ({ x: grip.x + by, y: 400 });
    await app.page.drag({ x: grip.x, y: 400 }, ...[40, 230, 100, 230, 60, 200, 20].map(at), at(0));
    // Names go once, and come back once it is let go. Nothing else is tried out in between.
    expect(await app.page.run(() => (window as never as { fits: string[] }).fits)).toEqual(["0", "1"]);
  }));

test("one click on the + of a project opens its menu, and two begin a plain session", () =>
  inApp({ files: FILES, replies: [{ text: "Hello." }] }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    const plus = '.wsh button[aria-label^="New session in"]';
    await app.hover(".wsh:not(.chh)");
    await app.click(plus);
    await app.box('[role="menu"][aria-label="New session"] .opt', "A branch");
    expect(await app.isThere("h2", "New session in work")).toBe(false);
    // Much later the same place only closes the menu.
    await app.frames(45);
    await app.page.click(await app.box(plus));
    await app.gone('[role="menu"]');
    expect(await app.isThere("h2", "New session in work")).toBe(false);
    await app.page.move({ x: 700, y: 300 });
    await app.hover(".wsh:not(.chh)");
    await app.click(plus, undefined, 2);
    await app.box("h2", "New session in work");
    await app.gone('[role="menu"]');
    await app.click('nav[aria-label="Sessions"] .row');
    await app.says("Hello.");
    await app.hover(".wsh:not(.chh)");
    await app.click(plus);
    await app.click('[role="menu"] .opt', "New Session");
    await app.box("h2", "New session in work");
  }));
