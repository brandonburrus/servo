import { expect, test } from "vitest";
import { look, wait } from "./app";
import { click, isLevel, isUnder, open, pick, page, texts, until, tab } from "./screens";

/** The screens that no other `screens-*.test.ts` has. A new screen, menu, or dialog gets a line in one of them. */

test.each(["first", "nomodel", "refused", "thought", "working", "files", "named", "agents", "agent-asks", "asking", "question", "failed", "trust", "gfm", "reading", "page", "began", "chat", "woken"])("the conversation: %s", async (scene) => {
  await open(`scene=${scene}`);
  await isLevel(scene);
});

test("several questions are answered one after another, and one that waits is opened and closed", async () => {
  await open("scene=questions");
  await isLevel("the first of several questions");
  await click(".ask .choice", "SQLite");
  await until("the second has its preview beside it", () => {
    const [list, preview] = [".qcols>div:first-child", ".qcols .qpv"].map((css) => document.querySelector(css)?.getBoundingClientRect());
    return !!list && !!preview && preview.left > list.right && document.querySelector(".qpv")!.textContent!.includes("create table items");
  });
  await isLevel("a question with previews");
  await page.size(700, 860);
  await isLevel("a question with previews in a narrow window");
  expect(await page.run(() => document.querySelector(".qcols .qpv")!.getBoundingClientRect().top - document.querySelector(".qcols>div")!.getBoundingClientRect().bottom)).toBeGreaterThan(0);
  await page.size(1440, 900);
  await click(".ask .choice", "One row for each order");
  await until("the preview is that of the choice", () => document.querySelector(".qpv")!.textContent!.includes("items json"));
  await click(".ask .ch.go", "Choose");
  await click(".ask .ch", "Leave out");
  await until("the summary says what is missing", () => document.querySelectorAll(".qsum .no").length === 1 && document.querySelector(".ask .ch.go")?.textContent === "Send 2 of 3");
  await isLevel("the summary of the answers");
  expect(await page.run(() => document.querySelector(".qrow.looks pre")?.textContent ?? "")).toContain("items json");
  await click(".qrow .tx", "Change");
  await until("its question is there again", () => document.querySelector(".ask h2")?.textContent === "Which database should the orders go to?");
  await click(".qts button", "Naming");
  await click(".ask .ch", "Leave out");
  await until("the answers are there again", () => document.querySelectorAll(".qrow").length === 3);

  await open("scene=later");
  await until("it is closed", () => !!document.querySelector(".qlater"));
  await isLevel("a question that waits");
  await click(".qlater .ch", "Answer");
  await until("it is open", () => !document.querySelector(".qlater") && !!document.querySelector(".ask h2"));
  await isLevel("a question that waited");
  await click(".ask .tx", "Later");
  await until("it is closed again", () => !!document.querySelector(".qlater"));
});

test("each kind of diagram is drawn and fits beside the text", async () => {
  await open("scene=diagrams");
  await until("all but the broken one are drawn", () => document.querySelectorAll("[data-dia=drawn] svg[role=img]").length === document.querySelectorAll("[data-dia]").length - 1);
  expect(await page.run(() => [...document.querySelectorAll(".diap")].filter((it) => it.scrollWidth > it.clientWidth + 1).map((it) => it.textContent!.slice(0, 7)))).toEqual(["Request"]);
});

