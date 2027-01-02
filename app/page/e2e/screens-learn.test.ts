import { expect, test } from "vitest";
import { click, isLevel, open, page, texts, until } from "./screens";

/** Open one of the pages that the button at the bottom of the sidebar leads to. */
const own = async (name: string, scene = "scene=thought") => {
  await open(scene);
  await click(".rf-grid");
  await click(".rf-pages .opt", name);
};
const look = async (title: string, scene?: string) => {
  await own("Reflection", scene);
  await click(`.rf-row [aria-label="Look at ${title}"]`);
  await until("all of it is there", () => !!document.querySelector(".rf-page .at-two"));
};
const row = (n: number) => page.run((n) => document.querySelectorAll<HTMLElement>('[aria-label="Accepted"] .rf-row')[n]?.innerText.split("\n").filter(Boolean) ?? [], n);

test("the button at the bottom of the sidebar, with its menu", async () => {
  await open("scene=thought");
  await click(".rf-grid");
  expect(await texts(".rf-pages .opt")).toEqual(["Automations 2", "Workflows", "Memory 1", "Reflection 4", "Usage", "Settings"]);
  await isLevel("the menu of pages", true);
});

test("the reflection, before it is on, while it is read, and with all that it learned", async () => {
  await own("Reflection", "scene=thought&off");
  await until("it says what it is", () => !!document.querySelector(".at-none h2"));
  await isLevel("reflection that is off");
  await own("Reflection", "scene=thought&wait=reflection.read");
  await isLevel("reflection that is not read yet");
  await own("Reflection", "scene=thought&accepted");
  await until("it is there", () => !!document.querySelector('[aria-label="Accepted"] .rf-row'));
  await isLevel("reflection");
  await page.size(900, 700);
  await isLevel("reflection in a narrow window");
  await page.size(1440, 900);
  await click("button", "Set up");
  await isLevel("how reflection is set up", true);
});

test("a workflow is accepted in a new branch once its end was seen, and its pull request made", async () => {
  await look("Roadmap Drift Cleanup", "scene=thought&branched");
  await isLevel("a suggested workflow");
  const isLocked = () => page.run(() => document.querySelector<HTMLButtonElement>(".rf-acc .go")!.disabled);
  expect(await isLocked()).toBe(true);
  await click(".sg", "File");
  await isLevel("the file of a suggested workflow");
  await page.run(() => {
    const it = document.querySelector(".rf-sc")!;
    it.scrollTop = it.scrollHeight;
  });
  await until("it can be accepted", () => !document.querySelector<HTMLButtonElement>(".rf-acc .go")!.disabled);
  await click('button[aria-label="Where the change goes"]');
  await isLevel("where a suggestion goes", true);
  await click('button[aria-label="Create PR right away"]');
  await page.press("Escape");
  expect((await texts(".rf-acc .go"))[0]).toBe("Accept and create PR");
  await click(".rf-acc .go");
  await until("its pull request is there", () => !!document.querySelector('[aria-label="Accepted"] .rf-pr'));
  expect((await row(0))[0]).toBe("Roadmap Drift Cleanup");
});

test("a line is changed before it is accepted, and a ticket has no branch", async () => {
  await look("Run only the checks that changed");
  await isLevel("a suggested line");
  await click("button", "Edit");
  await isLevel("a suggested line that is changed");
  await page.size(900, 700);
  await isLevel("a suggested line in a narrow window");
  await page.size(1440, 900);
  await look("API-42 names the wrong limit");
  await isLevel("a suggested correction of a ticket");
  expect(await texts(".rf-acc button")).toEqual(["Accept"]);
});

test("the memories, with one open, one changed, and a search", async () => {
  await own("Memory", "scene=thought&wait=memories.list");
  await isLevel("memories that are not read yet");
  await own("Memory");
  await click(".hall .mbt");
  await isLevel("memories");
  // What Servo wrote is Markdown, and a line after its list is a part of its own, as is the list.
  const parts = await texts(".rf-mem.on .md > *");
  expect(parts).toHaveLength(3);
  expect(parts[2]).toMatch(/^Fix a test/);
  await page.size(900, 700);
  await isLevel("memories in a narrow window");
  await page.size(1440, 900);
  await click(".hall button", "Edit…");
  await isLevel("changing a memory", true);
  await page.press("Escape");
  await click("[data-find]");
  await page.type("nothing has this");
  await isLevel("no memory that fits");
});

test("the usage", async () => {
  await own("Usage", "scene=thought&wait=usage");
  await isLevel("a usage that is not read yet");
  await own("Usage");
  await until("it is there", () => !!document.querySelector(".hall table, .hall [role=table]"));
  await isLevel("usage");
  await page.size(900, 700);
  await isLevel("usage in a narrow window");
  await page.size(1440, 900);
});
