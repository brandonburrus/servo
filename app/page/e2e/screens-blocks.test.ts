import { expect, test } from "vitest";
import { wait } from "./app";
import { click as press, isLevel, open, page, until } from "./screens";

/** What replies hold beside words: data, formulas, changes, commands, traces, tables, drawings, calls, and folders. */
const drawn = async () => {
  await open("scene=data&github=servo");
  await until("the last reply is there", () => !!document.querySelector(".trw") && !!document.querySelector(".katex"));
};
const click = (css: string, text = "") =>
  page.run((css: string, text: string) => [...document.querySelectorAll<HTMLElement>(css)].find((it) => it.textContent!.includes(text) || it.ariaLabel?.includes(text))!.click(), css, text);

test("each block is level, and its buttons stand where those of others do", async () => {
  await drawn();
  await isLevel("special blocks of code", true);
  const gaps = await page.run(() => [...document.querySelectorAll(".cbb")].map((it) => {
    const button = [...it.querySelectorAll(":scope>.cbs>.ib")].at(-1)!.getBoundingClientRect();
    const name = it.parentElement!.querySelector(":scope>legend")!.getBoundingClientRect();
    return Math.abs(button.top - name.top - name.height / 2 - (it.getBoundingClientRect().right - button.right));
  }));
  expect(gaps.length).toBeGreaterThan(5);
  expect(Math.max(...gaps)).toBeLessThanOrEqual(1.5);
});

test("JSON opens and closes at an arrow right before each key", async () => {
  await drawn();
  const rows = () => page.run(() => [...document.querySelector(".dat")!.querySelectorAll<HTMLElement>(".dln")].filter((it) => it.offsetHeight).length);
  const before = await rows();
  const gaps = await page.run(() => [...document.querySelectorAll(".dat .dar")].filter((it) => (it as HTMLElement).offsetHeight).map((it) => {
    const range = document.createRange();
    const text = document.createTreeWalker(it.parentElement!, NodeFilter.SHOW_TEXT);
    while (text.nextNode()) if (text.currentNode.textContent!.trim()) break;
    range.setStart(text.currentNode, text.currentNode.textContent!.search(/\S/));
    range.setEnd(text.currentNode, text.currentNode.textContent!.length);
    return range.getBoundingClientRect().left - it.getBoundingClientRect().right;
  }));
  for (const it of gaps) expect(Math.abs(it - 1), gaps.join()).toBeLessThan(1.5);
  await click(".dat .dar", "3 items");
  expect(await rows()).toBeGreaterThan(before);
  await click(".dat .dar");
  expect(await rows()).toBe(1);
});

test("a formula is drawn with the letters of its own font", async () => {
  await drawn();
  await until("the letters are there", () => document.fonts.check("16px KaTeX_Main"));
  const it = await page.run(() => ({ blocks: document.querySelectorAll(".fml .katex-html").length, within: document.querySelectorAll(".fmi .katex-html").length, wrong: document.querySelectorAll(".katex-error").length }));
  expect(it.blocks).toBe(2);
  expect(it.within).toBeGreaterThan(3);
  expect(it.wrong).toBe(0);
  expect(await page.run(() => [...document.querySelectorAll(".md p")].some((it) => it.textContent!.includes("$5 or $10 a month")))).toBe(true);
});

test("calls in libraries are one row until it is pressed", async () => {
  await drawn();
  const shown = () => page.run(() => [...document.querySelectorAll<HTMLElement>(".trc .cdl")].filter((it) => it.offsetHeight && it.textContent!.includes("site-packages")).length);
  expect(await shown()).toBe(0);
  await click(".trc .dsay", "3 calls in libraries");
  expect(await shown()).toBe(3);
});

test("a folder closes, and a file of the project is a link", async () => {
  await drawn();
  await until("Servo said which files there are", () => !!document.querySelector(".trb.tri"));
  expect(await page.run(() => [...document.querySelectorAll(".trb.tri")].map((it) => it.textContent))).toContain("limit.rs");
  await click(".trb", "src");
  expect(await page.run(() => [...document.querySelectorAll<HTMLElement>(".trw")].filter((it) => it.offsetHeight).map((it) => it.textContent))).not.toContain("main.rs");
});

test("the output of a command that the owner ran scrolls", async () => {
  await open("scene=ran");
  const at = () => page.run(() => {
    const it = [...document.querySelectorAll(".shl .scroll")].at(-1)!;
    const { x, y, width, height } = it.getBoundingClientRect();
    return { top: it.scrollTop, left: it.scrollHeight - it.clientHeight - it.scrollTop, x: x + width / 2, y: y + height / 2 };
  });
  const before = await at();
  expect(before.left, "it shows its end").toBeLessThan(2);
  expect(before.top).toBeGreaterThan(60);
  await page.wheel(before, -60);
  await wait(300);
  expect((await at()).top).toBeLessThan(before.top);
});

test("what the sandbox refused is one line, which opens by a click", async () => {
  await open("scene=ran");
  await isLevel("commands of the owner", true);
  const height = () => page.run(() => document.querySelector<HTMLElement>(".shfo .grow")!.offsetHeight);
  expect(await height()).toBe(0);
  await press(".shfo button");
  await until("it is open", () => document.querySelector<HTMLElement>(".shfo .grow")!.offsetHeight > 30);
  await press(".shfo button");
  await until("it is closed", () => !document.querySelector<HTMLElement>(".shfo .grow")!.offsetHeight);
});
