import { existsSync } from "node:fs";
import { afterAll, beforeAll, expect, test } from "vitest";
import { look, wait } from "./app";
import { ROOTS } from "../src/host/scene-data";
import { covered, crooked, unlike } from "./level";
import { scenes } from "./shell";
import { small } from "./small";
import { type Browser, Driver } from "./webkit";

/**
 * Every screen of the app, played by the scenes of the design, measured for what the eye finds at once: an icon that is
 * lower than its words, buttons side by side that have two shapes, and a button that something lies over. A new screen or menu needs a line here.
 */
let driver: Driver;
let page: Browser;
let served: Awaited<ReturnType<typeof scenes>>;
beforeAll(async () => {
  [driver, served] = await Promise.all([Driver.start(), scenes()]);
  page = await driver.browser();
  await page.size(1440, 900);
});
afterAll(async () => {
  await page?.close();
  driver?.stop();
  served?.close();
});

/** Where the buttons and rows are, or null while nothing is drawn. */
const places = () => {
  const all = [...document.querySelectorAll(".sv button, .sv .glide")].map((it) => it.getBoundingClientRect());
  return all.length ? all.map((it) => [it.x, it.y, it.width, it.height].map(Math.round).join()).join(" ") : null;
};
/** Open a scene, and wait until it is drawn and stands still: a slow machine takes longer than any fixed time. */
async function open(query: string) {
  await page.go(`${served.url}?${query}`);
  await wait(400);
  const giveUp = Date.now() + 10_000;
  for (let was: string | null = null; ; ) {
    const is = await page.run(places);
    if (is !== null && is === was) return;
    if (Date.now() > giveUp) throw new Error(`never: ${query} is drawn and stands still`);
    was = is;
    await wait(150);
  }
}
/** Wait until `it` holds in the page. */
async function until(what: string, it: () => boolean) {
  const giveUp = Date.now() + 10_000;
  while (!(await page.run(it))) {
    if (Date.now() > giveUp) throw new Error(`never: ${what}`);
    await wait(50);
  }
}
/** Click on the first `css` in view. It is there soon, or the test fails. */
async function click(css: string, text: string | null = null, count = 1) {
  const giveUp = Date.now() + 10_000;
  for (;;) {
    const at = await page.run(look, css, text, true);
    if (at) return page.click(at, count);
    if (Date.now() > giveUp) throw new Error(`never: a click reaches ${css}`);
    await wait(20);
  }
}
/** Not texts of Servo's: what somebody wrote into a memory, and the names of who attached something. */
const OF_OTHERS = new Set(["mara reviews everything in src/webhook", "github-actions, 2m ago", "servo, 2m ago"]);

async function isLevel(name: string, isOpen = false) {
  await wait(250);
  // What still slides, on a slow machine, lies over others for that long.
  const giveUp = Date.now() + 5_000;
  const slides = () => document.getAnimations().some((it) => it.playState === "running" && it.effect?.getTiming().iterations !== Infinity);
  while ((await page.run(slides)) && Date.now() < giveUp) await wait(50);
  expect(await page.run(crooked), name).toEqual([]);
  expect((await page.run(small)).filter((it) => !OF_OTHERS.has(it)), name).toEqual([]);
  expect(await page.run(unlike), name).toEqual([]);
  // What is open lies over the others, as it should.
  if (isOpen) return;
  let found = await page.run(covered);
  // The side panel opens by itself once changes are found, which can be between the last look and this one.
  while (found.length && (await page.run(slides)) && Date.now() < giveUp) {
    await wait(50);
    found = await page.run(covered);
  }
  expect(found, name).toEqual([]);
}

test("the conversation, in every state", async () => {
  for (const scene of ["first", "nomodel", "refused", "thought", "working", "files", "agents", "agent-asks", "asking", "question", "failed", "trust", "gfm", "reading", "page"]) {
    await open(`scene=${scene}`);
    await isLevel(scene);
  }
});

