import { execFileSync } from "node:child_process";
import { expect, test } from "vitest";
import { type App, inApp } from "./app";

const REPLIES = [
  { text: "I look first.", run: ["echo hello", "cat nothing-here"] }, { text: "It is done." },
  { run: ["echo again"] }, { text: "Done again." },
];
const inInspector = (body: (app: App) => Promise<void>, size: [number, number] = [1400, 860]) =>
  inApp({ replies: REPLIES, size }, async (app) => {
    await app.send("Look around");
    await app.says("It is done.");
    // Its words are there before the step has ended, and one that ends while the session is read counts as new.
    await app.says("Completed in");
    app.shell.menu("inspector");
    await app.box(".ilist .stp.on");
    await body(app);
  });
const title = (app: App) => app.page.run(() => document.querySelector<HTMLElement>(".iph h2")?.innerText ?? null);
const chosen = (app: App) => app.page.run(() => document.querySelector<HTMLElement>(".stp.on .cut")?.innerText ?? null);
const focused = (app: App) => app.page.run(() => document.activeElement?.className ?? "");

test("the inspector opens at the newest step with the keyboard on the list, and Done leads back to the message", () =>
  inInspector(async (app) => {
    expect(await title(app)).toBe("It is done.");
    expect(await focused(app)).toContain("ilist");
    await app.page.press("Home");
    await expect.poll(() => title(app)).toBe("Whole session");
    await app.page.press("Down");
    await expect.poll(() => title(app)).toBe("System prompt");
    await app.click(".ilist .cut", "Step 1");
    await app.box(".ipb pre", "echo hello");
    // What was sent is chosen, and stays the form of the next step.
    await app.click(".iph .sg", "Raw request");
    await app.box(".ijs .ln > :last-child", '"messages"');
    await app.click(".ilist .cut", "Step 2");
    await expect.poll(() => title(app)).toBe("Step 2");
    await app.box(".ijs .ln > :last-child", '"messages"');
    await app.click("header button", "Done");
    await app.gone(".ilist");
    await app.page.type("Go on");
    expect(await app.page.run(() => document.querySelector<HTMLElement>(".mdin")!.innerText.trim())).toBe("Go on");
  }));

test("Escape takes back what was typed first, and then leaves", () =>
  inInspector(async (app) => {
    app.shell.menu("find");
    await app.page.type("nothing-here");
    await expect.poll(() => app.page.run(() => document.querySelectorAll(".ilist .stp").length)).toBeLessThan(5);
    await app.page.press("Escape");
    expect(await app.isThere(".ilist")).toBe(true);
    expect(await app.page.run(() => document.querySelector<HTMLInputElement>(".ifind input")!.value)).toBe("");
    await app.page.press("Escape");
    await app.gone(".ilist");
    await app.box(".mdin");
  }));

test("a session that goes on says how many steps are new, and shows them once asked", () =>
  inInspector(async (app) => {
    await app.click("header button", "Done");
    await app.send("Once more");
    await app.says("Done again.");
    // Back goes to the inspector as it was left.
    app.shell.menu("back");
    await app.box(".inew", "3 new steps");
    await app.click(".ilist .cut", "Step 1");
    await app.click(".inew");
    await app.box(".ilist .cut", "Done again.");
    await app.gone(".inew");
    expect(await chosen(app)).toBe("Step 1");
  }));

test("in a narrow window a step takes the place of the list, and Escape brings it back", () =>
  inInspector(async (app) => {
    expect(await app.isThere(".ipp")).toBe(false);
    await app.click(".ilist .cut", "Step 1");
    await app.box(".ipp h2", "Step 1");
    expect(await app.isThere(".ilist")).toBe(false);
    await app.click('button[aria-label="Next step"]');
    await expect.poll(() => title(app)).toBe("Step 2");
    await app.page.press("Escape");
    await app.box(".ilist");
    expect(await chosen(app)).toBe("Step 2");
    await app.page.press("Escape");
    await app.gone(".ilist");
  }, [1100, 800]));