test("a question in Markdown has its diagram and what it asks in view, also where there is little room", async () => {
  await open("scene=written");
  await until("the diagram is drawn", () => !!document.querySelector(".qmd [data-dia=drawn] svg[role=img]"));
  await isLevel("a question in Markdown");
  for (const [width, height] of [[1440, 900], [900, 620]] as const) {
    await page.size(width, height);
    const [title, last, top] = await page.run(() => [
      document.querySelector(".ask h2")!.textContent, document.querySelector(".ask .choice:last-child")!.getBoundingClientRect().bottom - innerHeight, document.querySelector(".ask")!.getBoundingClientRect().top,
    ] as const);
    expect(title).toBe("Which way should an upload take?");
    expect(last, `the choices at ${height}`).toBeLessThan(0);
    expect(top, `the card at ${height}`).toBeGreaterThan(0);
  }
  await isLevel("a question in Markdown in a small window");
  await open("scene=drawn");
  await until("the preview is a diagram", () => !!document.querySelector(".qpm [data-dia=drawn]"));
  await isLevel("a choice that is drawn");
  expect(await page.run(() => {
    const [name, mark] = [".choice .chn>span", ".choice .chn>em"].map((it) => document.querySelector(it)!.getBoundingClientRect());
    return Math.abs(name!.top + name!.height / 2 - mark!.top - mark!.height / 2);
  }), "Recommended is on the line of the choice's name").toBeLessThan(2);
  // So narrow that the diagram is drawn smaller.
  await page.size(1000, 900);
  await until("there is more of it to see", () => !!document.querySelector('.qpm button[aria-label="Show the whole diagram"]'));
  const drawn = await page.run(() => document.querySelector(".qpm svg[role=img]")!.getBoundingClientRect().width);
  // The buttons of a block show under the pointer.
  await page.move(await page.run(() => {
    const { left, top, width, height } = document.querySelector(".qpm .cb")!.getBoundingClientRect();
    return { x: left + width / 2, y: top + height / 2 };
  }));
  await click('button[aria-label="Show the whole diagram"]');
  await until("the whole diagram is as large as the window lets it be", () => document.querySelector("dialog .diaw")!.getBoundingClientRect().height > innerHeight * 0.7);
  expect(await page.run(() => getComputedStyle(document.querySelector("dialog")!).backgroundColor), "it has a ground").not.toBe("rgba(0, 0, 0, 0)");
  // It is measured once the dialog has its size, so the first picture can be smaller.
  for (let n = 0; n < 40 && (await page.run(() => document.querySelector("dialog svg[role=img]")!.getBoundingClientRect().width)) <= drawn; n += 1) await new Promise((done) => setTimeout(done, 50));
  expect(await page.run(() => document.querySelector("dialog svg[role=img]")!.getBoundingClientRect().width)).toBeGreaterThan(drawn);
  await isLevel("the whole diagram", true);
  await click('dialog button[aria-label="Close"]');
  await until("it is closed", () => !document.querySelector("dialog .diaw"));
  await click(".ask .choice", "Begin again");
  await until("the preview is a table", () => !!document.querySelector(".qpm table"));
  await isLevel("a choice with a table");
});

test("what a command began is a card, also where there is little room", async () => {
  await open("scene=began&widgets=line");
  await until("the widget is in its card", () => !!document.querySelector(".sym .syo.on .syw") && document.querySelectorAll(".sym").length === 9);
  // What it leads to waits for the list of the sessions.
  await until("the handoff says what it was for", () => !!document.querySelector<HTMLElement>(".sym.sy-c1 .syt")?.innerText.startsWith("The refund page"));
  await isLevel("cards of commands");
  await page.size(700, 700);
  await isLevel("cards of commands in a narrow window");
  expect(await page.run(() => [...document.querySelectorAll(".sym")].filter((it) => it.getBoundingClientRect().right > innerWidth || it.scrollWidth > it.clientWidth + 1).length)).toBe(0);
  await page.size(1440, 900);
  await click(".sym .syf");
  await until("the other session is there", () => !document.querySelector(".sym.sy-c1"));
});

test("skills and agents that a message names stand in its sentence", async () => {
  await open("scene=several");
  await until("each is marked", () => document.querySelectorAll(".stk .sycn").length === 7);
  await isLevel("messages with skills and agents");
  const marks = await page.run(() => [...document.querySelectorAll(".stk")].map((it) => {
    const [icon, name] = [it.querySelector("svg")!.getBoundingClientRect(), it.querySelector(".sycn")!.getBoundingClientRect()];
    return { isOnLine: Math.abs(icon.top + icon.height / 2 - name.top - name.height / 2) < 4, isSame: getComputedStyle(it.querySelector(".sycn")!).color === getComputedStyle(it).color };
  }));
  expect(marks).toEqual(Array(7).fill({ isOnLine: true, isSame: true }));
});

