import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { FIELD, inApp, wait } from "./app";

/** The message field, whose typing WebKit does in its own way. */
test("is as before once all that was typed is gone", () =>
  inApp({}, async (app) => {
    const { page } = app;
    const empty = await app.field();
    expect(empty).toMatchObject({ text: "", hasFocus: true });
    expect(empty.hint).not.toBe("");
    const all = async (...last: string[]) => {
      await page.press("Control", "a");
      await page.press(...last);
    };
    const ways: [name: string, typed: string, clear: () => Promise<void>][] = [
      ["one letter at a time", "hi", async () => { for (let n = 0; n < 3; n += 1) await page.press("Backspace"); }],
      ["all of it", "two words", () => all("Backspace")],
      ["word by word", "two words", async () => { for (let n = 0; n < 3; n += 1) await page.press("Control", "Backspace"); }],
      ["with a style", "**bold** `code`", () => all("Backspace")],
      ["cut", "gone", () => all("Control", "x")],
    ];
    for (const [name, typed, clear] of ways) {
      await page.type(typed);
      expect((await app.field()).text, name).toBe(typed);
      await clear();
      const { text, height, hint } = await app.field();
      expect({ text, height, hasHint: hint !== "" }, name).toEqual({ text: "", height: empty.height, hasHint: true });
    }
    await page.type("one");
    await page.press("Shift", "Enter");
    await page.type("two");
    const two = await app.field();
    expect(two.text).toBe("one\ntwo");
    expect(two.height).toBeGreaterThan(empty.height);
    await all("Backspace");
    expect((await app.field()).height).toBe(empty.height);
  }));

test("takes back and repeats what was typed, from the menu", () =>
  inApp({}, async (app) => {
    await app.page.type("first");
    // What is typed quickly is one step.
    await wait(750);
    await app.page.press("Control", "a");
    await app.page.press("Backspace");
    expect((await app.field()).text).toBe("");
    app.shell.menu("undo");
    await app.until("it is back", (css) => document.querySelector<HTMLElement>(css)!.innerText.trim() === "first", FIELD);
    app.shell.menu("redo");
    await app.until("it is gone again", (css) => document.querySelector<HTMLElement>(css)!.innerText.trim() === "", FIELD);
  }));

test("names a file from the list, by key and by click", () =>
  inApp({ files: { "notes.md": "one\n", "src/main.ts": "two\n" } }, async (app) => {
    await app.page.type("Read @not");
    await app.box(".lst.open .lrow", "notes.md");
    await app.page.press("Enter");
    await app.gone(".lst.open .lrow");
    expect((await app.field()).text).toMatch(/^Read @notes\.md\s?$/);
    // It turns into its icon and name once it is read.
    await app.box(`${FIELD} .fm`);
    await app.page.type("and @main");
    // The list for fewer letters is longer, and its rows move when this one comes.
    await app.until("only one is left", () => document.querySelectorAll(".lst.open .lrow").length === 1);
    await app.click(".lst.open .lrow", "main.ts");
    expect(await app.field()).toMatchObject({ text: expect.stringMatching(/^Read @notes\.md and @src\/main\.ts\s?$/), hasFocus: true });
    await app.page.type("now");
    expect((await app.field()).text).toMatch(/now$/);
  }));

test("keeps a draft until the app is opened again", () =>
  inApp({}, async (app) => {
    await app.page.type("not sent yet");
    await expect.poll(() => app.kept("drafts"), { timeout: 5000 }).toContain("not sent yet");
    await app.again();
    await app.until("the draft is back", (css) => document.querySelector<HTMLElement>(css)!.innerText.trim() === "not sent yet", FIELD);
  }));

/** Where each letter in the field begins. */
const letters = (css: string) => {
  const walk = document.createTreeWalker(document.querySelector(css)!, NodeFilter.SHOW_TEXT);
  const found: [letter: string, left: number][] = [];
  for (let it = walk.nextNode() as Text | null; it; it = walk.nextNode() as Text | null)
    for (let at = 0; at < it.length; at += 1) {
      const range = document.createRange();
      range.setStart(it, at);
      range.setEnd(it, at + 1);
      found.push([it.data[at]!, range.getBoundingClientRect().left]);
    }
  return found;
};

