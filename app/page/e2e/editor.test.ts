import { expect, test } from "vitest";
import { type App, FIELD, inAppWithKeys as inApp, wait } from "./app";

/** The large message field, and the sessions that a message names. */
const LARGE = ".ppage .mdin";
const textOf = (app: App, css = LARGE) => app.page.run((css) => {
  const it = document.querySelector<HTMLElement>(css);
  return it ? [...it.querySelectorAll(".cm-line")].map((line) => line.textContent).join("\n") : null;
}, css);
const isLarge = (app: App) => app.until("the large field has the keyboard", (css) => document.activeElement === document.querySelector(css), LARGE);
const isSmall = (app: App) => app.until("the small field has the keyboard", (css) => !document.querySelector(".ppage") && document.activeElement === document.querySelector(css), FIELD);
const lines = async ({ page }: App, ...all: string[]) => {
  for (const [n, it] of all.entries()) {
    if (n) await page.press("Shift", "Enter");
    await page.type(it);
  }
};

test("grows from three lines on, and both sizes have the same text, caret, and steps to undo", () =>
  inApp({}, async (app) => {
    const { page } = app;
    await lines(app, "one", "two");
    await wait(300);
    expect(await app.isThere(".widen")).toBe(false);
    await wait(700);
    await page.press("Shift", "Enter");
    await page.type("three");
    await page.press("ArrowLeft");
    await app.click(".widen");
    await isLarge(app);
    await wait(750);
    await page.type("X");
    expect(await textOf(app)).toBe("one\ntwo\nthreXe");
    // Enter is a new line here.
    await page.press("Enter");
    expect(await textOf(app)).toBe("one\ntwo\nthreX\ne");
    await page.press("Escape");
    await isSmall(app);
    expect((await app.field()).text).toBe("one\ntwo\nthreX\ne");
    // Steps of the large field, and then one from before it.
    for (let n = 0; n < 6 && (await app.field()).text !== "one\ntwo"; n += 1) app.shell.menu("undo"), await wait(80);
    expect((await app.field()).text).toBe("one\ntwo");
    await page.press("Shift", "Meta", "e");
    await isLarge(app);
    app.shell.menu("redo");
    await app.until("it is there again", (css) => document.querySelector(css)!.textContent!.includes("three"), LARGE);
  }));

test("formats with its buttons, fills in a table, and sends it all as Markdown", () =>
  inApp({ replies: [{ text: "Done." }] }, async (app) => {
    const { page } = app;
    await page.press("Shift", "Meta", "e");
    await isLarge(app);
    await app.click('.ppage [data-of="strong"]');
    await page.type("must");
    await app.click('.ppage [data-of="strong"]');
    await page.type(" ");
    await app.click('.ppage [data-of="underlined"]');
    await page.type("stay");
    await app.click('.ppage [data-of="underlined"]');
    await page.press("Enter");
    await app.click('.ppage [data-of="bullets"]');
    await page.type("item");
    await page.press("Enter");
    await page.press("Enter");
    await app.click(".ppst");
    await app.click(".ppo", "Table");
    await app.until("a cell has the keyboard", () => document.activeElement?.tagName === "TD");
    await page.type("a|b");
    await page.press("Tab");
    await page.type("yes");
    await page.press("Meta", "Enter");
    await wait(200);
    // A table has the keys that are pressed in it.
    expect(await app.isThere(".ppage")).toBe(true);
    await page.press("Escape");
    await page.press("Meta", "Enter");
    await app.says("Done.");
    await isSmall(app);
    expect(app.world.requests().at(-1)).toContain("**must** <u>stay</u>\\n- item\\n");
    expect(app.world.requests().at(-1)).toContain("| a b    | yes  |");
    expect(await page.run(() => {
      const it = document.querySelector(".me .mtb")!;
      return [...it.querySelectorAll<HTMLElement>("[role=columnheader],[role=cell]")].slice(0, 5).map((one) => one.innerText.replace(/\|/g, "").trim());
    })).toEqual(["Option", "Good", "Bad", "a b", "yes"]);
    expect(await app.isThere(".me .mu", "stay")).toBe(true);
  }));

test("names another session after an &, which its model is told and a click opens", () =>
  inApp({ replies: [{ text: "First." }, { text: "Second." }] }, async (app) => {
    const { page } = app;
    await app.send("Begin");
    await app.says("First.");
    await app.box(".row", "The title");
    app.shell.menu("new");
    await app.until("it is a new one", () => !document.querySelector(".me"));
    await page.type("Ask &");
    await app.box(".lst.open .lrow", "The title");
    await page.type("tit");
    await page.press("Enter");
    await page.type("and &nobody");
    await app.box(`${FIELD} .fses`, "The title");
    expect(await textOf(app, FIELD)).toBe('Ask &"The title" and &nobody');
    await page.press("Enter");
    await app.says("Second.");
    expect(app.world.requests().filter((it) => it.includes("Ask &")).at(-1)).toMatch(/names these sessions:\\n- &\\"The title\\" is session 0/);
    await app.click(".me .fses", "The title");
    await app.says("First.");
  }));