test("each menu, the search, and the page with all sessions", async () => {
  await open("scene=thought");
  for (const name of ["New", "Group, sort and filter", "Model", "Effort", "Permission mode", "Add to the message", "More pages, 2 automations need you"]) {
    await click(`button[aria-label="${name}"]`);
    await isLevel(name, true);
    await page.press("Escape");
    await wait(250);
  }
  await pick("search");
  await isLevel("search everything", true);
  await page.press("Escape");
  await wait(250);
  await click('header button[aria-label="More"]');
  await isLevel("what can be done with the session in view", true);
  await page.press("Escape");
  await wait(250);
  await click(".hgo");
  await isLevel("all sessions");
  await click(".wsh:not(.chh) .wsn");
  await isLevel("the sessions of one project");
  for (const name of ["Project", "State", "Group by"]) {
    await click(`button[aria-label^="${name}:"]`);
    await isLevel(name, true);
    await page.press("Escape");
    await wait(250);
  }
});

test("menus stand under their buttons, at one distance", async () => {
  await open("scene=thought");
  await isUnder('.side1 button[aria-label="New"]');
  await isUnder('button[aria-label="Group, sort and filter"]');
  await isUnder('header .grp button[aria-label="More"]');
  await isUnder('header .grp button[aria-label^="Branch"]');
  await click('button[aria-label="Hide the sidebar"]');
  await isUnder('header button[aria-label="New"]', "left");
  await open("scene=agents");
  await isUnder("[data-jobs]");
});

test("the buttons on a project's row have the same room on each side", async () => {
  await open("scene=thought");
  await page.move((await page.run(look, ".wsh:not(.chh)", null, false))!);
  await until("they are there", () => getComputedStyle(document.querySelector(".wsh:hover .acts")!).opacity === "1");
  await isLevel("a project under the pointer");
});

test("the chats have a section of their own, and one can become a project", async () => {
  await open("scene=chat");
  await page.move((await page.run(look, ".chh", null, false))!);
  await until("its button is there", () => getComputedStyle(document.querySelector(".chh:hover .acts")!).opacity === "1");
  await isLevel("the chats under the pointer");
  // Its heading looks like that of the projects, and its rows begin where theirs do.
  const lefts = await page.run(() => [".chh .wsn", ".sech .hgo", ".row .ttl"].map((it) => {
    const range = document.createRange();
    range.selectNodeContents(document.querySelector(it)!);
    return Math.round(range.getBoundingClientRect().left);
  }));
  expect(new Set(lefts).size).toBe(1);
  expect(await page.run(() => !!document.querySelector('header [aria-label^="Branch"]'))).toBe(false);
  const button = 'header button[aria-haspopup="dialog"]';
  await isUnder(button, "left");
  await click(button);
  await page.type("Rate limits");
  await page.press("Enter");
  await until("it is a project with its files beside it", () => !document.querySelector('header button[aria-haspopup="dialog"]') && !!document.querySelector(".slot.panel:not(.shut)"));
  await isLevel("a chat that became a project");
  await open("scene=thought");
  await page.move((await page.run(look, ".chh", null, false))!);
  await click('button[aria-label="New chat"]');
  await isLevel("a new chat");
  await click('button[aria-label="Project"]');
  await isLevel("where a new chat can go", true);
  await page.press("Escape");
  await click(".chh .wsn");
  await isLevel("all chats");
  await click('button[aria-label="Show the chats"]');
  await isLevel("folded chats");
});

test("the first start offers a new project and a chat", async () => {
  await open("scene=first");
  await click(".pick1", "New project…");
  await isLevel("a new project at the first start", true);
  await page.press("Escape");
  await until("the dialog closes", () => !document.querySelector("dialog[open]"));
  await click(".pick1", "Just chat");
  await isLevel("the provider without a folder");
});

