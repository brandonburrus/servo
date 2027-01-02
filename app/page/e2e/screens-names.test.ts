import { expect, test } from "vitest";
import { wait } from "./app";
import { click, isLevel, open, page, texts, until } from "./screens";

/** What a reply names: files, commits, branches, and colors. Long code and tables are here too. */

const SCENE = "scene=names&github=servo&branch=given-up";
const drawn = async () => {
  await open(SCENE);
  await until("the names lead somewhere", () => document.querySelectorAll(".md button.fm").length >= 4);
};
const hover = async (css: string, nth = 0) => page.move(await page.run((css, nth) => {
  const it = document.querySelectorAll(css)[nth]!;
  it.scrollIntoView({ block: "center" });
  const box = it.getBoundingClientRect();
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}, css, nth));
const column = () => page.run(() => [...document.querySelectorAll<HTMLElement>(".tb td:nth-child(2)")].map((it) => it.innerText.trim()));

test("files, commits, and branches in a reply lead to what they name", async () => {
  await drawn();
  expect(await texts(".md button.fm")).toEqual(["limit.rs:12-28", "router.rs:20", "the guide on limits", "limits.rs"]);
  expect(await texts(".md .lkp")).toEqual(["e07b31d", "given-up", "1c9c4a4", "webhook-retries", "csv-export"]);
  expect(await texts(".md .c")).toContain("src/queue.rs");
  await isLevel("names in a reply", true);

  await hover(".md .lkp");
  await until("the card of the commit opens", () => !!document.querySelector(".lkc dl"));
  expect((await texts(".lkc"))[0]).toMatch(/^Limit each key to 100 requests a minute Sam, .* ago Changes 4 files/);
  await isLevel("the card of a commit", true);
  await hover(".md .lkp", 1);
  await until("the card of the branch opens", () => !!document.querySelector(".lkc")?.textContent?.includes("This session works on it"));
  await isLevel("the card of a branch", true);

  await click(".md .lkp", "e07b31d");
  await until("its changes are in the panel", () => document.querySelector("aside")?.textContent?.includes("Commit e07b31d") ?? false);
  await isLevel("a commit in the panel", true);
  await click(".md button.fm", "router.rs");
  await until("the file is in the panel", () => [...document.querySelectorAll("aside [title]")].some((it) => it.getAttribute("title")?.includes("src/router.rs")));
});

test("long code shows its first lines, and its button stays where it is pressed", async () => {
  await drawn();
  const lines = () => page.run(() => [...document.querySelectorAll<HTMLElement>(".cb pre>div")].filter((it) => it.offsetParent && it.closest(".cb")!.querySelector(".cbm")).length);
  const top = () => page.run(() => document.querySelector(".cb:has(.cbm)")!.getBoundingClientRect().top);
  expect(await lines()).toBe(20);
  await page.run(() => document.querySelector(".cbm")!.scrollIntoView({ block: "center" }));
  await wait(300);
  const before = await top();
  await click(".cbm", "Show 8 more lines");
  await wait(400);
  expect(await lines()).toBe(28);
  expect(Math.abs((await top()) - before)).toBeLessThan(2);
  await page.run(() => document.querySelector(".cbm")!.scrollIntoView({ block: "center" }));
  await wait(300);
  const at = () => page.run(() => document.querySelector(".cbm")!.getBoundingClientRect().top);
  const button = await at();
  await click(".cbm", "Show less");
  await wait(400);
  expect(await lines()).toBe(20);
  expect(Math.abs((await at()) - button)).toBeLessThan(2);
});

test("a table sorts by a click on a title, and is copied in two forms", async () => {
  await drawn();
  const written = await column();
  await click(".gst", "Requests");
  const up = ["870", "9,310", "12,045", "41,200"];
  expect(await column()).toEqual(up);
  await click(".gst", "Requests");
  expect(await column()).toEqual(up.toReversed());
  await isLevel("a sorted table", true);
  await hover(".tb td");
  await click(".tbc>.ib");
  await until("the menu opens", () => !!document.querySelector(".tbc .pop.on"));
  await isLevel("the menu to copy a table", true);
  await page.press("Escape");
  await until("the menu closes", () => !document.querySelector(".tbc .pop.on"));
  await click(".gst", "Requests");
  expect(await column()).toEqual(written);
});

test("copy buttons are as far from the top as from the side", async () => {
  await drawn();
  const gaps = await page.run(() => [...document.querySelectorAll(".cbb,.tbw")].map((it) => {
    const button = it.querySelector(".cbs>.ib,.tbc>.ib")!.getBoundingClientRect();
    const line = it.querySelector("pre>div,th")!.getBoundingClientRect();
    const box = it.getBoundingClientRect();
    // The line around code with a name goes through the middle of the name.
    const name = it.parentElement!.querySelector(":scope>legend")?.getBoundingClientRect();
    return { top: button.top - (name ? name.top + name.height / 2 : box.top), side: box.right - button.right, off: button.top + button.height / 2 - line.top - line.height / 2 };
  }));
  expect(gaps).toHaveLength(3);
  for (const it of gaps) {
    expect(Math.abs(it.top - it.side), JSON.stringify(it)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(it.off), JSON.stringify(it)).toBeLessThanOrEqual(1);
  }
});
