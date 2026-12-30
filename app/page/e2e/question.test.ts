import { expect, test } from "vitest";
import { type App, inApp } from "./app";

const QUESTION = 'aside[aria-label="Side question"]';
const PANEL = 'aside[aria-label="Side panel"]';
const SIDEBAR = 'button[aria-label="Group, sort and filter"]';
const replies = [{ text: "Hello." }, { text: "Because." }];
const files = { "README.md": "# Hello\n", "main.ts": "export {};\n" };

/** Where the columns are, once nothing slides any more. */
async function columns(app: App) {
  await app.frames(30);
  const [main, question] = [await app.box("main"), await app.box(QUESTION)];
  const panel = (await app.isThere(PANEL)) ? await app.box(PANEL) : null;
  return { main, panel, question, hasSide: await app.isThere(SIDEBAR) };
}
/** Open the question again, by the menu of the message field. */
const again = async (app: App) => {
  await app.click('button[aria-label="Add to the message"]');
  await app.click(".plus .opt", "Ask a side question");
};
const begin = async (app: App, hasPanel = true) => {
  await app.send("Hi");
  await app.says("Hello.");
  if (hasPanel) {
    app.shell.menu("files");
    await app.box(".nd", "main.ts");
  }
  await app.send("/btw why?");
  await app.box(`${QUESTION} p`, "Because.");
};

test("a side question stands beside the files, and both can be used", () =>
  inApp({ files, replies, size: [1600, 860] }, async (app) => {
    await begin(app);
    const { main, panel, question, hasSide } = await columns(app);
    expect(hasSide).toBe(true);
    expect(question.width).toBeCloseTo(340, 0);
    expect(question.right).toBeCloseTo(1592, 0);
    expect(question.left - panel!.right).toBeCloseTo(8, 0);
    expect(panel!.left).toBeGreaterThanOrEqual(main.right);
    expect(main.width).toBeGreaterThanOrEqual(439);
    await app.click(".nd", "main.ts");
    await app.box(".cm-line", "export {}");
    await app.box(`${QUESTION} p`, "Because.");
    await app.click(`${QUESTION} [data-hide]`);
    await app.gone(QUESTION);
    await app.frames(30);
    expect((await app.box(PANEL)).right).toBeCloseTo(1592, 0);
  }));

test("its column is dragged wider, and a double click takes that back", () =>
  inApp({ files, replies, size: [1700, 860] }, async (app) => {
    await begin(app);
    const { question } = await columns(app);
    const grip = { x: question.left, y: 400 };
    await app.page.drag(grip, { x: grip.x - 30, y: 400 }, { x: grip.x - 60, y: 400 });
    expect((await columns(app)).question.width).toBeCloseTo(400, -1);
    const wider = (await columns(app)).question.left;
    await app.page.drag({ x: wider, y: 400 }, { x: wider + 200, y: 400 }, { x: wider + 300, y: 400 });
    expect((await columns(app)).question.width).toBeCloseTo(300, 0);
    const { left } = (await columns(app)).question;
    await app.page.click({ x: left, y: 400 }, 2);
    expect((await columns(app)).question.width).toBeCloseTo(340, 0);
  }));

test("in a smaller window the sidebar steps aside, and then the question covers the panel", () =>
  inApp({ files, replies, size: [1300, 860] }, async (app) => {
    await begin(app);
    const beside = await columns(app);
    expect(beside.hasSide).toBe(false);
    expect(beside.panel!.width).toBeGreaterThanOrEqual(371);
    expect(beside.main.width).toBeGreaterThanOrEqual(439);
    expect(beside.question.left - beside.panel!.right).toBeCloseTo(8, 0);
    // The owner wants the sidebar, so the question makes room for it.
    await app.click('button[aria-label="Show the sidebar"]');
    const over = await columns(app);
    expect([over.hasSide, over.panel]).toEqual([true, null]);
    await app.click(`${QUESTION} [data-hide]`);
    await app.gone(QUESTION);
    expect(await app.isThere(SIDEBAR)).toBe(true);
    // By the next question, that is forgotten.
    await again(app);
    expect((await columns(app)).hasSide).toBe(false);
    await app.page.press("Escape");
    await app.gone(QUESTION);
    await app.box(SIDEBAR);
    await app.page.size(1100, 860);
    await again(app);
    const covers = await columns(app);
    expect([covers.hasSide, covers.panel]).toEqual([true, null]);
    expect(covers.question.left).toBeGreaterThanOrEqual(covers.main.right);
  }));

test("without the panel it stands beside the conversation, or over it in the smallest window", () =>
  inApp({ files, replies, size: [1100, 860] }, async (app) => {
    await begin(app, false);
    const beside = await columns(app);
    expect([beside.hasSide, beside.panel]).toEqual([true, null]);
    expect(beside.question.left).toBeGreaterThanOrEqual(beside.main.right);
    await app.page.size(1000, 860);
    const alone = await columns(app);
    expect(alone.hasSide).toBe(false);
    expect(alone.main.width).toBeGreaterThanOrEqual(439);
    expect(alone.question.left).toBeGreaterThanOrEqual(alone.main.right);
    await app.page.size(780, 860);
    const over = await columns(app);
    expect(over.hasSide).toBe(true);
    expect(over.question.left).toBeLessThan(over.main.right);
    await app.page.press("Escape");
    await app.gone(QUESTION);
  }));
