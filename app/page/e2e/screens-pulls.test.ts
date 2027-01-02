import { expect, test } from "vitest";
import { look, wait } from "./app";
import { click, isLevel, open, page, pulls, texts, tab, until, showPanel } from "./screens";

/** The pull requests in the side panel. */

test("pull requests that could not be read again", async () => {
  await open("scene=reading&github=old");
  await showPanel();
  await wait(400);
  await tab("Pull requests");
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
  await showPanel();
  await wait(400);
  await tab("Pull requests");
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
  await showPanel();
  await wait(400);
  await tab("Pull requests");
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
  await showPanel();
  await wait(400);
  await tab("Pull requests");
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
  await showPanel();
  await wait(400);
  await tab("Pull requests");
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
  // Beside the chosen tab the next one can be clicked too, in both directions.
  for (const name of ["Comments", "Checks", "Commits", "Checks", "Comments", "Artifacts", "Files changed", "Overview"]) {
    await click(".ptab", name);
    await wait(200);
    expect(await stands(), name).toEqual({ panel, isSeen: true });
  }
});

test("no tab of a pull request moves when another one is chosen", async () => {
  // The names of the front tab are bold, which takes more room.
  await pulls();
  // From the first tab, since a row that is too narrow for all of them moves to show the next one.
  const stand = () => page.run(() => {
    const all = [...document.querySelectorAll("aside .ptab")].map((it) => it.getBoundingClientRect());
    return all.map((it) => `${it.left - all[0]!.left} ${it.width}`);
  });
  const first = await stand();
  for (const name of ["Files changed", "Artifacts", "Comments", "Checks", "Commits", "Checks"]) {
    await click(".ptab", name);
    await wait(50);
    expect(await stand(), name).toEqual(first);
  }
});