test("projects fold: one alone, and all of them with their heading", async () => {
  await open("scene=thought");
  const tops = () => page.run(() => [...document.querySelectorAll(".wsh:not(.off,.chh)")].map((it) => it.getBoundingClientRect().top).sort((a, b) => a - b));
  const count = (await tops()).length;
  expect(count).toBeGreaterThan(2);
  for (let n = 0; n < count; n++) await page.run((n) => document.querySelectorAll<HTMLElement>(".wsh:not(.chh) .wfo")[n]!.click(), n);
  await isLevel("folded projects");
  // Without sessions between them they stand like any rows.
  const folded = await tops();
  expect(folded.slice(1).map((it, n) => Math.round(it - folded[n]!))).toEqual(folded.slice(1).map(() => 32));
  await click('button[aria-label="Show the projects"]');
  await isLevel("all projects folded");
  expect(await tops()).toEqual([]);
  await click('button[aria-label="Show the projects"]');
  await isLevel("projects shown again");
  expect(await tops()).toEqual(folded);
  // The rows at the bottom are as wide as those of the list, the last with the button for more pages.
  await click(".rf-grid");
  for (const name of ["Automations", "Usage"]) await pin(name);
  await page.press("Escape");
  const widths = await page.run(() => [...document.querySelectorAll(".at-foot > *, .wsh:not(.off)")].map((it) => it.getBoundingClientRect().width));
  expect(new Set(widths).size).toBe(1);
});

test("the card beside a session has two lines of its latest reply", async () => {
  await open("scene=thought");
  await page.move((await page.run(look, ".row", "Rate limiter", false))!);
  await until("the card is there", () => !!document.querySelector(".hcard.on .hsay"));
  const { lines, ground } = await page.run(() => {
    const it = document.querySelector<HTMLElement>(".hsay")!;
    it.textContent = "Many words of a long reply. ".repeat(30);
    const { lineHeight, backgroundColor } = getComputedStyle(it);
    return { lines: it.clientHeight / parseFloat(lineHeight), ground: backgroundColor };
  });
  expect(lines).toBe(2);
  expect(ground).toBe("rgba(0, 0, 0, 0)");
  await page.move({ x: 900, y: 400 });
});

