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
    await app.page.type("and @main");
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