test("people have their picture, its shape while it is read, and else their first letter", async () => {
  const faces = () => page.run(() => [...document.querySelectorAll("aside .av")].map((it) => {
    const { width, height } = it.getBoundingClientRect();
    const img = it.querySelector("img");
    return `${img ? `picture ${img.naturalWidth > 0}` : it.querySelector(".sk") ? "shape" : it.textContent} ${width}x${height}`;
  }));
  await pulls("&wait=pulls.face");
  await click(".ptab", "Commits");
  await wait(150);
  expect(new Set(await faces())).toEqual(new Set(["shape 22x22"]));
  await isLevel("the commits while pictures are read");
  await pulls();
  await wait(150);
  // Sam has none.
  expect(new Set(await faces())).toEqual(new Set(["picture true 22x22", "S 22x22"]));
  await isLevel("the people of a pull request");
  await click(".ptab", "Commits");
  await wait(100);
  expect(new Set(await faces())).toEqual(new Set(["picture true 22x22"]));
  await isLevel("the commits with pictures");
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

/** Something about the pull request in the menu above the conversation. */
const more = async (name: string) => {
  await click('header button[aria-label="More"]');
  await click('[role="menu"][aria-label="More"] .opt', name);
};

test("the menu above the conversation creates the pull request, and says how", async () => {
  const start = async () => {
    await open("scene=reading&github=servo&makes=600");
    await click(".side .row", "Fix flaky login test");
    await wait(300);
  };
  await start();
  await click('header button[aria-label="More"]');
  await isLevel("what the menu above the conversation has", true);
  await click('[role="menu"][aria-label="More"] .opt', "Create PR");
  await wait(150);
  expect(await page.run(look, 'header [aria-label="Creating the pull request"]', null, false)).toBeTruthy();
  await isLevel("while it is created");
  await wait(1200);
  await isLevel("a pull request that was just created");
  expect(await texts(".pst")).toEqual(["Open"]);
  expect(await texts(".prt")).toEqual(["Wait for the login page before the test clicks #413"]);
  await start();
  await more("Pull request options");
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
  await more("Pull request options");
  await isLevel("the menu of a draft", true);
  await click(".pbp .opt", "Mark as ready for review");
  await wait(300);
  expect(await texts(".pst")).toEqual(["Open"]);
});

test("the state of a pull request changes on its chip until it is merged", async () => {
  await pulls();
  const chip = ".prm .pst";
  const ticked = () => page.run(() => document.querySelector('[aria-label="State of the pull request"] [aria-pressed=true]')?.textContent);
  expect(await texts(chip)).toEqual(["Draft"]);
  await click(chip);
  await isLevel("the states of a pull request", true);
  expect(await ticked()).toBe("Draft");
  for (const name of ["Open", "Closed", "Draft"]) {
    await click('[aria-label="State of the pull request"] .opt', name);
    await wait(300);
    expect(await texts(chip)).toEqual([name]);
    await isLevel(`a pull request that is ${name}`);
    await click(chip);
  }
  await pulls("&refuses=pulls.change");
  await click(chip);
  await click('[aria-label="State of the pull request"] .opt', "Closed");
  await wait(300);
  expect(await texts(chip)).toEqual(["Draft"]);
  expect((await texts("header .pno")).length).toBe(1);
  await isLevel("a state that GitHub refused");
  await pulls("&wait=pulls.change");
  await click(chip);
  await click('[aria-label="State of the pull request"] .opt', "Open");
  expect(await texts(chip)).toEqual(["Opening"]);
  await open("scene=reading&github=servo");
  await click(".side .row", "Say when a webhook");
  await showPanel();
  await wait(400);
  await tab("Pull requests");
  await until("the merged one is there", () => document.querySelector(".pst")?.textContent === "Merged");
  expect(await page.run(() => document.querySelector(".pst")!.tagName)).toBe("SPAN");
});

test("the menu of the branch creates the pull request, and turns Auto-Merge on", async () => {
  const branch = 'button[aria-label^="Branch "]';
  const rows = async () => (await texts('.pop.on[aria-label="Branch"] .opt')).filter((it) => /PR|Pull|Auto/.test(it));
  await open("scene=reading&github=servo&makes=600&branch=main");
  await click(".side .row", "Fix flaky login test");
  await wait(300);
  await click(branch);
  await wait(300);
  expect(await rows()).toEqual(["Create PR", "Create PR with Auto-Merge"]);
  await isLevel("creating a pull request from the menu of the branch", true);
  await click('[aria-label="Branch"] .opt', "Create PR with Auto-Merge");
  await wait(1500);
  expect(await texts(".amt b")).toEqual(["Auto-Merge is on"]);
  await click(branch);
  await wait(300);
  expect(await rows()).toEqual(["Pull request 413, open", "Auto-Merge"]);

  await open("scene=reading&github=servo&asks");
  await click(branch);
  await click('[aria-label="Branch"] [role=switch]');
  await wait(300);
  await isLevel("what the owner has to know first, in the menu of the branch", true);
  await click('[aria-label="Branch"] .ch', "Turn it on");
  await wait(300);
  expect(await page.run(() => document.querySelector('[aria-label="Branch"] [role=switch]')!.getAttribute("aria-checked"))).toBe("true");
  await isLevel("Auto-Merge in the menu of the branch", true);

  await open("scene=reading&github=servo&unchanged&branch=main");
  await click(".side .row", "Fix flaky login test");
  await click(branch);
  await wait(600);
  expect(await rows()).toEqual([]);
});

test("without work of its own a session offers no pull request", async () => {
  const start = async (more: string) => {
    await open(`scene=reading&github=servo${more}`);
    await click(".side .row", "Fix flaky login test");
    await showPanel();
    await wait(400);
    await tab("Pull requests");
    await wait(700);
  };
  const offered = async () => {
    const button = (await texts(".pbn")).length;
    await click('header button[aria-label="More"]');
    await wait(500);
    const rows = await texts('.pop.on[aria-label="More"] .opt');
    return { button, row: rows.filter((it) => it.includes("Create PR")).length };
  };
  await start("");
  expect(await offered()).toEqual({ button: 1, row: 1 });
  await start("&unchanged");
  await isLevel("the pull requests, with nothing to create one for");
  expect(await offered()).toEqual({ button: 0, row: 0 });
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
  await showPanel();
  await wait(400);
  await tab("Pull requests");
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
  await click('button[aria-label="New session in Public API"]');
  await isLevel("what a session can start from", true);
  for (const name of ["A branch", "A pull request", "An existing worktree"]) {
    await click('[role="menu"][aria-label="New session"] .opt', name);
    await isLevel(name, true);
    await click('[role="menu"][aria-label="New session"] .opt');
  }
});

test("the line over the pull requests starts where the list does, also in the whole window", async () => {
  await open("scene=reading&github=servo");
  await showPanel();
  await tab("Pull requests");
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

test("the menu of a project low in the window stands above its button, where a second click goes", async () => {
  await open("scene=reading&github=servo");
  const button = 'button[aria-label="New session in Public API"]';
  const at = () => page.run((css: string) => {
    const { top, bottom } = document.querySelector(css)!.getBoundingClientRect();
    const menu = document.querySelector('[role="menu"][aria-label="New session"]')?.getBoundingClientRect();
    return { top, bottom, menu: menu ? { top: menu.top, bottom: menu.bottom } : null };
  }, button);
  await page.size(1280, Math.round((await at()).bottom) + 160);
  await page.move((await page.run(look, ".wsh .wsn", "Public API", false))!);
  await click(button);
  await until("the menu is there", () => !!document.querySelector('[role="menu"][aria-label="New session"]'));
  await wait(300);
  const { top, menu } = await at();
  await page.size(1440, 900);
  expect(Math.round(top - menu!.bottom)).toBe(6);
});

test("a link to a pull request is its number in a sentence, and a row on a line of its own", async () => {
  await open("scene=links&github=servo");
  await until("the rows say how they stand", () => [...document.querySelectorAll(".lkr")].some((it) => it.textContent!.includes("3 of 5 checks")));
  expect(await texts(".lkp")).toEqual(["#409", "#409", "tools#12", "#407"]);
  expect(await texts(".lkr")).toEqual(["Limit requests per API key #412 1 failed +44 −2", "Log slow queries #405 3 of 5 checks +1 −0", "Update 5 packages website#88", "Say when a webhook delivery is given up #401 Merged +1 −0"]);
  await isLevel("links to pull requests", true);
  await page.move(await page.run(() => {
    const box = document.querySelectorAll(".lkp")[1]!.getBoundingClientRect();
    return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  }));
  await until("the card opens", () => !!document.querySelector(".lkc dl"));
  expect((await texts(".lkc"))[0]).toContain("Waits for your review");
  await isLevel("the card of a link to a pull request", true);
  await click(".lkr", "Log slow queries");
  await until("it is in the panel", () => document.querySelector("aside .prt")?.textContent?.includes("#405") ?? false);
});

test("without a sign-in to GitHub, links to pull requests stay small", async () => {
  await open("scene=links&github=out");
  await wait(300);
  expect(await texts(".lkr")).toEqual([]);
  expect((await texts(".lkp")).length).toBe(8);
  await isLevel("links to pull requests without a sign-in", true);
});

test("a pull request that the model opened in its own way", async () => {
  for (const asks of ["", "&asks"]) {
    await open(`scene=offered&github=servo${asks}`);
    await until("it has its title", () => !!document.querySelector(".pof b"));
    await isLevel("the offer");
    await click(".pof .ch", "Turn on Auto-Merge");
    if (asks) {
      await until("it asks first", () => !!document.querySelector(".pof .pagr"));
      await isLevel("what it asks first");
      await click(".pof .ch", "Turn it on");
    }
    await until("it is on", () => !!document.querySelector(".pofo"));
    await isLevel("the offer that was taken");
  }
  await click(".poft");
  await until("it is open beside", () => !!document.querySelector("aside .prt"));
});