test("the list after an @ has files and agents, one heading for each, and one lit row", async () => {
  await open("scene=thought");
  // A click can miss the field, since the side panel opens by itself and makes it narrower.
  await until("the field has the focus", () => !!document.activeElement?.matches(".mdin"));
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
  for (const query of ["quick=menu", "quick=menu&calm", "quick=quick", "quick=quick&quote", "quick=quick&folder"]) {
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

test("the large message field, with its menu and its lists", async () => {
  await open("scene=named&github=servo");
  await until("the field has the focus", () => !!document.activeElement?.matches(".mdin"));
  expect(await page.run(() => !!document.querySelector(".widen"))).toBe(false);
  await page.type("one");
  for (const it of ["two", "three"]) {
    await page.press("Shift", "Enter");
    await page.type(it);
  }
  await until("it can be made larger", () => !!document.querySelector(".widen"));
  await isLevel("three lines in the message field");
  await click(".widen");
  await until("it is large", () => !!document.activeElement?.closest(".ppage"));
  await wait(400);
  await isLevel("the large message field", true);
  await click(".ppst");
  await isLevel("more formatting", true);
  await page.press("Escape");
  await page.type(" &");
  await until("the sessions are there", () => [...document.querySelectorAll<HTMLElement>(".ppage .lst.open .mh")].some((it) => it.innerText === "Other projects"));
  await isLevel("the sessions in the large message field", true);
  await page.press("Escape");
  await page.press("Escape");
  await until("it is small again", () => !document.querySelector(".ppage"));
});

test("a card under each name in a message", async () => {
  await open("scene=named&github=servo");
  const over = async (name: string, says: string, has = "b") => {
    await page.move({ x: 700, y: 880 });
    await until("no card is open", () => !document.querySelector(".lkc"));
    await page.move(await page.run((name) => {
      const it = [...document.querySelectorAll<HTMLElement>(".me .fm, .me .stk")].find((it) => `${it.innerText} ${it.dataset.says ?? ""} ${it.querySelector<HTMLElement>("[data-says]")?.dataset.says ?? ""}`.includes(name))!;
      const box = it.getClientRects()[0]!;
      return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
    }, name));
    await expect.poll(async () => (await texts(`.lkc:has(${has})`))[0] ?? "", { timeout: 5000 }).toContain(says);
    await isLevel(`the card of ${name}`, true);
  };
  await over("ratelimit.rs", "src/ratelimit.rs", ".lkcode");
  await over("requests.png", "48 KB", "img");
  await over("398", "One client can take all the workers #398 Open issue");
  await over("Export invoices", "git push origin csv-export:main Project Billing Branch csv-export", ".cmd");
  await over("Add Endpoint", "Adds an endpoint with its tests and docs.", "dl");
  await over("Test Writer", "Writes tests for one module. Use before a refactor.", "dl");
});

test("the tabs of open files, and the list of all", async () => {
  await open("scene=thought");
  await tab("Files");
  await wait(400);
  await isLevel("one file");
  for (const name of ["Cargo.toml", ".gitignore", "README.md", "src", "src/router.rs", "src/limit.rs", "src/main.rs", "src/auth.rs"]) {
    await click(`.nd[title="${name}"]`, null, name === "src" ? 1 : 2);
  }
  await isLevel("many files");
  await page.move((await page.run(look, '.nd[title="src/router.rs"]', null, false))!);
  await isLevel("a file under the pointer");
  await isUnder('button[aria-label="All open files"]');
  await isUnder('aside button[aria-label="More"]');
  await tab("Changes");
  await isUnder("aside .lh .tx[aria-expanded]", "left");
});

test("the inspector, in each view, form and width", async () => {
  await open("scene=thought");
  // A click can miss the button, since the side panel opens by itself and moves it.
  await until("the side panel is open", () => !!document.querySelector("aside .tabs .sg"));
  await until("it stands still", () => !document.getAnimations().some((it) => it.playState === "running" && it.effect?.getTiming().iterations !== Infinity));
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

test("what waits for the owner, over the field and at the bottom of a new session", async () => {
  await open("scene=thought&attention=reviewer,backup,automations,memories,suggestions");
  const line = async () => (await texts(".atl-l"))[0];
  expect(await line()).toMatch(/^The permission reviewer is not answering Choose another 4 more$/u);
  await isLevel("the attention line");
  await click(".atl-m");
  await isLevel("all that waits", true);
  await click(".atl-p .atl-x");
  await until("one is put away", () => document.querySelectorAll(".atl-r").length === 3);
  await page.press("Escape");
  await until("the list closes", () => !document.querySelector(".atl-p.on"));
  await page.size(900, 700);
  await click('button[aria-label="Hide the sidebar"]');
  await until("a session that waits is there", () => !!document.querySelector<HTMLElement>(".atl-l")?.innerText.includes("needs you"));
  await isLevel("the attention line in a narrow window");
  await page.size(1440, 900);
  await open("scene=reading&github=servo");
  await until("the failed check is there", () => !!document.querySelector<HTMLElement>(".atl-l")?.innerText.includes("1 check failed on #412"));
  await open("scene=thought&attention=automations,memories");
  await page.run(() => (window as never as { pick: (it: string) => void }).pick("new"));
  await until("it stands over the tip", () => {
    const [line, tip] = [".foot .atl-l", ".foot .tip"].map((css) => document.querySelector(css)?.getBoundingClientRect());
    return !!line && !!tip && line.bottom < tip.top && innerHeight - tip.bottom < 40;
  });
  await isLevel("the attention line of a new session");
  await click(".atl-m");
  await isLevel("all that waits in a new session", true);
  await page.press("Escape");
  // News goes by itself once the pointer is elsewhere, and makes room for the next.
  await page.move({ x: 700, y: 200 });
  const giveUp = Date.now() + 15_000;
  while (!(await line())?.startsWith("2 memories")) {
    if (Date.now() > giveUp) throw new Error("never: the news goes");
    await wait(200);
  }
});

test("a plan is read, put aside, sent back, and followed", async () => {
  await open("scene=plan");
  await until("it has a tab", () => document.querySelector(".panel .tabs .sg.on .nm")?.textContent === "Plan" && document.querySelector(".plan-chip[data-on=true]")?.textContent === "PlanNeeds you");
  await until("its first tasks are under the title", () => document.querySelectorAll(".plan-text .tasks .tk").length === 7 && document.querySelector(".plan-rest")?.textContent === "Show 2 more");
  await isLevel("a plan to review");
  await page.run(() => document.querySelector(".plan-text button.a")!.scrollIntoView({ block: "center" }));
  await wait(200);
  await click(".plan-text button.a", "measurements");
  await until("the link leads to the other part", () => document.querySelector(".plan-top .tmt.on .cut")?.textContent === "timings.md");
  await isLevel("a file of a plan");
  await click(".plan-top .tbn", "startup.png");
  await until("the picture is there", () => (document.querySelector<HTMLImageElement>(".plan-picture img")?.naturalWidth ?? 0) > 0);
  await isLevel("a picture of a plan");
  await click(".plan-top .tbn", "Plan");
  // The part is where it was left, at the link.
  await page.run(() => document.querySelector(".plan-rest")!.scrollIntoView({ block: "center" }));
  await wait(200);
  await click(".plan-rest");
  await until("all tasks are there", () => document.querySelector(".plan-top .tmt.on .cut")?.textContent === "Tasks" && document.querySelectorAll(".plan-text .tk").length === 9);
  await click(".plan-arrow");
  await until("the other ways are open", () => document.querySelectorAll(".plan-ways.on .plan-way").length === 2);
  await isLevel("the other ways to approve", true);
  await click(".veil");
  await click(".plan-acts .ch", "Send back with notes");
  await until("it asks what to change", () => document.activeElement === document.querySelector(".plan-foot textarea") && document.querySelector<HTMLTextAreaElement>(".plan-foot textarea")!.placeholder === "What should Servo change?");
  await page.type("Keep the old files for a month");
  await until("the answer says that there are notes", () => document.querySelector(".plan-acts .pbn.go")?.textContent === "Approve with notes");
  await page.size(1120, 860);
  await isLevel("a plan where the side panel is narrow");
  await page.size(700, 860);
  await until("it is over the conversation", () => !!document.querySelector(".plan-over .plan-page") && document.querySelector<HTMLTextAreaElement>(".plan-over textarea")!.value !== "");
  await isLevel("a plan in a narrow window");
  await page.size(1440, 900);
  await click(".panel .cvx");
  await until("it is put aside", () => !document.querySelector(".plan-page") && !!document.querySelector(".plan-chip[data-on=true] .dot"));
  await isLevel("a plan that waits");

  await open("scene=plan");
  await click(".plan-acts .ch", "Send back with notes");
  await page.type("Keep the old files for a month");
  await click(".plan-acts .ch", "Send back with notes");
  await until("the plan can still be read", () => document.querySelector(".plan-chip")?.textContent === "Planning" && !!document.querySelector(".plan-text .md") && !document.querySelector(".plan-foot"));
  await until("the notes went with the answer", () => document.querySelector("main .mdin")?.textContent === "");
  await isLevel("a plan that Servo changes");

  await open("scene=plan-changes");
  await until("what changed is marked", () => document.querySelectorAll(".plan-change").length === 2 && /^Show \d more, 2 new/.test(document.querySelector(".plan-rest")?.textContent ?? ""));
  await isLevel("a changed plan");

  await open("scene=plan-works");
  await until("it says how far it is", () => document.querySelector(".plan-chip[data-on=true]")?.textContent === "Plan4 of 7, 1 failed");
  await isLevel("a plan at work");
  await click("button.plq");
  await until("the notes are shown", () => document.querySelector(".grow.on .plb")?.textContent === "Keep the old files for a month.");
  await click(".plan-chip");
  await until("the plan can be read", () => !!document.querySelector(".plan-text .md") && document.querySelectorAll(".plan-text .tk").length === 7 && !document.querySelector(".plan-foot"));
  await until("only what is done is struck through", () => document.querySelectorAll(".plan-text .tk del").length === 5 && !document.querySelector(".plan-text .tkm.failed + span del"));
  await isLevel("a plan at work to read");
  await open("scene=plan-over");
  await until("it says so", () => document.querySelector(".plq:last-of-type")?.textContent?.startsWith("Plan completed") === true && !document.querySelector(".plan-chip[data-on=true]"));
  await isLevel("a plan that is completed");
});

test("the sessions that call the owner: three cards, and how many more there are", async () => {
  const cards = () => page.run(() => [...document.querySelectorAll(".needs")].map((it) => /is-(\w+)/.exec(it.className)![1]!).sort().join());
  await page.size(1440, 1400);
  await open("scene=thought&github=servo&calls=question,plan,warning,error");
  expect(await cards()).toBe("permission,plan,question");
  await isLevel("three cards");
  await click("nav button", "Show 3 more");
  await until("all are there", () => document.querySelectorAll(".needs .as button").length === 4);
  // A session comes to lie under the pointer, and its card would open when this takes long.
  await page.move({ x: 900, y: 400 });
  expect(await cards()).toBe("error,error,permission,plan,question,warning");
  await isLevel("all cards");
  await click(".needs.is-warning .nm");
  await until("the pull request is there", () => !!document.querySelector<HTMLElement>("aside")?.innerText.includes("Read the settings once a minute"));
  await click("nav button", "Show fewer");
  await until("three are left", () => document.querySelectorAll(".needs").length === 3);
  await page.size(1440, 900);
});

test("what a session calls the owner for has one icon in every place", async () => {
  const query = "scene=thought&github=servo&calls=question,plan,warning,error";
  const icons = (within: string) => page.run((within: string) => [...document.querySelectorAll(`${within} .calls`)].map((it) => it.getAttribute("aria-label")).join(), within);
  await page.size(1440, 900);
  await open(query);
  await pick("search");
  await until("the search is open", () => !!document.querySelector(".pal .hit"));
  expect(await icons(".pal")).toBe("Question,Plan,Permission");
  await isLevel("the search", true);
  await page.type("billing");
  await until("the project's name finds them too", () => document.querySelectorAll(".pal .calls").length === 2);
  await page.press("Escape");
  await click('button[aria-label="Hide the sidebar"]');
  await until("the line is there", () => !!document.querySelector(".atl-m"));
  await click(".atl-m");
  await until("the others are open", () => !!document.querySelector(".atl-p.on"));
  expect(await icons(".atl-l")).toBe("Question");
  expect(await icons(".atl-p")).toBe("Plan,Permission,Error,Error,Warning");
  await isLevel("all that call, without the sidebar", true);
  for (const what of ["menu", "quick"]) {
    await open(`quick=${what}`);
    expect(await icons(what === "menu" ? ".bmenu" : ".qlist")).toBe("Permission,Question,Plan,Warning,Error");
  }
});

test("the conversation slides with the sidebar and the side panel, in line with the message field", async () => {
  await page.size(1440, 900);
  await open("scene=thought");
  await until("the panel is there", () => !!document.querySelector('aside button[aria-label="Hide the side panel"]'));
  await wait(500);
  for (const name of ["Hide the sidebar", "Show the sidebar", "Hide the side panel", "Show the side panel"]) {
    const ways = await page.run(async (name: string) => {
      const left = (css: string) => document.querySelector(css)!.getBoundingClientRect().left;
      // Each one is held and put to the same moments, so a slow machine measures the same.
      const held: Animation[] = [];
      const { animate } = Element.prototype;
      Element.prototype.animate = function (...how) {
        const it = animate.apply(this, how);
        it.pause();
        held.push(it);
        return it;
      };
      [...document.querySelectorAll<HTMLElement>(`button[aria-label="${name}"]`)].find((it) => it.checkVisibility())!.click();
      for (let n = 0; n < 3; n++) await new Promise(requestAnimationFrame);
      Element.prototype.animate = animate;
      const all = [0, 70, 140, 210, 279].map((time): [text: number, field: number] => {
        for (const it of held) it.currentTime = time;
        return [left(".read>.col"), left(".dock>.col")];
      });
      for (const it of held) it.finish();
      await new Promise((done) => setTimeout(done, 400));
      return all;
    }, name);
    // It is on its way, and not simply there.
    expect(new Set(ways.map(([text]) => Math.round(text))).size, name).toBeGreaterThan(1);
    for (const [text, field] of ways) expect(Math.abs(text - field), name).toBeLessThan(2);
  }
});

test("in full screen the sidebar's button is over the icon of the search, also while the sidebar is hidden", async () => {
  const middle = (name: string) => page.run((name: string) => {
    const it = [...document.querySelectorAll(`button[aria-label="${name}"]`)].find((it) => it.checkVisibility())!.querySelector("svg")!.getBoundingClientRect();
    return it.left + it.width / 2;
  }, name);
  await page.size(1440, 900);
  for (const zoom of ["1", "1.5"]) {
    await open("scene=thought");
    await page.run((zoom: string) => {
      const all = document.querySelector<HTMLElement>(".sv")!;
      all.style.setProperty("--zoom", zoom);
      (window as unknown as { fill: (isFull: boolean) => void }).fill(true);
    }, zoom);
    await wait(300);
    const search = await page.run(() => {
      const it = document.querySelector(".nfind svg")!.getBoundingClientRect();
      return it.left + it.width / 2;
    });
    expect(Math.abs((await middle("Hide the sidebar")) - search), zoom).toBeLessThan(1);
    await click('button[aria-label="Hide the sidebar"]');
    await wait(600);
    expect(Math.abs((await middle("Show the sidebar")) - search), zoom).toBeLessThan(1);
    await click('button[aria-label="Show the sidebar"]');
    await wait(600);
  }
});

/** Click on the pin of a page, which shows under the pointer, in the menu or with `isOut` in the sidebar. */
const pin = async (name: string, isOut = false) => {
  await expect.poll(async () => {
    const at = await page.run(look, isOut ? ".at-foot .at-nav" : ".rf-pages .opt", name, false);
    if (at) await page.move(at);
    return !!at;
  }).toBe(true);
  await click(`[aria-label="${isOut ? "Unpin" : "Pin"} ${name}"]`);
};

test("a page is pinned to the sidebar, and goes back into the menu", async () => {
  await open("scene=thought");
  const pages = () => texts(".at-foot .at-nav");
  const others = () => texts(".rf-pages .opt");
  expect(await pages()).toEqual(["Settings"]);
  await isLevel("no page is pinned");
  await click(".rf-grid");
  await pin("Usage");
  await pin("Automations");
  // The menu stays open for the next one.
  expect(await others()).toEqual(["Workflows", "Memory 1", "Reflection 4"]);
  expect(await pages()).toEqual(["Automations 2", "Usage", "Settings"]);
  await page.press("Down");
  await page.press("Right");
  await page.press("Enter");
  await until("the keys pin one too", () => document.querySelectorAll(".at-foot .at-nav").length === 4);
  await isLevel("the menu beside what is pinned", true);
  await page.press("Escape");
  await isLevel("pages that are pinned");
  // What needs the owner says so at its own row now.
  const calls = () => page.run(() => !!document.querySelector(".rf-grid .pgn"));
  expect(await calls()).toBe(false);
  await pin("Automations", true);
  expect(await pages()).toEqual(["Workflows", "Usage", "Settings"]);
  expect(await calls()).toBe(true);
  await click(".rf-grid");
  for (const name of await others()) await pin(name.replace(/ \d+$/, ""));
  await until("without others there is no menu", () => !document.querySelector(".rf-grid") && !document.querySelector(".rf-pages.on"));
  await isLevel("every page is pinned");
});

test("the search of the sidebar leaves what fits, and opens the first", async () => {
  await open("scene=thought");
  const shown = () => page.run(() => [...document.querySelectorAll<HTMLElement>(".side1 .wsh:not(.off) .wsn, .side1 :is(.row,.nm)[data-id], .side1 .sech")]
    .filter((it) => it.checkVisibility({ opacityProperty: true })).sort((a, b) => a.getBoundingClientRect().top - b.getBoundingClientRect().top).map((it) => it.dataset.id ?? it.textContent));
  const before = await shown();
  await click('button[aria-label="Show the projects"]');
  await click(".nfind input");
  await page.type("rate LIM");
  await wait(400);
  expect(await shown()).toEqual(["Projects", "Public API", "rate"]);
  await isLevel("the search of the sidebar");
  await page.press("Enter");
  await until("the first is open", () => document.querySelector('.side1 [data-id="rate"]')?.closest("[aria-current=true]") !== null);
  await click(".nfind input");
  await page.press("Escape");
  await wait(400);
  expect((await shown()).length).toBeLessThan(before.length);
  await click('button[aria-label="Show the projects"]');
  await wait(400);
  expect(await shown()).toEqual(before);
  await click(".nfind input");
  await page.type("nothing has this");
  await until("it says so", () => document.querySelector(".side1")!.textContent!.includes("No session matches"));
  await isLevel("a search of the sidebar that finds nothing");
  await click('[aria-label="Clear the search"]');
  expect(await shown()).toEqual(before);
  expect(await page.run(() => document.activeElement?.getAttribute("aria-label"))).toBe("Search the sidebar");
});
