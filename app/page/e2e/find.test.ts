import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { type App, inApp } from "./app";

const LONG = Array.from({ length: 300 }, (_, n) => `const value${n + 1} = ${n + 1};${n === 199 ? ` // ${"far ".repeat(60)}needle` : ""}`).join("\n") + "\n";
const PLAIN = "Some words before it.\n\n";
const FILES = {
  ".gitignore": "out/\n.env.local\n", "out/deep/made.ts": "made();\n", ".env.local": "A=1\n", ".github/ci.yml": "on: push\n",
  "src/long.ts": LONG, "src/made-up.ts": "export {};\n", "README.md": `# Hello\n\n${PLAIN.repeat(60)}The needle is here.\n`,
};
/** A project in a repository, with its files beside the conversation. */
const inFiles = (body: (app: App) => Promise<void>) =>
  inApp({ files: FILES, replies: [{ text: "A needle in the reply." }], size: [1500, 860] }, async (app) => {
    execFileSync("git", ["init"], { cwd: app.world.project, stdio: "ignore" });
    app.shell.menu("files");
    await app.box(".nd", "README.md");
    await app.box('button[aria-label="More"]');
    await body(app);
  });
const counted = (app: App) => app.page.run(() => document.querySelector<HTMLElement>(".findf .fcount")?.innerText ?? null);
const names = (app: App) => app.page.run(() => [...document.querySelectorAll<HTMLElement>(".fl:not([hidden]) .nd")].map((it) => it.innerText.trim().replace(/\n+/g, " < ")));
const flip = async (app: App) => {
  await app.click('button[aria-label="More"]');
  await app.click(".opt", "Show gitignored files");
};

test("⌘F finds text in the file that was used last, and moves nothing when it opens and closes", () =>
  inFiles(async (app) => {
    await app.send("Begin");
    // Git's own files can run commands, so the folder has to be trusted first.
    await app.click(".ask button", "Trust this folder");
    await app.says("A needle");
    await app.click(".nd", "src");
    await app.click(".nd", "long.ts");
    const top = async () => (await app.box(".cm-line", "const value1 ")).top;
    const before = await top();
    await app.hover(".cme");
    app.shell.menu("find");
    await app.box(".findf .findb");
    expect(await app.isThere(".findt")).toBe(false);
    expect(await top()).toBeCloseTo(before, 0);
    await app.page.press("Escape");
    await app.gone(".findf .findb");
    expect(await top()).toBeCloseTo(before, 0);

    app.shell.menu("find");
    await app.page.type("needle");
    await expect.poll(() => counted(app)).toBe("1 of 1");
    // It is far down, and far to the side.
    await app.frames(5);
    const [hit, text] = [await app.box(".fnw"), await app.box(".cme")];
    expect(hit.left).toBeGreaterThan(text.left);
    expect(hit.right).toBeLessThan(text.right);
    expect(hit.top).toBeGreaterThan(text.top + 40);
    expect(hit.bottom).toBeLessThan(text.bottom);
    app.shell.menu("find");
    await app.frames(3);
    await app.page.type("value29");
    await expect.poll(() => counted(app)).toBe("2 of 11");
    await app.page.press("Enter");
    await expect.poll(() => counted(app)).toBe("3 of 11");
    await app.page.press("Shift", "Enter");
    app.shell.menu("find-previous");
    await expect.poll(() => counted(app)).toBe("1 of 11");

    // It stays for the next file, and what is typed in the file is found too.
    app.shell.menu("find");
    await app.frames(3);
    await app.page.type("needle");
    await app.click(".nd", "README.md");
    await app.box(".doc p", "The needle");
    await expect.poll(() => counted(app)).toBe("1 of 1");
    await app.until("it is in view", () => {
      const it = [...document.querySelectorAll(".doc p")].at(-1)!.getBoundingClientRect();
      const box = document.querySelector(".doc")!.getBoundingClientRect();
      return it.top > box.top + 40 && it.bottom <= box.bottom;
    });
    await app.click(".nd", "made-up.ts");
    await expect.poll(() => counted(app)).toBe("Not found");
    await app.click(".cm-line", "export");
    await app.page.type("needle");
    await expect.poll(() => counted(app)).toBe("1 of 1");

    // After a click in the conversation it is that one's.
    await app.click('[role="log"] p', "A needle");
    app.shell.menu("find");
    await app.box(".findt");
  }));

test("⌘F opens the search of what is under the pointer", () =>
  inFiles(async (app) => {
    const has = (label: string) => app.until(`the keyboard is in ${label}`, (label: string) => document.activeElement?.getAttribute("aria-label") === label, label);
    await app.send("Begin");
    await app.click(".ask button", "Trust this folder");
    await app.says("A needle");
    await app.hover(".nd", "README.md");
    app.shell.menu("find");
    await has("Find a file");
    await app.hover(".doc");
    app.shell.menu("find");
    await app.until("the search of the file has the keyboard", () => !!document.activeElement?.closest(".findf"));
    // The conversation has its own, though the file was used last.
    await app.hover('[role="log"] p', "A needle");
    app.shell.menu("find");
    await app.until("the search of the conversation has the keyboard", () => !!document.activeElement?.closest(".findt"));
    await app.hover(".side1 .sech");
    app.shell.menu("find");
    await has("Search the sidebar");
    await app.click(".hgo");
    await app.hover(".hall");
    app.shell.menu("find");
    await has("Search sessions");
  }));

test("⌘F finds text in the changes", () =>
  inApp({ files: FILES, replies: [{ text: "Hello." }], size: [1500, 860] }, async (app) => {
    const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@b.c", ...args], { cwd: app.world.project, stdio: "ignore" });
    git("init");
    git("add", "README.md");
    git("commit", "-m", "first");
    await app.send("Begin");
    // Git's own files can run commands, so the folder has to be trusted first.
    await app.click(".ask button", "Trust this folder");
    await app.says("Hello.");
    await app.turnIsKept();
    writeFileSync(join(app.world.project, "src/new.ts"), LONG);
    app.shell.menu("changes");
    await app.click(".nd", "new.ts");
    await app.click(".ln [data-words]", "const value3 ");
    app.shell.menu("find");
    // The menu's word comes to the page after a moment, and what is typed before it goes elsewhere.
    await app.until("the field has the keyboard", () => !!document.activeElement?.matches("[data-find]"));
    await app.page.type("needle");
    await expect.poll(() => counted(app)).toBe("1 of 1");
    await app.until("it is in view", () => {
      const range = [...(CSS.highlights.get("file-found-now") as unknown as Set<Range> | undefined) ?? []][0];
      const it = range?.getBoundingClientRect();
      const box = document.querySelector("[data-sought]")!.getBoundingClientRect();
      return !!it && it.top > box.top + 40 && it.bottom < box.bottom && it.left > box.left && it.right < box.right;
    });
    await app.page.press("Escape");
    await app.gone(".findf .findb");
  }));

test("what Git ignores is hidden until the menu shows it, also after the next start", () =>
  inFiles(async (app) => {
    expect(await names(app)).toEqual([".github", "src", ".gitignore", "README.md"]);
    await flip(app);
    await app.box(".nd", "out");
    expect(await names(app)).toEqual([".github", "out", "src", ".env.local", ".gitignore", "README.md"]);
    await app.click(".nd", ".env.local");
    await app.box(".tmt.on", ".env.local");
    await flip(app);
    await app.gone(".nd", "out");
    await app.box(".tmt.on", ".env.local");
    await flip(app);
    await app.box(".nd", "out");
    await app.again();
    app.shell.menu("files");
    await app.box(".nd", "out");
  }));

test("a file is found by its name at the bottom of the tree", () =>
  inFiles(async (app) => {
    await app.click(".nd", "src");
    await app.box(".nd", "long.ts");
    const before = await names(app);
    await app.click('input[aria-label="Find a file"]');
    await app.page.type("made");
    // Return does nothing while the list is still that of the first letters.
    await app.until("all the letters are found", () => document.querySelector(".ffr b")?.textContent === "made");
    await expect.poll(() => names(app)).toEqual(["made-up.ts < src"]);
    await app.page.press("Enter");
    await app.box(".tmt.on.pv", "made-up.ts");
    await app.page.press("Meta", "Enter");
    await app.gone(".tmt.on.pv");
    await app.page.press("Escape");
    await app.gone(".ffr");
    expect(await names(app)).toEqual(before);
    // Hidden files are found, and those that Git ignores once they are shown.
    await app.page.type("ci.");
    await app.box(".ffr", "ci.yml");
    await app.page.press("Escape");
    await app.page.type("out made");
    await app.box(".nofi", "No file named “out made”");
    await app.click(".fl .ch", "Show gitignored files");
    await app.box(".ffr", "made.ts");
    await app.click('button[aria-label="Clear"]');
    await app.box(".nd", "out");
  }));

const PARTS = Array.from({ length: 30 }, (_, n) => `## Part ${n + 1}\n\nWords of part ${n + 1}.\n`).join("\n");
const LINKED = {
  "README.md": "---\ntitle: The guide\ntags: [limits, api]\nsite: https://example.com/guide\nowner:\n  name: Dana\n---\n\n# Read this first\n\nSee [the twentieth part](docs/long.md#part-20), [the code](src/main.ts#L2-L3), [all docs](docs/), and [the end](#the-end). Nothing is at [an address outside](../out.md).\n\n" + PARTS + "\n**The end**\n\nNot yet.\n\n## The end\n\nLast words.\n",
  "docs/long.md": `# Long\n\n[Back](../README.md)\n\n${PARTS}`, "src/main.ts": "export {};\nconst a = 1;\nconst b = 2;\n",
};

test("links in a formatted file open what they name, and its front matter opens as properties", () =>
  inApp({ files: LINKED, size: [1500, 900] }, async (app) => {
    const inView = (title: string) => app.until(`${title} is at the top`, (title: string) => {
      const box = document.querySelector(".doc")?.getBoundingClientRect();
      const it = [...document.querySelectorAll(".doc .hx")].findLast((one) => one.textContent === title)?.getBoundingClientRect();
      return !!box && !!it && it.top >= box.top && it.bottom <= box.bottom;
    }, title);
    app.shell.menu("files");
    await app.click(".nd", "README.md", 1);
    // They are folded until the owner wants them.
    await app.box(".doc .hx", "Read this first");
    expect(await app.page.run(() => document.querySelector(".fmat")!.checkVisibility())).toBe(false);
    await app.click(".fmf summary", "Properties");
    await app.box(".fmat dt", "title");
    expect(await app.page.run(() => [...document.querySelectorAll<HTMLElement>(".fmat>div")].map((it) => [...it.children].map((one) => one.textContent)))).toEqual([
      ["title", "The guide"], ["tags", "limits, api"], ["site", "https://example.com/guide"], ["owner", "name: Dana"],
    ]);
    expect(await app.page.run(() => [...document.querySelectorAll(".doc .bk")].slice(0, 2).map((it) => it.getAttribute("aria-label")))).toEqual(["Lines 1 to 7", "Lines 9 to 9"]);
    expect(await app.page.run(() => document.querySelectorAll(".doc p a").length)).toBe(4);
    // A search opens them for what it finds there.
    await app.click(".fmf summary", "Properties");
    await app.gone(".fmat dt");
    await app.hover(".doc p");
    app.shell.menu("find");
    await app.page.type("Dana");
    await app.box(".fmat pre", "name: Dana");
    await expect.poll(() => counted(app)).toBe("1 of 1");
    await app.page.press("Escape");
    await app.click(".doc a", "the end");
    await inView("The end");
    await app.page.run(() => void (document.querySelector(".doc")!.scrollTop = 0));
    await app.click(".doc a", "the twentieth part");
    await inView("Part 20");
    await app.box(".tbn", "README.md");
    await app.page.run(() => void (document.querySelector(".doc")!.scrollTop = 0));
    await app.click(".doc a", "Back");
    await app.box(".doc .hx", "Read this first");
    await app.click(".doc a", "all docs");
    await app.box(".nd", "long.md");
    await app.click(".doc a", "the code");
    await app.box(".cm-line", "const b");
  }));