test("the conversation is where it was read after the inspector", () =>
  inApp({ replies: [{ text: Array.from({ length: 90 }, (_, n) => `Paragraph ${n + 1}.`).join("\n\n") }], size: [1300, 800] }, async (app) => {
    await app.send("Begin");
    await app.says("Paragraph 90.");
    await app.page.run(() => {
      const at = [...document.querySelectorAll("main p")].find((it) => it.textContent === "Paragraph 40.")!;
      let box = at.parentElement!;
      while (box.scrollHeight <= box.clientHeight + 1 || !/auto|scroll/.test(getComputedStyle(box).overflowY)) box = box.parentElement!;
      box.scrollTop += at.getBoundingClientRect().top - 300;
    });
    const top = async () => (await app.box("main p", "Paragraph 40.")).top;
    const before = await top();
    expect(before).toBeLessThan(700);
    app.shell.menu("inspector");
    await app.box(".ilist .stp.on");
    await app.page.press("Escape");
    await app.gone(".ilist");
    expect(await top()).toBeCloseTo(before, 0);
  }));

test("the context ring says what fills it, and opens the inspector", () =>
  inApp({ replies: REPLIES.map((it) => ({ ...it, used: 24_000 })), size: [1400, 860], config: { providers: { mock: { models: { scenario: { context_window: 200_000 } } } } } }, async (app) => {
    await app.send("Look around");
    await app.says("Completed in");
    await app.click('[data-room]');
    const shown = () => app.page.run(() => document.querySelector<HTMLElement>(".rmp.on")?.innerText.replace(/\s+/g, " ").trim() ?? "");
    await expect.poll(shown).toMatch(/^12% used 24k \/ 200k (.+ [\d.]+k? <?[\d.]+% )+Open inspector Compact$/);
    for (const part of ["Conversation", "System prompt", "Tools", "Commands"]) expect(await shown()).toContain(`${part} `);
    await app.page.press("Escape");
    await expect.poll(shown).toBe("");
    await app.click('[data-room]');
    await app.click(".rmp.on button", "Open inspector");
    await app.box(".ilist .stp.on");
    await app.click(".ilist .cut", "It is done.");
    await app.box(".ifc dt", "Context after");
    await app.box(".ifc dt", "Added");
  }));

test("the menu of a session inspects it, whichever is in view, and Back leads to what was", () =>
  inApp({ replies: REPLIES, size: [1400, 860] }, async (app) => {
    await app.send("Look around");
    await app.says("Completed in");
    const inspects = async () => {
      await app.box("nav [data-id]");
      await app.page.run(() => {
        const it = document.querySelector("nav [data-id]")!;
        const { left, top } = it.getBoundingClientRect();
        it.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: left + 40, clientY: top + 10 }));
      });
      await app.click('[role="menu"] button', "Inspect");
      await app.box(".ilist .stp.on");
      await expect.poll(() => title(app)).toBe("It is done.");
      expect(await focused(app)).toContain("ilist");
    };
    // The one that is in view.
    await inspects();
    await app.click("header button", "Done");
    await app.gone(".ilist");
    // Another one is in view, and this window never opened the session.
    await app.again();
    app.shell.menu("new");
    await app.gone(".ilist");
    await inspects();
    await app.click('header button[aria-label="Back"]');
    await app.gone(".ilist");
    expect(await app.talk()).not.toContain("It is done.");
  }));

test("what changed a file leads to its step, also once other steps came after it", () =>
  inApp({ replies: [{ run: ["echo one > made.txt"] }, { text: "Made." }, { run: ["true"] }, { text: "Nothing more." }], size: [1500, 860] }, async (app) => {
    execFileSync("git", ["init", "-q"], { cwd: app.world.project });
    await app.send("Make it");
    await app.click("button", "Trust this folder");
    await app.says("Made.");
    await app.send("Go on");
    await app.says("Nothing more.");
    await app.says("Completed in");
    app.shell.menu("changes");
    await app.click("button.why", "Changed by");
    await app.box(".ilist .stp.on");
    await expect.poll(() => title(app)).toBe("Step 1");
    await app.box(".ipb pre", "echo one > made.txt");
    await app.page.press("Escape");
    await app.box("button.why");
  }));
