import { execFileSync } from "node:child_process";
import { readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { type App, FIELD, inApp } from "./app";
import { until } from "../test/world";

const CODE = Array.from({ length: 60 }, (_, n) => `const value${n + 1} = ${n + 1};`).join("\n") + "\n";
const FILES = { "src/deep/inner.ts": CODE, "src/main.ts": "export {};\n", "README.md": "# Hello\n\nSome words to select here.\n" };

test("the file tree has a row and an indent for each folder", () =>
  inApp({ files: FILES }, async (app) => {
    app.shell.menu("files");
    await app.click(".nd", "src");
    await app.click(".nd", "deep");
    await app.box(".nd", "inner.ts");
    // A file has no arrow, and its icon stands where a folder beside it has one.
    const left = (name: string) => app.page.run((name) => {
      const row = [...document.querySelectorAll(".nd")].find((it) => it.querySelector(".nn")?.textContent === name)!;
      return [...row.querySelectorAll("svg,img")].find((it) => it.checkVisibility())!.getBoundingClientRect().left;
    }, name);
    const [src, deep, inner, main] = [await left("src"), await left("deep"), await left("inner.ts"), await left("main.ts")];
    expect(deep).toBeGreaterThan(src + 8);
    expect(inner).toBeGreaterThan(deep + 8);
    expect(Math.abs(main - deep)).toBeLessThan(6);
    await app.click(".nd", "src");
    await app.gone(".nd", "deep");
  }));

test("the open files of a session are there again after a restart, without one that is gone", () =>
  inApp({ files: { ...FILES, "src/other.ts": CODE }, replies: [{ text: "Hello." }] }, async (app) => {
    const tabs = (...all: string[]) => expect.poll(() => tabsOf(app), { timeout: 5000 }).toEqual(all);
    // They are opened before the session begins, too.
    app.shell.menu("files");
    await app.click(".nd", "src");
    await app.click(".nd", "main.ts", 2);
    await tabs("main.ts <");
    await app.send("Hi");
    await app.says("Hello.");
    await app.click(".nd", "other.ts", 2);
    await app.click(".nd", "README.md");
    await app.click(".tbn", "other.ts");
    await tabs("main.ts", "other.ts <", "README.md?");
    await expect.poll(() => app.kept("tabs"), { timeout: 5000 }).toMatch(/README.*"at":"src.other.ts"/);
    await app.again();
    await app.says("Hello.");
    app.shell.menu("files");
    await tabs("main.ts", "other.ts <", "README.md?");
    await app.box(".cm-line", "const value2 =");
    rmSync(join(app.world.project, "src/other.ts"));
    await app.again();
    await app.says("Hello.");
    app.shell.menu("files");
    await tabs("main.ts", "README.md? <");
  }));

test("a new session leaves the side panel closed, also when it was open in one that was begun", () =>
  inApp({ files: FILES, replies: [{ text: "Hello." }] }, async (app) => {
    const isShut = () => app.page.run(() => !!document.querySelector(".slot.panel.shut"));
    await app.send("Hi");
    await app.says("Hello.");
    const begin = async () => {
      await app.hover(".wsh:not(.chh)");
      await app.click('.wsh button[aria-label^="New session in"]', undefined, 2);
      await app.box("h2", "New session in work");
    };
    await begin();
    app.shell.menu("files");
    await app.box(".nd", "README.md");
    await app.click('nav[aria-label="Sessions"] .row');
    await app.says("Hello.");
    await expect.poll(isShut).toBe(true);
    await begin();
    await app.frames(5);
    expect(await isShut()).toBe(true);
  }));

test("the file list is as wide as the owner drags it, also after a restart", () =>
  inApp({ files: FILES, size: [1500, 860] }, async (app) => {
    app.shell.menu("files");
    await app.box(".nd", "README.md");
    const width = () => app.page.run(() => document.querySelector<HTMLElement>(".flc")?.offsetWidth ?? 0);
    /** The panel opens, and the list comes with it. */
    const settled = async () => {
      let was = 0;
      await expect.poll(async () => was === (was = (await app.box(".flc")).left), { interval: 200 }).toBe(true);
    };
    await settled();
    const usual = await width();
    const pull = async (by: number) => {
      const { left, y } = await app.box(".flc");
      await app.page.drag({ x: left - 3, y }, { x: left - 3 + by / 2, y }, { x: left - 3 + by, y });
    };
    await pull(-30);
    await expect.poll(width).toBe(usual + 30);
    await pull(120);
    await expect.poll(width).toBe(120);
    await app.again();
    app.shell.menu("files");
    await app.box(".nd", "README.md");
    await settled();
    expect(await width()).toBe(120);
    const { left, y } = await app.box(".flc");
    await app.page.click({ x: left - 3, y }, 2);
    await expect.poll(width).toBe(usual);
  }));

test("lines are picked by dragging, and attached with the bar beside them", () =>
  inApp({ files: FILES }, async (app) => {
    app.shell.menu("files");
    await app.click(".nd", "src");
    await app.click(".nd", "deep");
    await app.click(".nd", "inner.ts");
    const from = await app.box(".cm-line", "const value4 =");
    const to = await app.box(".cm-line", "const value6 =");
    await app.page.drag({ x: from.left + 8, y: from.y }, { x: from.left + 60, y: to.y }, { x: to.left + 90, y: to.y });
    const bar = await app.box(".selbar");
    const away = Math.max(from.top - bar.bottom, bar.top - to.bottom, 0);
    expect(away, "from the picked lines to the bar").toBeLessThan(30);
    await app.click(".selbar button", "Attach as context");
    await app.gone(".selbar");
    await app.page.type("Why?");
    expect(await app.field()).toMatchObject({ text: expect.stringContaining("Why?"), hasFocus: true });
  }));

test("a file is edited and saves itself", () =>
  inApp({ files: FILES }, async (app) => {
    app.shell.menu("files");
    await app.click(".nd", "src");
    await app.click(".nd", "main.ts");
    await app.click(".cm-line", "export {}");
    await app.page.type("//new ");
    const file = join(app.world.project, "src/main.ts");
    await expect.poll(() => readFileSync(file, "utf8"), { timeout: 5000 }).toContain("//new ");
    expect(await app.isThere(".edn")).toBe(false);
  }));

test("changes show the lines around them, and the others on one line", () =>
  inApp({ files: FILES, replies: [{ text: "Hello." }] }, async (app) => {
    const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@b.c", ...args], { cwd: app.world.project, stdio: "ignore" });
    git("init");
    git("add", ".");
    git("commit", "-m", "first");
    await app.send("Hi");
    // Git's own files can run commands, so the folder has to be trusted first.
    await app.click(".ask button", "Trust this folder");
    await app.says("Hello.");
    await app.turnIsKept();
    writeFileSync(join(app.world.project, "src/deep/inner.ts"), CODE.replace("value40 = 40", "value40 = 41"));
    app.shell.menu("files");
    await app.box(".nd", "README.md");
    expect(await app.isThere(".nd", ".git")).toBe(false);
    app.shell.menu("changes");
    await app.box(".ln.a", "");
    for (const width of [1500, 1200]) {
      await app.page.size(width, 860);
      await app.frames(20);
      const fold = await app.box(".ln.more", "");
      expect(fold.height, "height of a fold").toBeLessThan(23);
      const words = await app.box(".ln.more .unfl > span:nth-of-type(3)");
      expect(words.height, "one line of words").toBeLessThan(23);
    }
    await app.click(".ln.more");
    await app.box(".ln", "1");
    // A file is dragged out by the shell, and the page itself drags nothing.
    expect(await app.page.run(() => {
      const row = [...document.querySelectorAll<HTMLElement>(".ndw[draggable=true]")].find((it) => it.innerText.includes("inner.ts"))!;
      return row.dispatchEvent(new DragEvent("dragstart", { bubbles: true, cancelable: true }));
    })).toBe(false);
    await until("the shell has it", () => app.shell.asked.includes(`drag ${realpathSync(app.world.project)}/src/deep/inner.ts`));
  }));

test("a new session shows what is not committed, and its first message starts with no changes", () =>
  inApp({ files: FILES, size: [1500, 860], replies: [{ text: "Hello." }, { text: "Hello again." }] }, async (app) => {
    const { project } = app.world;
    const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@b.c", ...args], { cwd: project, stdio: "ignore" });
    git("init", "--initial-branch=main");
    git("add", ".");
    git("commit", "-m", "first");
    git("branch", "other");
    writeFileSync(join(project, "src/main.ts"), "export const own = 1;\n");
    const isEmpty = () => app.until("nothing stands here", () => document.body.innerText.includes("What this session changes stands here."));
    app.shell.menu("changes");
    // Git's own files can run commands, and nobody trusted the folder.
    await isEmpty();
    await app.send("Hi");
    await app.click(".ask button", "Trust this folder");
    await app.says("Hello.");
    app.shell.menu("new");
    await app.box("h2", "New session in work");
    app.shell.menu("changes");
    await app.box(".nd", "main.ts");
    await app.box(".ln.a", "");
    await app.box('button[aria-expanded="false"]', "Uncommitted");
    // What keeps the owner from going to another branch is in view.
    await app.click('button[aria-label^="Branch "]');
    await app.click(".opt", "other");
    await app.until("it is refused", () => document.body.innerText.includes("Uncommitted changes would be stranded: src/main.ts"));
    expect(await app.isThere(".nd", "main.ts")).toBe(true);
    // A new worktree starts from the commit.
    await app.click('button[aria-label^="Branch "]');
    await app.click(".opt", "Work in a new worktree");
    await app.page.press("Escape");
    await isEmpty();
    await app.click('button[aria-label^="Branch "]');
    await app.click(".opt", "Work in a new worktree");
    await app.page.press("Escape");
    await app.box(".nd", "main.ts");
    await app.send("Hi again");
    await app.says("Hello again.");
    await app.until("the session changed nothing", () => document.body.innerText.includes("No file is different."));
  }));

test("a git pull is no change of the session, and an edit beside it is", () =>
  inApp({ files: FILES, replies: [{ text: "Hello." }] }, async (app) => {
    const { project } = app.world;
    const theirs = `${project}-theirs`;
    const git = (cwd: string, ...args: string[]) => execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@b.c", ...args], { cwd, stdio: "ignore" });
    git(project, "init", "--initial-branch=main");
    git(project, "add", ".");
    git(project, "commit", "-m", "first");
    git(project, "clone", ".", theirs);
    git(project, "remote", "add", "origin", theirs);
    await app.send("Hi");
    await app.click(".ask button", "Trust this folder");
    await app.says("Hello.");
    await app.turnIsKept();
    writeFileSync(join(theirs, "pulled.ts"), CODE);
    git(theirs, "add", ".");
    git(theirs, "commit", "-m", "theirs");
    git(project, "pull", "origin", "main");
    writeFileSync(join(project, "src/main.ts"), "export const own = 1;\n");
    app.shell.menu("changes");
    await app.box(".nd", "main.ts");
    expect(await app.isThere(".nd", "pulled.ts")).toBe(false);
  }));

test("the panel gets wider and narrower by dragging, and leaves room for the conversation", () =>
  inApp({ files: FILES, size: [1500, 860] }, async (app) => {
    await app.click("button", "Show the side panel");
    await app.frames(30);
    const panel = () => app.box('aside[aria-label="Side panel"]');
    const main = () => app.box("main");
    const grip = async () => ({ x: (await app.box(".slot.panel>.grip")).x, y: 400 });
    const before = await panel();
    let from = await grip();
    await app.page.drag(from, { x: from.x - 60, y: 400 }, { x: from.x - 120, y: 400 });
    await app.frames(30);
    expect((await panel()).width - before.width).toBeCloseTo(120, -1);
    from = await grip();
    await app.page.drag(from, { x: from.x - 300, y: 400 }, { x: 20, y: 400 });
    await app.frames(30);
    const widest = await panel();
    expect((await main()).width).toBeGreaterThanOrEqual(395);
    expect((await main()).width).toBeLessThan(430);
    from = await grip();
    await app.page.drag(from, { x: from.x + 300, y: 400 }, { x: 1490, y: 400 });
    await app.frames(30);
    expect((await panel()).width).toBeLessThan(widest.width);
    await app.click('aside[aria-label="Side panel"] button', "Hide the side panel");
    await app.box("button", "Show the side panel");
    await app.gone('aside[aria-label="Side panel"]');
  }));

/** The names of the tabs. A slanted one ends with `?`, and the chosen one with `<`. */
const tabsOf = (app: App) =>
  app.page.run(() => [...document.querySelectorAll<HTMLElement>('[aria-label="Open files"] .tmt')].map((it) =>
    `${it.innerText.trim().replace(/\s+/g, " ")}${getComputedStyle(it.querySelector(".cut")!).fontStyle === "italic" ? "?" : ""}${it.matches(".on") ? " <" : ""}`));

test("several files are open in tabs, each as it was left", () =>
  inApp({ files: { ...FILES, "src/other.ts": CODE } }, async (app) => {
    const tabs = (...all: string[]) => expect.poll(() => tabsOf(app), { timeout: 5000 }).toEqual(all);
    app.shell.menu("files");
    await tabs("README.md? <");
    await app.click(".nd", "src");
    await app.click(".nd", "main.ts");
    await tabs("main.ts? <");
    await app.click(".nd", "other.ts", 2);
    await tabs("other.ts <");
    await app.click(".cm-line", "const value2 =");
    await app.frames(10);
    const top = () => app.page.run(() => document.querySelector(".cme")!.scrollTop);
    await app.page.wheel(await app.box(".cme"), 300);
    await expect.poll(top, { timeout: 5000 }).toBeGreaterThan(200);
    await app.frames(30);
    const left = await top();
    await app.click(".nd", "main.ts");
    await tabs("other.ts", "main.ts? <");
    // Typing keeps it.
    await app.click(".cm-line", "export {}");
    await app.page.press("Home");
    await app.page.type("//new ");
    await tabs("other.ts", "main.ts <");
    await app.click(".nd", "README.md");
    await tabs("other.ts", "main.ts", "README.md? <");
    await app.click(".tbn", "other.ts");
    await tabs("other.ts <", "main.ts", "README.md?");
    await app.box(".cm-line", "const value24 =");
    expect(await top()).toBe(left);
    await app.click('button[aria-label="Close other.ts"]');
    await tabs("main.ts <", "README.md?");
    await app.box(".cm-line", "//new export");
    await app.click('button[aria-label="Close main.ts"]');
    await app.click('button[aria-label="Close README.md"]');
    await tabs();
    await app.box("p", "Choose a file.");
    await app.click(".nd", "main.ts");
    await tabs("main.ts? <");
    await app.box(".cm-line", "//new export");
  }));

test("tabs that do not fit are in a list, and the chosen one is in sight", () =>
  inApp({ files: { "a/index.ts": "a\n", "b/index.ts": "b\n", ...Object.fromEntries(Array.from({ length: 9 }, (_, n) => [`number-${n}.ts`, `${n}\n`])) } }, async (app) => {
    app.shell.menu("files");
    for (const folder of ["a", "b"]) {
      await app.click(".nd", folder);
      await app.click(".nd", "index.ts", 2);
      await app.click(".nd", folder);
    }
    await expect.poll(() => tabsOf(app), { timeout: 5000 }).toEqual(["index.ts a", "index.ts b <"]);
    expect(await app.isThere('button[aria-label="All open files"]')).toBe(false);
    for (let n = 0; n < 9; n += 1) await app.click(".nd", `number-${n}.ts`, 2);
    const inSight = (name: string) => app.until(`the tab ${name} is in sight`, (name) => {
      const row = document.querySelector('[aria-label="Open files"]')!.getBoundingClientRect();
      const tab = document.querySelector<HTMLElement>(".tmt.on")!;
      const { left, right } = tab.getBoundingClientRect();
      return tab.innerText.includes(name) && left >= row.left && right <= row.right;
    }, name);
    await inSight("number-8.ts");
    await app.click('button[aria-label="All open files"]');
    await app.click(".tall .opt", "index.ts");
    await app.gone(".tall");
    await inSight("index.ts");
    await app.click('button[aria-label="All open files"]');
    await app.page.press("Escape");
    await app.gone(".tall");
  }));

test("a file is attached with the paperclip at the end of its row, and its menu opens it elsewhere", () =>
  inApp({ files: FILES }, async (app) => {
    app.shell.menu("files");
    await app.click(".nd", "src");
    await app.box(".nd", "main.ts");
    const clip = 'button[aria-label="Attach main.ts to the message"]';
    expect(await app.isThere(clip)).toBe(false);
    const before = await app.box(".nd .nn", "main.ts");
    const row = await app.hover(".nd", "main.ts");
    const { left, right } = await app.box(clip);
    expect(left).toBeGreaterThan(row.x);
    expect(row.right - right).toBeLessThan(6);
    expect((await app.box(".nd .nn", "main.ts")).left).toBe(before.left);
    await app.click(clip);
    await app.box(`${FIELD} .fm`);
    expect((await app.field()).text).toContain("@src/main.ts");
    // It did not open the file.
    expect(await tabsOf(app)).toEqual(["README.md? <"]);
    expect(await app.isThere(".codec button", "Open in your editor")).toBe(false);
    await app.page.click(await app.box(".nd", "main.ts"), 1, 2);
    await app.click('[role="menuitem"]', "Open in your editor");
    await app.gone('[role="menu"]');
    await expect.poll(() => app.shell.asked, { timeout: 5000 }).toContain(`edit ${join(app.world.project, "src/main.ts")}`);
    await app.page.click(await app.box(".nd", "main.ts"), 1, 2);
    await app.box('[role="menu"]');
    await app.page.press("Escape");
    await app.gone('[role="menu"]');
  }));