test("moves no letter sideways while more is typed", () =>
  inApp({ files: { "notes.md": "one\n" } }, async (app) => {
    const { page } = app;
    // WebKit rounds where a letter is to whole points, so it is measured at four times its size. No line wraps at this width.
    const size = 4;
    await page.run((css: string, zoom: number) => {
      document.querySelector<HTMLElement>(css)!.style.cssText += `;zoom:${zoom};position:fixed;left:10px;top:10px;width:310px;z-index:99`;
    }, FIELD, size);
    const all = [
      "AVATAR To, fi ->  yes ", "use `code` now", "``a b`` c", "a **bold** one", "an *old* _one_", "***both*** ~~no~~", "# Title **b**", "## _x_ `d` e",
      "1. one", "- two", "> three", "```rust", "a*b snake_case", "/help me", "see @notes.md",
    ];
    for (const words of all) {
      await page.press("Control", "a");
      await page.press("Backspace");
      let before: [string, number][] = [];
      for (const key of words) {
        await page.type(key);
        const now = await page.run(letters, FIELD);
        const moved = before.flatMap(([letter, left], at) => {
          const by = (now[at]![1] - left) / size;
          return letter.trim() && Math.abs(by) > 0.3 ? [`${letter} by ${by}`] : [];
        });
        expect(moved, `"${key}" of ${words}`).toEqual([]);
        before = now;
      }
    }
  }));

test("the arrows go through what was sent before, as in the terminal, and back to what was typed", () =>
  inApp({ replies: [{ text: "One." }, { text: "Two." }] }, async (app) => {
    const { page } = app;
    const shows = (text: string) => expect.poll(async () => (await app.field()).text).toBe(text);
    // The terminal keeps its prompts in the same file.
    writeFileSync(join(app.world.home, ".servo/history"), "from the terminal\n");
    await app.send("first");
    await app.says("One.");
    await page.type("second");
    await page.press("Shift", "Enter");
    await page.type("of two lines");
    await page.press("Enter");
    await app.says("Two.");
    await page.type("a draft");
    await page.press("Up");
    await shows("second\nof two lines");
    // The caret is at its end, so it goes up in the prompt first.
    await page.press("Up");
    await shows("second\nof two lines");
    await page.press("Up");
    await shows("first");
    await page.press("Up");
    await shows("from the terminal");
    await page.press("Up");
    await shows("from the terminal");
    for (const text of ["first", "second\nof two lines", "a draft", "a draft"]) {
      await page.press("Down");
      await shows(text);
    }
    await page.type(" goes on");
    await shows("a draft goes on");

    // It is written down for the next time, and a new session has it too.
    await page.press("Control", "a");
    await page.press("Backspace");
    await app.again();
    await page.press("Up");
    await shows("second\nof two lines");
  }));

test("the arrows go through the lines of a long text first", () =>
  inApp({ replies: [{ text: "One." }] }, async (app) => {
    const { page } = app;
    const long = "words that wrap ".repeat(14).trim();
    await app.send(long);
    await app.says("One.");
    await page.type(`${long} again`);
    await page.press("Up");
    expect((await app.field()).text).toBe(`${long} again`);
    await page.press("Up");
    await page.press("Up");
    await expect.poll(async () => (await app.field()).text).toBe(long);
  }));

test("typing leaves what is there as it is", () =>
  inApp({}, async (app) => {
    const { page } = app;
    await page.type("Some words ");
    await page.run((css) => {
      const own = window as never as { redrawn: number };
      own.redrawn = 0;
      new MutationObserver((all) => { for (const it of all) own.redrawn += it.addedNodes.length + it.removedNodes.length; }).observe(document.querySelector(css)!, { childList: true, subtree: true });
    }, FIELD);
    await page.type("and more, with *some* `code`");
    await page.run(() => ((window as never as { redrawn: number }).redrawn = 0));
    await page.type(" and then only words that go on for a while");
    // The first letter gets a place of its own behind the code.
    expect(await page.run(() => (window as never as { redrawn: number }).redrawn)).toBeLessThan(5);
    expect((await app.field()).text).toBe("Some words and more, with *some* `code` and then only words that go on for a while");
  }));