test("each menu, the search, and the page with all sessions", async () => {
  await open("scene=thought");
  for (const name of ["New", "Group, sort and filter", "Model", "Effort", "Permission mode", "Add to the message", "Search"]) {
    await click(`button[aria-label="${name}"]`);
    await isLevel(name, true);
    await page.press("Escape");
    await wait(250);
  }
  await click(".hgo");
  await isLevel("all sessions");
  await click(".wsn");
  await isLevel("the sessions of one workspace");
  for (const name of ["Workspace", "State", "Group by"]) {
    await click(`button[aria-label^="${name}:"]`);
    await isLevel(name, true);
    await page.press("Escape");
    await wait(250);
  }
});

test("the list after an @ has files and agents, one heading for each, and one lit row", async () => {
  await open("scene=thought");
  await click(".mdin");
  // Rows come and go, and none may stay behind.
  for (const typed of ["@", "s", "", "r", "e", ""]) {
    await (typed ? page.type(typed) : page.press("Backspace"));
    await wait(250);
    await until(`the files after ${typed}`, () => [...document.querySelectorAll<HTMLElement>(".lst.open .mh")].some((it) => it.innerText.trim() === "Files"));
    const { heads, lit, words } = await page.run(() => {
      const all = (css: string) => [...document.querySelectorAll<HTMLElement>(`.lst.open ${css}`)].map((it) => it.innerText.trim());
      return { heads: all(".mh"), lit: all(".lrow.on").length, words: all(".lrow").join(" ") };
    });
    expect(new Set(heads).size, `headings after ${typed}`).toBe(heads.length);
    expect(heads).toContain("Files");
    expect(lit, `lit rows after ${typed}`).toBe(1);
    expect(words).not.toContain("github:repo");
  }
  // The keys and the pointer light the same row.
  await page.press("Down");
  const { x, y } = (await page.run(look, ".lst.open .lrow", null, false))!;
  await page.move({ x, y });
  await page.move({ x: x + 6, y });
  expect(await page.run(() => [...document.querySelectorAll(".lst .lrow")].map((it) => it.classList.contains("on")).filter(Boolean).length)).toBe(1);
});

test("the menu of the item in the menu bar, and the quick window", async () => {
  for (const query of ["quick=menu", "quick=menu&calm", "quick=quick"]) {
    await open(query);
    await isLevel(query);
  }
  await click(".qto .tx");
  await isLevel("where a message can go");
  await page.press("Escape");
  await click(".keyrec");
  await isLevel("a shortcut that is recorded");
  await open("quick=quick&trust");
  await click("textarea");
  await page.type("Make it");
  await page.press("Enter");
  await click(".say button", "Look at it");
  await open("settings=general");
  await isLevel("the shortcut in the settings");
});

test("the terminals: one, two of them, what is pointed at, what is selected, and the question before one closes", async () => {
  await open("scene=files");
  await click('button[aria-label="Show the side panel"]');
  await click("aside .segs .sg", "Terminal");
  await isLevel("a terminal");
  const area = await page.run(() => {
    const { left: x, top: y } = document.querySelector(".tscr")!.getBoundingClientRect();
    return { x, y };
  });
  await page.move({ x: area.x + 80, y: area.y + 100 });
  await isLevel("the output under the pointer", true);
  await page.drag({ x: area.x + 10, y: area.y + 80 }, { x: area.x + 200, y: area.y + 130 });
  await isLevel("selected lines", true);
  await click('button[aria-label="New terminal"]');
  await isLevel("two terminals");
  await click('aside [aria-label="Terminals"] .tbn', null, 2);
  await isLevel("a terminal's name", true);
  await page.press("Escape");
});

test("each part of the side panel", async () => {
  for (const scene of ["files", "agents"]) {
    await open(`scene=${scene}`);
    if (scene === "files") await click('button[aria-label="Show the side panel"]');
    else if (await page.run(look, 'button[aria-label="Show the side panel"]', null, false)) await click('button[aria-label="Show the side panel"]');
    for (const n of [1, 2, 3, 4, 5]) {
      await click(`aside .segs .sg:nth-of-type(${n})`);
      await isLevel(`part ${n} of the panel in ${scene}`);
    }
    if (scene !== "files") continue;
    await click("aside .segs .sg:nth-of-type(1)");
    await click('aside button[aria-label="More"]');
    await isLevel("the menu of the files", true);
    await click("aside .pop .opt:nth-of-type(1)");
    await isLevel("the search in a file");
    await click('input[aria-label="Find a file"]');
    await page.type("r");
    await isLevel("the files that were found");
  }
});

