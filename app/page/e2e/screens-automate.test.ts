import { expect, test } from "vitest";
import { click, isLevel, open, page, texts, until } from "./screens";

const foot = (name: string) => click(".at-foot button", name);
/** Open the page of `name` from the list that the foot of the sidebar leads to. */
const own = async (list: string, name: string) => {
  await open("scene=thought");
  await foot(list);
  await click(`.at-row button[aria-label="Open ${name}"]`);
  await until(`${name} is there`, () => !!document.querySelector(".at-hd h2") && !!document.querySelector(".at-two"));
};

test("the automations, before the first one and after", async () => {
  await open("scene=thought&wait=automations.list");
  await foot("Automations");
  await isLevel("automations that are not read yet");
  await open("scene=thought&none");
  await foot("Automations");
  await isLevel("no automations");
  await click(".at-none .choice");
  await until("a message to Servo begins", () => !!document.querySelector(".mdin"));
  // Servo refuses /automation with words after it.
  expect((await texts(".mdin"))[0]).toMatch(/^Make an automation: \S/u);
  await open("scene=thought");
  await foot("Automations");
  await until("they are there", () => document.querySelectorAll(".at-row").length === 7);
  await isLevel("automations");
  await page.size(900, 700);
  await isLevel("automations in a narrow window");
  await page.size(1440, 900);
});

test("one automation, with its script, its menu, and what changed in it", async () => {
  await own("Automations", "Fix CI on my pull requests");
  await isLevel("an automation that runs");
  await click('button[aria-label="More"]');
  await isLevel("the menu of an automation", true);
  await own("Automations", "Tell me when hosting gets cheaper");
  await click("button", "Test it");
  await until("it was tried", () => document.body.innerText.includes("CX32 went"));
  await isLevel("an automation with a script");
  await own("Automations", "Draft the release notes");
  await until("what changed is there", () => document.body.innerText.includes("api.example.net"));
  await isLevel("an automation that changed");
  await click("button", "Show all of it");
  await isLevel("all that it does", true);
});

test("a run past a limit, and one that is deleted", async () => {
  await own("Automations", "Keep the dependencies up to date");
  await click("button", "Run now");
  await until("it asks", () => !!document.querySelector("dialog[open]"));
  await isLevel("a run past the limit of a day", true);
  await page.press("Escape");
  await click('button[aria-label="More"]');
  await click("button", "Delete…");
  await until("it asks", () => !!document.querySelector("dialog[open]"));
  await isLevel("deleting an automation", true);
  await click("dialog button", "Delete");
  await until("the list is back", () => document.querySelectorAll(".at-row").length === 6);
});

test("what an automation asks and starts, in the conversation", async () => {
  await open("scene=proposal");
  await until("all of it is there", () => !!document.querySelector(".at-page h3"));
  await isLevel("a proposed automation");
  expect((await texts(".ask .askb button"))).toEqual(["No", "Save", "Save and turn on"]);
  for (const scene of ["fixing", "sorting"]) {
    await open(`scene=${scene}`);
    await until("it says who started it", () => !!document.querySelector(".at-from"));
    expect(await texts(".me"), "what the automation asks for is not the owner's").toEqual([]);
    expect((await texts(".at-task"))[0]).toMatch(/^(CI failed|Read the bug)/u);
    expect(await page.run(() => {
      const end = document.querySelector(".at-from")!.getBoundingClientRect().right;
      return [...document.querySelectorAll(".fold")].filter((it) => [it, ...it.querySelectorAll("*")].some((one) => one.getBoundingClientRect().right > end + 1)).length;
    }), "a row ends with the column").toBe(0);
    await isLevel(`a session of an automation, ${scene}`);
  }
  await click(".at-fh");
  await until("its page is there", () => document.querySelector(".at-hd h2")?.textContent === "Sort new bug reports");
});

test("the workflows, one of them, and what it needs to start", async () => {
  await open("scene=thought");
  await foot("Workflows");
  await until("they are there", () => document.querySelectorAll(".at-row").length === 5);
  await isLevel("workflows");
  await own("Workflows", "Convert");
  await isLevel("a workflow");
  await click(".sg", "File");
  await isLevel("the file of a workflow");
  await click(".at-hd button", "Start…");
  await until("it asks", () => !!document.querySelector("dialog[open]"));
  await isLevel("starting a workflow", true);
});

test("a workflow while it asks to start, runs, fails, waits, and is done", async () => {
  await open("scene=flowask");
  await isLevel("a workflow that asks to start");
  for (const scene of ["flowworks", "flowfails", "flowasks", "flowdone"]) {
    await open(`scene=${scene}`);
    await click(".fl-card");
    await until("its steps are there", () => document.querySelectorAll(".fl-tree .fl-r").length > 5);
    await isLevel(`${scene} beside the conversation`);
    expect((await texts(".fl-tree .paper")).filter((it) => it.includes("**")), "what a step says is Markdown").toEqual([]);
    await click("[data-wide]");
    await until("they are drawn", () => !!document.querySelector(".fl-run.wide .fl-dia"));
    await isLevel(`${scene} in the whole window`);
  }
});
