import { expect, test } from "vitest";
import { ROOTS } from "../src/host/scene-data";
import { look, wait } from "./app";
import { click, isLevel, open, page, tab, until, showPanel } from "./screens";

/** The settings, the dialogs, and what stands where something loads. */

test("each page of the settings", async () => {
  for (const name of ["general", "look", "keys", "git", "skills", "hooks", "texts", "models", "providers", "permissions", "budgets", "provider/", "provider/anthropic"]) {
    await open(`settings=${name}`);
    await isLevel(name);
  }
  await click(".wsp");
  await isLevel("a workspace");
  await click(".srow .ch", "Change…");
  await isLevel("the icons of a workspace");
  const inView = () => page.run(() => document.querySelector(".icn [aria-current=true]")!.textContent);
  for (const name of ["Food", "Fun and people", "General"]) {
    await click(".icn .opt", name);
    await wait(100);
    expect(await inView()).toBe(name);
    await isLevel(`the icons under ${name}`);
  }
  for (const name of ["browser", ...["billing", "web", "docs"].map((it) => `browser/${ROOTS.find((root) => root.endsWith(it))}`)]) {
    await open(`settings=${encodeURIComponent(name)}`);
    await isLevel(name);
  }
  await open(`settings=${encodeURIComponent(`browser/${ROOTS.find((root) => root.endsWith("billing"))}`)}`);
  await click("button", "Clear…");
  await isLevel("clearing the browser of a project", true);
});

test("what is the owner's own, in the settings", async () => {
  const api = encodeURIComponent(ROOTS.find((root) => root.endsWith("api"))!);
  for (const name of [
    "agents", "plugins", "mcp", "storage", "agent//", "agent//fixer", "server//github", "server//linear", "server-edit//", "server-edit//github", "server-edit//errors",
    "plugin//release-helper", "plugin-review//", "plugin-review//pdf-tools", "plugin-review//team-style", "skill//", "skill//release-notes", "hook//", "hook//0", `agent/${api}/test-writer`, `server/${api}/payments`,
  ]) {
    await open(`settings=${encodeURIComponent(name)}`);
    await isLevel(name);
  }
  await open("settings=storage");
  await click("button", "Free up now…");
  await isLevel("freeing up space", true);
  await open(`settings=${encodeURIComponent("server//github")}`);
  await click(".srow .ch", "Check");
  await isLevel("what a server offers");
  await click(".srow .ch", "Remove…");
  await isLevel("removing a server");
  await open(`settings=${encodeURIComponent("server-edit//")}`);
  await click('[aria-label="Header"] .ch');
  await click(".srow .ch", "Paste");
  await isLevel("a header, and pasting");
});

test("signing in to GitHub, in the settings and at the first start", async () => {
  const signIn = (failed?: string) => page.run((failed) => (window as never as { signIn: (failed?: string) => void }).signIn(failed), failed);
  await open("settings=github&github=out");
  await isLevel("signed out");
  await click(".srow .ch", "Sign in");
  await isLevel("a code");
  await click(".srow .ch", "Copy and open GitHub");
  await isLevel("waiting");
  await signIn("expired");
  await isLevel("a code that ran out");
  await signIn();
  await isLevel("signed in");
  await open("settings=github&github=gh");
  await isLevel("signed in by gh");

  await open("scene=first&github=out");
  await click(".pick1", "Choose a folder");
  await click(".ch", "Trust this folder");
  await wait(400);
  const isThere = () => page.run(() => document.querySelector("h1")?.textContent === "Do you use GitHub?");
  for (let n = 0; n < 9 && !(await isThere()); n += 1) {
    await click((await page.run(look, ".ch.go.lg:not(:disabled)", null, false)) ? ".ch.go.lg" : ".pick1");
    await wait(400);
  }
  await isLevel("the step for GitHub");
  await click(".pick1", "Sign in to GitHub");
  await isLevel("the code of the first start");
  await signIn();
  await isLevel("signed in at the first start");
});

/** Run a command. The field has the focus from the start. A click on it can miss, since the panel opens by itself and makes it narrower. */
async function run(command: string) {
  await until("the field has the focus", () => !!document.activeElement?.matches(".mdin"));
  await page.type(command);
  await until("the command is in the list", () => !!document.querySelector(".lst.open"));
  await page.press("Enter");
}