// The browser comes with a branch of its own.
const HAS_BROWSER = existsSync(new URL("../src/ui/Web.tsx", import.meta.url));
test.skipIf(!HAS_BROWSER)("the browser in the side panel", async () => {
  await open("scene=page");
  await click('button[aria-label="Show the side panel"]');
  await click("aside .segs .sg", "Browser");
  await isLevel("what there is to open");
  await click(".wnew .lrow", "localhost");
  await isLevel("a page");
  await click('.wad button[aria-label="More"]');
  await isLevel("the menu of a page", true);
  await page.press("Escape");
  await click(".wbar .wcm");
  await isLevel("a page that is annotated");
  await click('aside button[aria-label="New tab"]');
  await isLevel("two tabs");
  await click('button[aria-label="Browse in the whole window"]');
  await isLevel("the browser in the whole window");
});

test.skipIf(!HAS_BROWSER)("the row under a page has its buttons first, and what it says gives way", async () => {
  /** What is seen in the row, from the left, and how much of the text is cut off. */
  const row = () => page.run(() => {
    const row = document.querySelector<HTMLElement>(".wbar")!;
    const { left, right } = row.getBoundingClientRect();
    const seen = [...row.querySelectorAll<HTMLElement>("button,.wsaid")].filter((it) => it.checkVisibility({ visibilityProperty: true }) && it.offsetWidth);
    return {
      has: seen.map((it) => it.innerText.trim() || it.title),
      isInside: seen.every((it) => it.getBoundingClientRect().left >= left && it.getBoundingClientRect().right <= right),
      cut: seen.filter((it) => it.scrollWidth > it.clientWidth + 1).map((it) => it.className),
      annotate: Math.round(row.querySelector(".wcm")!.getBoundingClientRect().left - left),
    };
  });
  for (const width of [800, 700, 600, 540, 400]) {
    await open("scene=page");
    await page.run((width) => localStorage.setItem("panel", String(width)), width);
    await open("scene=page");
    await click('button[aria-label="Show the side panel"]');
    await click("aside .segs .sg", "Browser");
    await click(".wnew .lrow", "localhost");
    await wait(400);
    const before = await row();
    expect(before.has, `at ${width}`).toEqual(["Share with Servo", "Annotate", "Only you see this tab"]);
    expect(before.isInside, `at ${width}`).toBe(true);
    expect(before.cut, `nothing is cut at ${width}`).toEqual([]);
    await isLevel(`the row under a page at ${width}`);
    await click(".wbar .wcm");
    await wait(300);
    const during = await row();
    expect(during.isInside, `annotating at ${width}`).toBe(true);
    expect(during.has.slice(0, 3), `annotating at ${width}`).toEqual([...(width > 550 ? ["Share with Servo"] : []), "Annotate", "Element", "Area"].slice(0, 3));
    if (width > 550) expect(during.annotate, "it stays under the pointer").toBe(before.annotate);
    expect(during.has.at(-1)).toBe("Done");
    expect(during.cut, `nothing is cut at ${width}`).toEqual([]);
    await isLevel(`the row while annotating at ${width}`);
  }
  await page.run(() => localStorage.removeItem("panel"));
});

const QUESTION = 'aside[aria-label="Side question"]';
/** Ask one, by the menu of the message field. */
async function ask() {
  await click('button[aria-label="Add to the message"]');
  await click('[role="menuitem"],.plus .opt', "Ask a side question");
  await wait(400);
}

