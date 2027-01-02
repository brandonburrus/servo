import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { type App, FIELD, inApp as inMacApp, wait } from "./app";

/** WebKit has the keys of Linux here, so the field has them too. */
const inApp = (setup: Parameters<typeof inMacApp>[0], does: (app: App) => Promise<void>) => inMacApp({ platform: "Linux x86_64", ...setup }, does);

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

/** Where each letter in the field that is seen begins. */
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

// Only marks that come or go move what is behind them. No last mark is typed here.
test("moves no letter sideways while more is typed", () =>
  inApp({ files: { "notes.md": "one\n" } }, async (app) => {
    const { page } = app;
    // WebKit rounds where a letter is to whole points, so it is measured at four times its size. No line wraps at this width.
    const size = 4;
    await page.run((css: string, zoom: number) => {
      document.querySelector<HTMLElement>(css)!.style.cssText += `;zoom:${zoom};position:fixed;left:10px;top:10px;width:310px;z-index:99`;
    }, FIELD, size);
    const all = [
      "AVATAR To, fi ->  yes ", "use `code now", "``a b` c", "a **bold one, two", "an *old _one", "~~no", "one, two", "snake_case a*b*c", "```rust", "/help me", "see @notes.md",
    ];
    for (const begin of ["", "# ", "- ", "1. ", "> "]) for (const words of begin ? ["AVATAR **bo"] : all) {
      await page.press("Control", "a");
      await page.press("Backspace");
      await page.type(begin);
      let before: [string, number][] = (await page.run(letters, FIELD));
      for (const key of words) {
        await page.type(key);
        const now = await page.run(letters, FIELD);
        const moved = before.flatMap(([letter, left], at) => {
          const by = (now[at]![1] - left) / size;
          return !/[\s`*]/.test(letter) && Math.abs(by) > 0.3 ? [`${letter} by ${by}`] : [];
        });
        expect(moved, `"${key}" of ${begin}${words}`).toEqual([]);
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
    await page.type("and more, with *some* `code` ");
    await page.run(() => ((window as never as { redrawn: number }).redrawn = 0));
    await page.type("and then only words that go on for a while");
    expect(await page.run(() => (window as never as { redrawn: number }).redrawn)).toBeLessThan(5);
    expect((await app.field()).text).toBe("Some words and more, with *some* `code` and then only words that go on for a while");
  }));

/** What is seen in the field: its marks that are not folded, and no text of those that are. */
const seen = (css: string) => {
  const clone = document.querySelector(css)!.cloneNode(true) as HTMLElement;
  for (const it of clone.querySelectorAll(".hid")) it.remove();
  return [...clone.querySelectorAll(".cm-line,[data-line]")].map((it) => it.textContent).join("\n");
};

test("a mark is seen only while the caret is at what it styles", () =>
  inApp({}, async (app) => {
    const { page } = app;
    const sees = (text: string, why: string) => expect.poll(() => page.run(seen, FIELD), { message: why }).toBe(text);
    await page.type("a **bold**");
    await sees("a **bold**", "right behind it");
    await page.type(" b");
    await sees("a bold b", "past it");
    expect((await app.field()).text).toBe("a **bold** b");
    await page.press("Left");
    await page.press("Left");
    await sees("a **bold** b", "back at it");
    for (let n = 0; n < 8; n += 1) await page.press("Left");
    await sees("a **bold** b", "before it");
    await page.press("Left");
    await sees("a bold b", "before that");
    // The text stays under the pointer until the button is let go.
    const word = await app.box(`${FIELD} .mb`);
    await page.click({ x: word.x, y: word.y });
    await sees("a **bold** b", "after a click on it");
    await page.press("Control", "a");
    await page.press("Backspace");
    await page.type("see `c` and [docs](https://x.y) ok");
    await sees("see c and docs ok", "code and a link");
    await app.click("button.send");
    await app.says("see `c` and [docs](https://x.y) ok");
  }));

test("lists, titles, quotes, and code look so as they are typed, and go on by themselves", () =>
  inApp({}, async (app) => {
    const { page } = app;
    const line = () => page.press("Shift", "Enter");
    const text = async () => (await app.field()).text;
    await page.type("# Title");
    expect(await page.run(seen, FIELD)).toBe("Title");
    await line();
    await page.type("- one");
    await line();
    await page.type("two");
    await line();
    await page.press("Tab");
    await page.type("in");
    expect(await text()).toBe("# Title\n- one\n- two\n  - in");
    await line();
    await page.press("Shift", "Tab");
    await line();
    expect(await text()).toBe("# Title\n- one\n- two\n  - in\n");
    await page.type("- [ ] do it");
    await app.click(".mbxb");
    expect(await text()).toMatch(/- \[x\] do it$/);
    await line();
    await line();
    await page.type("```ts");
    await line();
    await page.type("const a = 1;");
    await app.until("the code has its colors", (css) => !!document.querySelector(`${css} .cl [style*="--kk"]`), FIELD);
    await line();
    await page.type("```");
    await line();
    await page.type("> so");
    expect(await text()).toBe("# Title\n- one\n- two\n  - in\n- [x] do it\n```ts\nconst a = 1;\n```\n> so");
    // At its start, the key that deletes takes the style away first.
    await page.press("Home");
    await page.press("Backspace");
    expect(await text()).toMatch(/```\nso$/);
  }));

test("keys style what is selected, and take it back", () =>
  inApp({}, async (app) => {
    const { page } = app;
    const text = async () => (await app.field()).text;
    await page.type("one two");
    for (let n = 0; n < 3; n += 1) await page.press("Shift", "Left");
    await page.press("Control", "b");
    expect(await text()).toBe("one **two**");
    await page.press("Control", "b");
    expect(await text()).toBe("one two");
    await page.press("Control", "e");
    expect(await text()).toBe("one `two`");
    await page.press("Right");
    await page.press("Right");
    await page.type(" ");
    await page.press("Control", "i");
    await page.type("x");
    expect(await text()).toBe("one `two` *x*");
    // At the end of what is styled, the key ends the style.
    await page.press("Control", "i");
    await page.type(" y");
    expect(await text()).toBe("one `two` *x* y");
  }));

test("keys style what has only its first mark, and each line on its own", () =>
  inApp({}, async (app) => {
    const { page } = app;
    const text = async () => (await app.field()).text;
    const empty = async () => { await page.press("Control", "a"); await page.press("Backspace"); };
    const line = () => page.press("Shift", "Enter");
    await page.type("a **hello");
    await page.press("Control", "b");
    expect(await text()).toBe("a **hello**");
    await page.type(" x");
    expect(await text()).toBe("a **hello** x");
    await empty();
    await page.type("- a");
    await line();
    await page.type("b c");
    await line();
    await line();
    await page.type("d");
    await page.press("Control", "a");
    await page.press("Control", "b");
    expect(await text()).toBe("- **a**\n- **b c**\n**d**");
    await page.press("Control", "b");
    expect(await text()).toBe("- a\n- b c\nd");
  }));

test("the caret stays out of what begins a line", () =>
  inApp({}, async (app) => {
    const { page } = app;
    const text = async () => (await app.field()).text;
    await page.type("up");
    await page.press("Shift", "Enter");
    await page.type("- item");
    await page.press("Home");
    await page.press("Home");
    await page.type("x");
    expect(await text()).toBe("up\n- xitem");
    await page.press("Left");
    await page.press("Left");
    await page.type("y");
    expect(await text()).toBe("upy\n- xitem");
  }));

test("copying and cutting take nothing when nothing is selected", () =>
  inApp({}, async (app) => {
    const { page } = app;
    await page.type("one two");
    await page.press("Control", "x");
    expect((await app.field()).text).toBe("one two");
    expect(await page.run((css) => {
      const event = new ClipboardEvent("copy", { bubbles: true, cancelable: true, clipboardData: new DataTransfer() });
      document.querySelector(css)!.dispatchEvent(event);
      return event.clipboardData!.getData("text/plain");
    }, FIELD)).toBe("");
  }));

test("a card of a command keeps the lines of what was typed", () =>
  inApp({ replies: [{ text: "One." }] }, async (app) => {
    const { page } = app;
    await page.type("/goal the tests pass");
    await page.press("Shift", "Enter");
    await page.type("- with a **real** database");
    await page.press("Enter");
    await app.box(".sym .syt .ml");
    expect(await page.run(seen, ".sym .syt")).toBe("The tests pass\nwith a real database");
    const [first, second] = [await app.box(".sym .syt [data-line]"), await app.box(".sym .syt .ml")];
    expect(second.y).toBeGreaterThan(first.y + 10);
  }));

test("a sent message looks as it did in the field, and is copied as it was typed", () =>
  inApp({ replies: [{ text: "One." }] }, async (app) => {
    const { page } = app;
    await page.type("## Title **b**");
    for (const line of ["- one `c`", "two", "", "```ts", "const a = 1;", "```", "see https://x.y/z now"]) {
      await page.press("Shift", "Enter");
      await page.type(line);
    }
    const draft = await page.run(seen, FIELD);
    await page.press("Enter");
    await app.says("One.");
    expect(await page.run(seen, ".me")).toBe(draft);
    expect(draft).toBe("Title b\none c\ntwo\n\nconst a = 1;\n\nsee https://x.y/z now");
    expect(await page.run(() => {
      getSelection()!.selectAllChildren(document.querySelector(".me")!);
      return getSelection()!.toString().trim();
    })).toBe("## Title **b**\n- one `c`\n- two\n```ts\nconst a = 1;\n```\nsee https://x.y/z now");
    await app.box('.me .cl [style*="--kk"]', "const");
    await app.box(".me a", "https://x.y/z");
  }));
