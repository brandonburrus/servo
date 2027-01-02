import { expect, test } from "vitest";
import { click, isLevel, open, page, until, tab, showPanel } from "./screens";

const side = async (name: string) => {
  await showPanel();
  await tab(name);
};

test("widgets in the window, where it is wide and where it is narrow", async () => {
  for (const name of ["line", "places", "many"]) {
    await open(`scene=thought&widgets=${name}`);
    await until("a line is there", () => !!document.querySelector(".wgb"));
    await isLevel(`widgets=${name}`);
  }
  await page.size(780, 700);
  for (const name of ["places", "many"]) {
    await open(`scene=thought&widgets=${name}`);
    await isLevel(`widgets=${name} in a narrow window`);
    // What does not fit is cut, and never wider than the message field.
    expect(await page.run(() => [...document.querySelectorAll(".wgb")].filter((it) => it.getBoundingClientRect().right > innerWidth || it.scrollWidth > it.clientWidth + 1).length)).toBe(0);
  }
  await page.size(1440, 900);
});

test("the lines of widgets are quiet while a question is open", async () => {
  await open("scene=asking&widgets=line");
  await until("they are", () => document.querySelectorAll(".wgq").length > 0 && !document.querySelector(".wgb button"));
  await isLevel("quiet widgets");
});

test("the page of a widget in the side panel", async () => {
  await open("scene=thought&widgets=line");
  await side("Last turn");
  await until("its rows are there", () => document.querySelectorAll(".wgf").length > 1);
  await isLevel("the page of a widget");
});

test("the question before a widget is on, with its program, and once more after a change", async () => {
  for (const name of ["ask", "program", "again"]) {
    await open(`scene=thought&widgets=${name}`);
    await until("the question is there", () => !!document.querySelector(".askb"));
    await isLevel(`widgets=${name}`);
  }
  // The side panel leaves less room, and the card grows with what wraps in it.
  for (const isOpen of [true, false]) {
    await click('[aria-label*="the side panel"]');
    await isLevel(`widgets=again with the panel ${isOpen ? "open" : "shut"}`);
  }
  // Where there is little room, the button of its kind stays at the right end.
  await page.size(780, 900);
  await isLevel("widgets=again in a narrow window");
  const ends = await page.run(() => [".askb", ".askb .wgas button:last-child"].map((css) => document.querySelector(css)!.getBoundingClientRect().right));
  expect(Math.abs(ends[0]! - ends[1]!)).toBeLessThan(20);
  await page.size(1440, 900);
});

test("widgets in the settings, and what is asked there", async () => {
  await open("settings=widgets");
  await isLevel("settings=widgets");
  await click('button[aria-label^="Look at it"]');
  await until("what it does is there", () => !!document.querySelector("dialog[open] .wgs"));
  await isLevel("looking at a widget", true);
  await click("dialog[open] button", "Show the ");
  await isLevel("the program of a widget", true);
  await open("settings=widgets");
  await click('button[aria-label^="Remove "]');
  await until("the question is there", () => !!document.querySelector("dialog[open] .del"));
  await isLevel("removing a widget", true);
  await open("settings=widgets&nowidgets");
  await isLevel("a computer that can't run widgets");
});