test("pull requests that could not be read again", async () => {
  await open("scene=reading&github=old");
  await click('button[aria-label="Show the side panel"]');
  await wait(400);
  await click("aside .segs .sg", "Pull requests");
  await click("aside button", "All pull requests");
  await click('button[aria-label="Read them again"]');
  await isLevel("what was read before");
  const says = await page.run(() => {
    const at = document.querySelector<HTMLElement>("aside [role=status], aside .stale");
    return { text: at?.innerText ?? "", icons: at?.querySelectorAll("svg").length ?? 0 };
  });
  expect(says).toMatchObject({ icons: 1 });
  expect(says.text).toMatch(/^The GitHub sign-in couldn't be renewed: GitHub answered with an error \(HTTP 502\)\. This was read/);
});

test("the pull requests, in every part", async () => {
  await open("scene=reading&github=servo");
  await click('button[aria-label="Show the side panel"]');
  await wait(400);
  await click("aside .segs .sg", "Pull requests");
  await isLevel("the session's own");
  // Its title stays in view, since the words beside an icon in a line of their own are measured by themselves.
  await page.run(() => void (document.querySelector(".prd")!.scrollTop = 60));
  await isLevel("what happened");
  await page.run(() => void (document.querySelector(".prd")!.scrollTop = 0));
  const size = () => page.run(() => getComputedStyle(document.querySelector(".prt")!).fontSize);
  const title = await size();
  for (const name of ["Commits", "Checks", "Comments", "Artifacts", "Files changed"]) {
    await click(".ptab", name);
    await isLevel(name);
    expect(await size(), name).toBe(title);
  }
  await click(".ptab", "Comments");
  await page.run(() => void (document.querySelector(".prd")!.scrollTop = 1e4));
  await click(".rol");
  await isLevel("comments that are resolved");
  await click(".ptab", "Artifacts");
  await click(".arr", "Test coverage");
  await isLevel("a web page that somebody attached");
  await click(".ptab", "Files changed");
  await click('aside button[aria-label="More"]');
  await isLevel("the menu of its files", true);
  await click("aside .pop .opt");
  await isLevel("the search in one of its files");
  await click("aside .lh .tx", "All pull requests");
  await isLevel("all of them");
  await click(".prw", "Retry webhooks");
  await isLevel("one of somebody else");
  // Its picture has no lines to show.
  await click(".ptab", "Files changed");
  await click('.nd[title="docs/webhooks.png"]');
  await isLevel("a file without lines");
  await open("scene=reading&github=servo&merging=paused");
  await click('button[aria-label="Show the side panel"]');
  await wait(400);
  await click("aside .segs .sg", "Pull requests");
  await click('button[aria-label="Review in the whole window"]');
  await isLevel("the whole window, with auto-merge");
  await click(".ptab", "Files changed");
  await click('.nd[title="src/router.rs"]');
  await isLevel("a comment beside two columns");
});

test("asking to fix a comment sends it at once as a card, and what is typed stays", async () => {
  await open("scene=reading&github=servo");
  await click('[aria-label="Message"]');
  await page.type("half a thought");
  await click('button[aria-label="Show the side panel"]');
  await wait(400);
  await click("aside .segs .sg", "Pull requests");
  await click(".ptab", "Comments");
  await click(".rvf .tx", "Ask to fix");
  await wait(300);
  const now = () => page.run(() => ({
    field: document.querySelector<HTMLElement>('[aria-label="Message"]')!.innerText.trim(), log: document.querySelector<HTMLElement>('[role="log"]')!.innerText,
    asked: [...document.querySelectorAll<HTMLButtonElement>("aside button:disabled")].map((it) => it.innerText),
  }));
  const { field, log, asked } = await now();
  expect(field).toBe("half a thought");
  expect(log).toContain("Fix a review comment");
  expect(log).toContain("#412");
  expect(log).toContain("limit.rs:24");
  expect(asked).toEqual(["Asked"]);
  await isLevel("a request that was sent");
  await click(".fxr");
  await isLevel("the comment that it is about");
  expect(await page.run(() => document.querySelector(".ptab.on")!.textContent)).toContain("Files changed");
});

test("requests during a turn wait as one line, and taking it back brings the buttons back", async () => {
  await open("scene=working&github=servo");
  await click('button[aria-label="Show the side panel"]');
  await wait(400);
  await click("aside .segs .sg", "Pull requests");
  const lines = () => page.run(() => [...document.querySelectorAll<HTMLElement>(".waits:has(.fxq)")].map((it) => it.innerText.replace(/\s+/g, " ").trim()));
  await click(".ptab", "Comments");
  await click(".rvf .tx", "Ask to fix");
  await wait(200);
  expect(await lines()).toEqual(["Next Fix a review comment #412 Take back"]);
  await click(".ptab", "Checks");
  await click("aside button", "Ask to fix");
  await wait(200);
  expect(await lines()).toEqual(["Next Fix a review comment and a failed check #412 Take back"]);
  await isLevel("a request that waits");
  await click(".waits:has(.fxq) .tx", "Take back");
  await wait(200);
  expect(await lines()).toEqual([]);
  expect(await page.run(() => [...document.querySelectorAll<HTMLButtonElement>("aside button:disabled")].map((it) => it.innerText))).toEqual([]);
});

/** Opens a scene with the pull requests in the panel. */
async function pulls(query = "") {
  await open(`scene=reading&github=servo${query}`);
  await click('button[aria-label="Show the side panel"]');
  await wait(400);
  await click("aside .segs .sg", "Pull requests");
}
const texts = (css: string) => page.run((css) => [...document.querySelectorAll<HTMLElement>(css)].map((it) => it.innerText.replace(/\s+/g, " ").trim()), css);

test("reviewers, labels, and the description of a pull request can be changed", async () => {
  await pulls();
  await click('button[aria-label="Ask for reviews"]');
  await click(".pwr", "lin");
  await isLevel("whom to ask for a review", true);
  await click(".pwf .ch", "Request review");
  await wait(200);
  expect((await texts(".pper")).join(" ")).toContain("lin");
  await click('button[aria-label="Change labels"]');
  await page.type("bug");
  await click(".pwr", "bug");
  await isLevel("the labels", true);
  await click(".pwf .ch", "Save");
  await wait(200);
  expect(await texts(".plab")).toEqual(["api", "security", "bug"]);
  await click('button[aria-label="Edit the description"]');
  await page.type(" And **more**.");
  await isLevel("the description while it is written");
  await click('.pvw button[aria-label="Preview"]');
  await isLevel("the description as it will look");
  await click(".pdf .ch", "Save");
  await wait(200);
  expect(await texts(".pdt")).toEqual([]);
  expect((await texts(".said1"))[0]).toMatch(/And more\.$/);
  // What GitHub refuses stays in the field, with the reason.
  await pulls("&refuses=pulls.change");
  await click('button[aria-label="Edit the description"]');
  await page.type(" Mine.");
  await click(".pdf .ch", "Save");
  await isLevel("a description that GitHub refused");
  expect(await texts(".pno")).toEqual([expect.stringMatching(/^The description was changed on GitHub/)]);
});

test("a tab of a pull request comes into view, and the panel stays where it is", async () => {
  await pulls();
  const stands = () => page.run(() => {
    const [aside, row, tab] = ["aside", "aside .ptabs", "aside .ptab.on"].map((css) => document.querySelector(css)!.getBoundingClientRect());
    return { panel: row!.left - aside!.left, isSeen: tab!.left >= row!.left - 1 && tab!.right <= row!.right + 1 };
  });
  const { panel } = await stands();
  for (const name of ["Comments", "Commits", "Overview"]) {
    await click(".ptab", name);
    await wait(200);
    expect(await stands(), name).toEqual({ panel, isSeen: true });
  }
});

test("a check that failed opens to its log", async () => {
  await pulls();
  await click(".ptab", "Checks");
  await click(".pcb", "Integration tests");
  await wait(300);
  await isLevel("why a check failed");
  expect((await texts(".pwy pre"))[0]).toContain("exit code 101");
  await click(".pwy .ch", "Run again");
  await wait(100);
  expect(await texts(".pwy button:disabled")).toEqual(["Runs again"]);
  await click(".pwy .tx", "Whole log");
  await isLevel("the whole log", true);
});

test("the icon in the header creates the pull request, and its menu says how", async () => {
  const start = async () => {
    await open("scene=reading&github=servo&makes=600");
    await click(".side .row", "Fix flaky login test");
    await wait(300);
  };
  await start();
  await click('header button[aria-label="Create PR"]');
  await wait(150);
  expect(await page.run(look, 'header [aria-label="Creating the pull request"]', null, false)).toBeTruthy();
  await isLevel("while it is created");
  await wait(1200);
  await isLevel("a pull request that was just created");
  expect(await texts(".pst")).toEqual(["Open"]);
  expect(await texts(".prt")).toEqual(["Wait for the login page before the test clicks #413"]);
  await start();
  await click('header button[aria-label="Pull request options"]');
  await isLevel("how to create a pull request", true);
  await click('[role=switch][aria-label="Draft first"]');
  await click('[role=switch][aria-label="Auto-Merge"]');
  await wait(400);
  await click(".amo .sg", "Merge");
  await isLevel("what Auto-Merge does once there is one", true);
  await click(".pbp .ch", "Create draft PR");
  await wait(1500);
  expect(await texts(".pst")).toEqual(["Draft"]);
  expect(await texts(".amt b")).toEqual(["Auto-Merge is on"]);
  await click('header button[aria-label="Pull request options"]');
  await isLevel("the menu of a draft", true);
  await click(".pbp .opt", "Mark as ready for review");
  await wait(300);
  expect(await texts(".pst")).toEqual(["Open"]);
});

test("Auto-Merge on the page of a pull request", async () => {
  await pulls("&asks");
  await click(".amt [role=switch]");
  await wait(300);
  await isLevel("what the owner has to know before it goes on");
  expect(await texts(".amt b")).toEqual(["Auto-Merge is off"]);
  await click(".pagr .ch", "Turn it on");
  await wait(500);
  expect(await texts(".amt b")).toEqual(["Auto-Merge is on"]);
  await isLevel("its options in the box about the merge");
  await click(".pbn button", "Auto-Merge");
  await isLevel("its options at the top of the page", true);
  await page.press("Escape");
  await click("aside .lh .tx", "All pull requests");
  await open("scene=reading&github=servo");
  await click(".side .row", "Fix flaky login test");
  await click('button[aria-label="Show the side panel"]');
  await wait(400);
  await click("aside .segs .sg", "Pull requests");
  await click('button[aria-label="How to create it"]');
  await isLevel("creating one from the list", true);
});

test("where the sidebar and the menus name a pull request", async () => {
  await open("scene=reading&github=servo");
  await isLevel("the sidebar with pull requests");
  await click('button[aria-label^="Branch "]');
  await isLevel("the menu of the branch", true);
  await page.press("Escape");
  await open("scene=reading&github=servo");
  await page.move((await page.run(look, ".wsh .wsn", "Public API", false))!);
  await click('button[aria-label="Create from, in Public API"]');
  await isLevel("what a session can start from", true);
  for (const name of ["A branch", "A pull request", "An existing worktree"]) {
    await click('[aria-label="Create from"] .opt', name);
    await isLevel(name, true);
    await click('[aria-label="Create from"] .opt');
  }
});

test("the line over the pull requests starts where the list does, also in the whole window", async () => {
  await open("scene=reading&github=servo");
  await click('button[aria-label="Show the side panel"]');
  await click("aside .segs .sg", "Pull requests");
  await click("aside .lh .tx", "All pull requests");
  const starts = () => page.run(() => ["aside .lhs span", "aside .prs .mh", "aside .prw svg"].map((css) => {
    const range = document.createRange();
    const it = document.querySelector(css)!;
    if (it.matches("svg")) return it.getBoundingClientRect().left;
    range.selectNodeContents(it);
    return range.getBoundingClientRect().left;
  }));
  for (const width of ["beside", "whole"]) {
    if (width === "whole") await click("aside [data-wide]");
    await wait(600);
    const [line, heading, icon] = await starts();
    expect(Math.abs(line! - heading!), width).toBeLessThan(1);
    expect(Math.abs(line! - icon!), width).toBeLessThan(1);
    // Its words are as high as the button at its other end.
    const [words, button] = await page.run(() => ["aside .lhs span", "aside .lh .ib svg"].map((css) => {
      const { top, bottom } = document.querySelector(css)!.getBoundingClientRect();
      return (top + bottom) / 2;
    }));
    expect(Math.abs(words! - button!), width).toBeLessThan(1);
  }
});

test("a button under the pointer stands out from its card in light", async () => {
  /** How far the colors of the button and of what is under it are apart, from 0 to 255. */
  const apart = () => page.run(() => {
    const button = document.querySelector<HTMLElement>("button.ch:hover");
    if (!button) return null;
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 1;
    const to = canvas.getContext("2d", { willReadFrequently: true })!;
    const under: string[] = [];
    for (let at = button.parentElement; at; at = at.parentElement) under.unshift(getComputedStyle(at).backgroundColor);
    const paint = (all: string[]) => {
      for (const it of all) { to.fillStyle = it; to.fillRect(0, 0, 1, 1); }
      return [...to.getImageData(0, 0, 1, 1).data];
    };
    const card = paint(["#fff", ...under]);
    const own = paint([getComputedStyle(button).backgroundColor]);
    return Math.max(...card.map((it, n) => Math.abs(it - own[n]!)));
  });
  const over = async (css: string, text: string) => {
    await page.move((await page.run(look, css, text, false))!);
    await wait(250);
    expect(await apart(), text).toBeGreaterThan(20);
  };
  await open("settings=github&github=out");
  await click(".srow .ch", "Sign in…");
  // The pointer stays where the next button comes.
  await over(".srow .ch", "Copy and open GitHub");
  await open("scene=reading&github=servo");
  await click('button[aria-label="Show the side panel"]');
  await click("aside .segs .sg", "Pull requests");
  await over("aside .gate .ch", "Ask to fix");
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

test("a side question beside each part of the panel", async () => {
  await page.size(1600, 900);
  await open("scene=files");
  await click('button[aria-label="Show the side panel"]');
  await ask();
  for (const name of ["Files", "Changes", "Agents"]) {
    await click("aside .segs .sg", name);
    await isLevel(`a side question beside ${name}`);
  }
  for (const [width, name] of [[1300, "without the sidebar"], [1100, "over the panel"], [780, "over the conversation"]] as const) {
    await page.size(width, 900);
    // What it lies over can't be clicked, as it should.
    await isLevel(`a side question ${name}`, width < 1200);
  }
  await page.size(1440, 900);
});

/** Have the model use the browser. */
const uses = (...args: string[]) =>
  page.run((args) => (window as never as { ask: (method: string, it: object) => void }).ask("browser.run", { run: 1, args, cwd: "/Users/sam/web" }), args);

test.skipIf(!HAS_BROWSER)("the model's first page, its pictures, and a file that a page gives", async () => {
  await open("scene=page");
  await uses("open", "localhost:5173/billing");
  await click(".brp");
  await isLevel("the first page of the model");
  await uses("open", "localhost:5173/invoices.zip");
  await click(".wdl button", "Cancel");
  await uses("open", "localhost:5173/invoices.zip");
  await expect.poll(() => page.run(() => document.querySelector(".wdl")?.textContent)).toContain("12 of 48 MB");
  await isLevel("a file that loads");
  await page.run(() => (window as never as { comes: () => void }).comes());
  await click(".wdl button", "Show in Finder");
  await isLevel("a file that is there");
  await click(".wold");
  await isLevel("how old the browser is", true);

  await open("scene=pictures");
  await click("button.fold");
  await isLevel("pictures in the conversation");
  await click(".shots button");
  await isLevel("a picture as large as the window", true);

  await open("scene=gives");
  await isLevel("a file to allow");
});

test.skipIf(!HAS_BROWSER)("the page of the browser never lies over a side question", async () => {
  for (const width of [1600, 1300, 1100]) {
    await page.size(width, 900);
    await open("scene=page");
    await click('button[aria-label="Show the side panel"]');
    await click("aside .segs .sg", "Browser");
    await click(".wnew .lrow", "localhost");
    await wait(400);
    await page.run(() => {
      const it = window as never as { places: { x: number; width: number; is_shown: boolean }[]; over: number[] };
      it.over = [];
      const look = () => {
        const last = it.places.at(-1)!;
        const question = document.querySelector<HTMLElement>(".aside")!;
        if (last.is_shown && question.checkVisibility({ visibilityProperty: true })) {
          const over = Math.min(innerWidth, last.x + last.width) - question.getBoundingClientRect().left;
          if (over > 0 && last.x >= 0) it.over.push(Math.round(over));
        }
        requestAnimationFrame(look);
      };
      look();
    });
    await ask();
    const last = () => page.run(() => {
      const { x, width, is_shown } = (window as never as { places: { x: number; width: number; is_shown: boolean }[] }).places.at(-1)!;
      return { isShown: is_shown && x >= 0, right: x + width };
    });
    const { isShown, right } = await last();
    expect(isShown, `the page is in view at ${width}`).toBe(width > 1168);
    if (isShown) expect(right).toBeLessThan((await page.run(look, QUESTION, null, false))!.left);
    await click(`${QUESTION} [data-hide]`);
    await wait(700);
    expect((await last()).isShown, "it is there again").toBe(true);
    expect(await page.run(() => (window as never as { over: number[] }).over), `over the question at ${width}`).toEqual([]);
  }
  await page.size(1440, 900);
});

test("the tabs of open files, and the list of all", async () => {
  await open("scene=thought");
  await click('button[aria-label="Show the side panel"]');
  await wait(400);
  await click("aside .segs .sg:nth-of-type(1)");
  await wait(400);
  await isLevel("one file");
  for (const name of ["Cargo.toml", ".gitignore", "README.md", "src", "src/router.rs", "src/limit.rs", "src/main.rs", "src/auth.rs"]) {
    await click(`.nd[title="${name}"]`, null, name === "src" ? 1 : 2);
  }
  await isLevel("many files");
  await page.move((await page.run(look, '.nd[title="src/router.rs"]', null, false))!);
  await isLevel("a file under the pointer");
  await click('button[aria-label="All open files"]');
  await isLevel("the list of all files", true);
});

test("the inspector, in each view, form and width", async () => {
  await open("scene=thought");
  await click("[data-room]");
  await isLevel("what fills the context", true);
  await click(".veil");
  await click('[aria-label="Message"]');
  await page.type("/inspect");
  await wait(200);
  await page.press("Enter");
  for (const form of ["Details", "Sent to the model", "Raw request", "Reviewer", "Log records"]) {
    await click(".iph .sg", form);
    await isLevel(form);
  }
  await click(".iph .sg", "Details");
  for (const view of ["Commands", "Problems", "Permissions", "Cost and time", "Everything"]) {
    await click(".itb .sg", view);
    await isLevel(view);
  }
  for (const row of ["Whole session", "Compacted", "Restart the staging"]) {
    await click(".ilist .cut", row);
    await isLevel(row);
  }
  await click(".ilist .cut", "Review", 2);
  await isLevel("an agent");
  for (const width of [1100, 860, 780]) {
    await page.size(width, 900);
    await isLevel(`the list at ${width}`);
    await click(".ilist .cut", "Read src/limit.rs");
    await isLevel(`a step at ${width}`);
    await click(".ibk");
  }
  await page.size(1440, 900);
});

test("each page of the settings", async () => {
  for (const name of ["general", "look", "models", "providers", "permissions", "budgets", "provider/", "provider/anthropic"]) {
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
  for (const name of ["memory", "goal", "usage"]) {
    await open("scene=thought");
    await click('[aria-label="Message"]');
    await page.type(`/${name}`);
    await wait(200);
    await page.press("Enter");
    await wait(500);
    expect(await page.run(look, "dialog[open]", null, false), name).toBeTruthy();
    await isLevel(`/${name}`, true);
  }
});

test("what loads has the shape of what comes, and no spinner", async () => {
  const side = async (name: string) => {
    await click('button[aria-label="Show the side panel"]');
    await click("aside .segs .sg", name);
  };
  const run = async (command: string) => {
    await click(".mdin");
    await page.type(command);
    await wait(250);
    await page.press("Enter");
  };
  const all: [query: string, name: string, go?: () => Promise<void>][] = [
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
  const stands = (name: string) => {
    const it = [...document.querySelectorAll<HTMLElement>(".soon")].find((one) => one.getAttribute("aria-label") === name);
    const bars = [...(it?.querySelectorAll("i") ?? [])].map((one) => one.getBoundingClientRect());
    return !!it && bars.length > 0 && bars.every((one) => one.width > 0 && one.right <= innerWidth) && getComputedStyle(it.firstElementChild!).animationName.includes("skel");
  };
  for (const [query, name, go] of all) {
    await open(query);
    await go?.();
    const giveUp = Date.now() + 5_000;
    while (!(await page.run(stands, name))) {
      if (Date.now() > giveUp) throw new Error(`never: ${name}`);
      await wait(20);
    }
    await isLevel(name, true);
  }
});
