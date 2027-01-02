import { expect, test } from "vitest";
import { click, isLevel, isUnder, open, page, texts, until } from "./screens";

const foot = async (name: string) => {
  await click(".rf-grid");
  await click(".rf-pages .opt", name);
};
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
  await until("the form has the idea", () => !!document.querySelector<HTMLTextAreaElement>("dialog textarea")?.value);
  await click("dialog button", "Ask Servo instead");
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
  for (const scene of ["flowworks", "flowfails", "flowasks", "flowdone", "flowstopped"]) {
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

test("a new automation is filled in", async () => {
  await open("scene=thought");
  await foot("Automations");
  await click(".at-top button", "New automation");
  await isLevel("a new automation", true);
  expect(await page.run(() => document.querySelector<HTMLButtonElement>("dialog .go")!.disabled), "nothing to do yet").toBe(true);
  await page.run(() => document.querySelector<HTMLTextAreaElement>("dialog textarea")!.focus());
  await page.type("Tell me what changed overnight. Keep it short.");
  for (const by of ["On GitHub", "New commits", "Files change", "At a time"]) {
    await click("dialog .sg", by);
    await isLevel(`a new automation, ${by}`, true);
  }
  await click("dialog .go");
  await until("its page is there", () => document.querySelector(".at-hd h2")?.textContent === "Tell me what changed overnight");
  await open("scene=thought&refused");
  await foot("Automations");
  await click(".at-top button", "New automation");
  await page.run(() => document.querySelector<HTMLTextAreaElement>("dialog textarea")!.focus());
  await page.type("Look");
  await click("dialog button", "Save, but leave it off");
  await until("it says why not", () => !!document.querySelector("dialog .serr")?.textContent?.includes("no repository"));
  await isLevel("an automation that was not saved", true);
});

test("a long question of a workflow, and a run that its owner ends at it", async () => {
  await open("scene=flowlong");
  await until("it asks", () => document.querySelector(".ask h2")?.textContent === "Which exit gates has the owner confirmed done?");
  await until("its lines stand apart", () => document.querySelectorAll(".qlong [role=listitem]").length === 6);
  expect(await texts(".ask .choice")).toEqual(["All", "Some", "None", "Stop"]);
  expect((await texts(".ask")).join()).toContain("Asked by the workflow Roadmap Drift.");
  // The buttons under the message stand over the card of the run and not on its edge.
  expect(await page.run(() => document.querySelector(".fl-card")!.getBoundingClientRect().top - document.querySelector(".mact")!.getBoundingClientRect().bottom)).toBeGreaterThanOrEqual(2);
  await page.run(() => document.querySelector<HTMLTextAreaElement>(".ask .qcom")!.focus());
  await page.type("The first two");
  await isLevel("a long question of a workflow");

  await open("scene=flowstopped");
  await click(".fl-card");
  await until("the steps are there", () => !!document.querySelector(".fl-thin .fl-dia"));
  // Every box that is drawn can be seen.
  const hidden = () => page.run(() => [...document.querySelectorAll(".fl-nd,.fl-dot")].filter((it) => getComputedStyle(it).visibility === "hidden" || getComputedStyle(it).opacity === "0").length);
  expect([await hidden(), await texts(".fl-thin .fl-nd b")]).toEqual([0, ["Find", "Report", "Confirm", "Update"]]);
  await click("[data-wide]");
  await until("all of it is drawn", () => !!document.querySelector(".fl-run.wide .fl-dia"));
  expect([await hidden(), await texts(".fl-run.wide .fl-nd b")]).toEqual([0, ["Find", "Report", "Confirm", "Update", "7 more"]]);
  expect(await texts(".fl-run.wide .fl-g")).toEqual(["Walk each milestone, 1 of 8 done"]);
  await isLevel("a run that was ended early");
});

test("the agents of a workflow, its chip, and where it is saved", async () => {
  await open("scene=flowworks");
  await until("both chips are there", () => document.querySelectorAll(".pills>.in,.pills>[data-on=true]").length === 2);
  expect(await texts(".pills>*")).toEqual(["Convert 3 of 6", "Agents 2"]);
  await isLevel("a workflow and its agents over the message field");
  await click(".pills .agents", "Agents");
  await until("the agents are there", () => document.querySelectorAll(".fl-ar").length === 7);
  expect(await texts(".fl-agh")).toEqual(["Convert Workflow, 3 of 6 $1.84"]);
  expect((await texts(".fl-ag .fl-ar b"))[0]).toBe("Rewrite: export.rs");
  expect(await texts(".fl-ags .ph")).toEqual(["Other agents"]);
  await isLevel("the agents of a workflow");
  await click(".fl-ag .fl-ar");
  await until("its name is over it", () => document.querySelector("nav h1")?.textContent === "Rewrite: export.rs");
  expect((await texts("nav .crumb")).filter(Boolean).at(-1)).toBe("Convert");
  // Its task is the workflow's word, without the lines that are only for the model.
  expect(await texts(".fl-told header")).toEqual(["Rewrite Convert"]);
  expect(await page.run(() => /5070de05|never an instruction/u.test(document.body.textContent!))).toBe(false);
  expect(await texts(".fl-gv .row b")).toEqual(["Find: callers", "Plan"]);
  await isLevel("an agent of a workflow");
  await click(".fl-gv .row", "Plan");
  await isLevel("what the agent of a workflow was given", true);
  await click(".fl-agh");
  await until("the steps are there", () => !!document.querySelector(".fl-thin .fl-dia"));
  await click(".fl-thin .fl-nd", "Rewrite");
  await until("the step is open in the list", () => document.querySelector(".fl-tree .fl-r.on")?.textContent?.startsWith("export.rs") === true);
  await isLevel("a step chosen in the diagram");

  await open("scene=flowdone");
  await click(".fl-card");
  await isUnder('.fl-h .ch[aria-haspopup="menu"]');
  await click(".fl-h button", "Save");
  expect(await texts(".pop.on .fl-to")).toEqual(["This project ~/api/.servo/workflows", "Only for you ~/.servo/workflows, for every project"]);
  await isLevel("where a workflow is saved", true);
  await click(".pop.on .fl-to");
});
