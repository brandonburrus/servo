import { expect, test } from "vitest";
import { isLevel, open, page, until } from "./screens";

/** Formats with a look of their own: graphs, files with keys, records, times, and papers. */
const drawn = async () => {
  await open("scene=formats&github=servo");
  await until("the last reply is there", () => document.querySelectorAll(".md").length >= 5 && !!document.querySelector(".ppr .katex"));
};
const click = (css: string, text = "") =>
  page.run((css: string, text: string) => [...document.querySelectorAll<HTMLElement>(css)].find((it) => it.textContent!.includes(text) || it.ariaLabel?.includes(text))!.click(), css, text);
/** The block with a name on its edge, and what can be read in it. */
const read = (name: string) =>
  page.run((name: string) => [...document.querySelectorAll<HTMLElement>(".cb")].find((it) => it.querySelector("legend")?.textContent === name)!.innerText, name);

test("each block is level and has an icon before its name", async () => {
  await drawn();
  await isLevel("formats", true);
  expect(await page.run(() => [...document.querySelectorAll(".md .cb>legend")].filter((it) => !it.querySelector("img,svg")).map((it) => it.textContent))).toEqual([]);
});

test("Graphviz and PlantUML are drawn, and a wrong one shows its text", async () => {
  await drawn();
  await until("three of four are drawn", () => document.querySelectorAll('[data-dia="drawn"] .dia svg').length === 3);
  const it = await page.run(() => ({
    words: [...document.querySelectorAll(".dia svg")].map((it) => it.textContent), wrong: document.querySelector<HTMLElement>('[data-dia="text"]')!.innerText,
    wide: [...document.querySelectorAll(".dia svg")].map((it) => it.getBoundingClientRect().width),
  }));
  expect(it.words[0]).toContain("postgres");
  expect(it.words[1]).toContain("GET /invoices");
  expect(Math.min(...it.wide)).toBeGreaterThan(50);
  expect(it.wrong).toContain("a -> }");
  // A picture has no box and no name. Its source has both.
  const edges = () => page.run(() => [...document.querySelectorAll<HTMLElement>("[data-dia]")].map((it) => `${it.dataset.dia} ${getComputedStyle(it).borderTopWidth} ${!!it.querySelector("legend")}`));
  expect((await edges()).sort()).toEqual(["drawn 0px false", "drawn 0px false", "drawn 0px false", "text 1px true"]);
  await click(".cbh button", "Show source");
  await until("one shows its source", () => document.querySelectorAll("[data-dia=text]>legend").length === 2);
  await click(".cbh button", "Show diagram");
  await until("it is a picture again", () => document.querySelectorAll("[data-dia=text]>legend").length === 1);
});

test("values are hidden until somebody asks for them", async () => {
  await drawn();
  const all = async () => (await Promise.all([".env", "PEM", "JWT"].map(read))).join("\n");
  const hidden = await all();
  for (const it of ["not-a-key", "postgres://", "second line", "NOT+A+KEY", "eyJ", "Mara"]) expect(hidden).not.toContain(it);
  for (const it of ["STRIPE_KEY", "BEGIN PRIVATE KEY", "Signed with HS256", "${LEVEL}"]) expect(hidden).toContain(it);
  await click(".sch", "STRIPE_KEY");
  await until("one value shows", () => [...document.querySelectorAll(".scv")].map((it) => it.textContent).join() === '"not-a-key"');
  for (let n = 0; n < 3; n += 1) await click('button[aria-label="Show the values"]');
  const shown = await all();
  for (const it of ["postgres://", "second line", "NOT+A+KEY", "eyJ", "Mara"]) expect(shown).toContain(it);
  await click('button[aria-label="Hide the values"]');
  expect(await read(".env")).not.toContain("postgres://");
});

test("the eye hides what was shown by a click on the value itself", async () => {
  await drawn();
  const eyes = () => page.run(() => [...document.querySelectorAll<HTMLElement>('.cb button[aria-label$="the values"]')].map((it) => it.ariaLabel));
  // The key and the token have one value each, and the environment has four.
  await click(".sch", "private key");
  await until("the key shows", () => document.querySelectorAll(".scv").length === 6);
  expect(await eyes()).toEqual(["Show the values", "Hide the values", "Show the values"]);
  await click('button[aria-label="Hide the values"]');
  await until("the key is hidden", () => !document.querySelector(".scv"));
  for (const name of ["PORT", "DATABASE_URL", "STRIPE_KEY"]) await click(".sch", name);
  expect((await eyes())[0]).toBe("Show the values");
  await click(".sch", "SIGNING_KEY");
  await until("all of them show", () => document.querySelector('.cb button[aria-label$="the values"]')!.ariaLabel === "Hide the values");
});

test("an open record of JSON Lines has one arrow, which closes it again", async () => {
  await drawn();
  await click('button[aria-label="Open record 1"]');
  await until("the record is open", () => !!document.querySelector(".rco"));
  const arrows = () => page.run(() => {
    const row = document.querySelector(".rco")!.closest("pre > .dln")!;
    const all = [...row.querySelectorAll(".dar")].filter((it) => it.checkVisibility()).map((it) => Math.round(it.getBoundingClientRect().top));
    return [all.length > 0, all.length === new Set(all).size];
  });
  expect(await arrows()).toEqual([true, true]);
  await click('button[aria-label="Close record 1"]');
  await until("the record is closed", () => !document.querySelector(".rco"));
});

test("one button opens all of a block, and one closes it", async () => {
  await drawn();
  const rows = () => page.run(() => [...document.querySelector(".dat")!.querySelectorAll<HTMLElement>(".dln")].filter((it) => it.offsetHeight).length);
  expect(await rows()).toBe(3);
  await click('.dat [aria-label="Expand all"]');
  await until("all are open", () => !document.querySelector('.dat [aria-expanded="false"]'));
  expect(await rows()).toBeGreaterThan(25);
  await click('.dat [aria-label="Collapse all"]');
  await until("all are closed", () => document.querySelector(".dat")!.querySelectorAll(".dln").length === 3);
});

test("a copy button only shows over its block, and has no ground at rest", async () => {
  await drawn();
  const it = await page.run(() => [...document.querySelectorAll<HTMLElement>(".cb .cbs,.cb>.cbh>.ib")].map((it) => ({ seen: getComputedStyle(it).opacity, ground: getComputedStyle(it.querySelector(".ib") ?? it).backgroundColor })));
  expect(it.length).toBeGreaterThan(20);
  expect(new Set(it.map((one) => one.seen))).toEqual(new Set(["0"]));
  expect(new Set(it.map((one) => one.ground))).toEqual(new Set(["rgba(0, 0, 0, 0)"]));
});

test("a paper reads as it prints, and has its code", async () => {
  await drawn();
  expect(await read("LaTeX")).toContain("A Short Sample");
  expect(await read("LaTeX")).not.toContain("\\documentclass");
  await click("button", "Show code");
  await until("the code is there", () => !document.querySelector(".ppr"));
  expect(await read("LaTeX")).toContain("\\documentclass");
});