/** Open the menu of one of the sessions in the sidebar. */
const menuOf = (n: number) =>
  page.run((n) => {
    const it = document.querySelectorAll("nav [data-id]")[n]!;
    const { left, top } = it.getBoundingClientRect();
    it.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: left + 40, clientY: top + 10 }));
  }, n);

test("each dialog", async () => {
  await open("scene=thought");
  await click('button[aria-label="New"]');
  await click("button", "New Project…");
  await isLevel("a new project", true);
  // One that works can't be deleted, so its menu has no such line.
  for (const [name, n] of [["Export…", 0], ["Delete…", 1]] as const) {
    await open("scene=thought");
    await menuOf(n);
    await isLevel("the menu of a session", true);
    await click("button", name);
    await wait(300);
    expect(await page.run(look, "dialog[open] .sbtns", null, false), name).toBeTruthy();
    await isLevel(name, true);
  }
  // The last session of its project, which has a browser.
  await open("scene=thought");
  await menuOf(await page.run(() => [...document.querySelectorAll("nav [data-id]")].findIndex((it) => it.textContent!.includes("Docs cleanup"))));
  await click("button", "Delete…");
  await click('dialog button[role="switch"]');
  await isLevel("Delete… with the browser", true);
  await open("scene=thought");
  await run("/goal");
  await wait(500);
  expect(await page.run(look, "dialog[open]", null, false)).toBeTruthy();
  await isLevel("/goal", true);
});

const side = async (name: string) => {
  await showPanel();
  await tab(name);
};
const begin = async () => {
  await page.move((await page.run(look, ".wsh .wsn", "Public API", false))!);
  await click('button[aria-label="New session in Public API"]', null, 2);
};
/** What loads, and what it is called meanwhile. */
const LOADS: [query: string, name: string, go?: () => Promise<void>][] = [
  ["scene=reading&github=servo&wait=pulls.read", "Reading the pull request", () => side("Pull requests")],
  ["scene=reading&github=servo&wait=pulls.list", "Reading the pull requests", async () => {
    await side("Pull requests");
    await click("aside .lh .tx", "All pull requests");
  }],
  ["scene=reading&github=servo&wait=pulls.choices", "Reading them", async () => {
    await side("Pull requests");
    await click('button[aria-label="Ask for reviews"]');
  }],
  ["scene=reading&github=servo&wait=pulls.log", "Reading the log", async () => {
    await side("Pull requests");
    await click(".ptab", "Checks");
    await click(".pcb");
  }],
  ["scene=files&wait=files.list", "Reading the files", () => side("Files")],
  ["scene=files&wait=session.changes.views", "Reading what changed", () => side("Changes")],
  ["scene=thought&wait=session.view.open,sessions.read", "Reading the conversation"],
  ["scene=reading&wait=models.list", "Reading the model", begin],
  ["scene=reading&wait=models.list", "Reading the effort", begin],
  ["scene=reading&wait=config.app", "Reading the permission mode", begin],
  ["scene=thought&wait=usage", "Counting", () => run("/usage")],
  ["scene=thought&wait=inspect.open", "Reading the session", () => run("/inspect")],
  ["scene=thought&wait=sessions.search", "Searching what was said", async () => {
    await click('button[aria-label="Search"]');
    await page.type("zebra");
  }],
  ["settings=models&wait=config.app", "Loading"],
  ["settings=github&github=servo&wait=github.status", "Reading the sign-in"],
  ["settings=provider/&wait=providers.presets", "Looking at what is set up, and for servers on this Mac"],
];
/** Whether that stands there, in the shape of what comes. */
const stands = (name: string) => {
  const it = [...document.querySelectorAll<HTMLElement>(".soon")].find((one) => one.getAttribute("aria-label") === name);
  const bars = [...(it?.querySelectorAll("i") ?? [])].map((one) => one.getBoundingClientRect());
  return !!it && bars.length > 0 && bars.every((one) => one.width > 0 && one.right <= innerWidth) && getComputedStyle(it.firstElementChild!).animationName.split(", ").includes("sk");
};
test.each(LOADS)("what loads has the shape of what comes, and no spinner: %s, %s", async (query, name, go) => {
  await open(query);
  await go?.();
  const giveUp = Date.now() + 5_000;
  while (!(await page.run(stands, name))) {
    if (Date.now() > giveUp) throw new Error(`never: ${name}`);
    await wait(20);
  }
  await isLevel(name, true);
});
