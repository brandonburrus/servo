import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { type Reply, SERVO } from "../test/world";
import { type App, inApp } from "./app";

const LONG = Array.from({ length: 40 }, (_, n) => `Line ${n} of a long reply.`).join("\n\n");

test("a message is sent, answered, and listed", () =>
  inApp({ replies: [{ run: ["echo hello"] }, { text: "It says **hello**." }, { text: "Again." }] }, async (app) => {
    await app.send("Say hello");
    expect(await app.field()).toMatchObject({ text: "", hasFocus: true });
    await app.says("It says hello.");
    await app.box('nav[aria-label="Sessions"] [data-id]', "The title");
    // The field still has the focus, so the owner can go on.
    await app.page.type("Once more");
    await app.click("button", "Send");
    await app.says("Again.");
    expect((await app.field()).text).toBe("");
  }));

test("a goal is a card that says how it stands, and a skill is marked in its message", () =>
  inApp({ replies: [{ text: "Hello." }, { run: ["sleep 60"] }] }, async (app) => {
    const folder = join(app.world.home, ".servo/skills/greet");
    mkdirSync(folder, { recursive: true });
    writeFileSync(join(folder, "SKILL.md"), "---\nname: greet\ndescription: Greets\n---\nSay hello.");
    await app.send("/greet the team");
    await app.says("Hello.");
    await app.until("the skill is marked", () => document.querySelector(".me .stk .sycn")?.getAttribute("data-says") === "Greet");
    await app.send("/goal the tests pass");
    await app.box(".sym .sys", "Working");
    await app.box(".sym .syb", "The tests pass");
    await app.box(".sym .syp", "Turn 1 of 50");
    await app.send("/goal end");
    await app.box(".sym .sys", "Ended");
    await app.box(".sym .syp", "1 turn");
  }));

test("each skill that a message names is loaded, wherever it stands", () =>
  inApp({ replies: [{ text: "Both." }, { text: "Again." }, { text: "One." }] }, async (app) => {
    for (const name of ["greet", "wave"]) {
      const folder = join(app.world.home, ".servo/skills", name);
      mkdirSync(folder, { recursive: true });
      writeFileSync(join(folder, "SKILL.md"), `---\nname: ${name}\ndescription: Greets\n---\nSay it.`);
    }
    // Before the app knows which skills there are.
    await app.send("/greet /wave the team");
    await app.says("Both.");
    await app.until("both are marked", () => [...document.querySelectorAll(".me .sycn")].map((it) => it.getAttribute("data-says")).join() === "Greet,Wave");
    await app.send("/greet and then /wave.");
    await app.says("Again.");
    // The list offers them there too.
    await app.page.type("Now /wa");
    await app.box('#offered [role="option"]', "wave");
    await app.page.press("Enter");
    await app.until("it is in the sentence", () => document.querySelector(".fbox [contenteditable]")?.textContent === "Now /wave ");
    await app.page.type("at them");
    await app.click("button", "Send");
    await app.says("One.");
    await app.until("all are marked", () => document.querySelectorAll(".me .sycn").length === 5);
    // The model got both with the message that names them.
    expect(app.world.requests()[0]).toMatch(/<skill name=\\"greet\\">.*<skill name=\\"wave\\">/s);
  }));

test("the skills and agents of a project are offered before its first message, and after it", () => {
  const about = (name: string) => `---\nname: ${name}\ndescription: About ${name}.\n---\nDo the ${name}.`;
  const files = { ".servo/skills/sync-main/SKILL.md": about("sync-main"), ".servo/agents/reviewer.md": about("reviewer"), "src/reviewed.ts": "1" };
  return inApp({ files, replies: [{ text: "Hello." }, { text: "Again." }] }, async (app) => {
    // The app still waits for what it asked before the project was trusted.
    app.shell.slow = 1000;
    await app.again();
    execFileSync(SERVO!, ["trust", "grant"], { cwd: app.world.project, env: app.world.env });
    await app.page.type("/sync");
    await app.until("the skill is offered", () => document.querySelector(".lst.open .lrow.on .lnm")?.textContent === "sync-main");
    for (let n = 0; n < 5; n += 1) await app.page.press("Backspace");
    app.shell.slow = 0;
    const drawn = () => app.page.run(() => [...document.querySelectorAll(".cm-content .stk .sycn")].map((it) => (it as HTMLElement).dataset.says));
    for (const answer of ["Hello.", "Again."]) {
      await app.page.type("/sync");
      await app.until("the skill is offered", () => document.querySelector(".lst.open .lrow.on .lnm")?.textContent === "sync-main");
      await app.page.press("Enter");
      await app.page.type("then ask @rev");
      await app.until("the agent is offered before the file", () =>
        [...document.querySelectorAll(".lst.open .lrow .lnm")].map((it) => it.textContent).join().startsWith("reviewer,reviewed.ts"));
      await app.page.press("Enter");
      expect(await drawn()).toEqual(["Sync Main", "Reviewer"]);
      // An agent has the purple of the terminal, and a skill does not.
      const colors = (where: string) => app.page.run((css) => [...document.querySelectorAll(`${css} .stk`)].slice(-2).map((it) => it.classList.contains("agt")), where);
      expect(await colors(".cm-content")).toEqual([false, true]);
      await app.page.press("Enter");
      await app.says(answer);
      expect(await colors(".me")).toEqual([false, true]);
    }
    const [sent] = app.world.requests();
    expect(sent).toContain("Do the sync-main.");
    expect(sent).toContain("agent start --agent reviewer");
  });
});

test("a card is answered with one click", () =>
  inApp({ mode: "manual", replies: [{ run: ["touch made.txt"] }, { text: "Made." }, { run: ["touch other.txt"] }, { text: "Not made." }] }, async (app) => {
    await app.send("Make a file");
    await app.click(".ask button", "Once");
    await app.says("Made.");
    await app.gone(".ask");
    await app.send("Make another");
    await app.click(".ask button", "No");
    await app.gone(".ask");
    await app.says("Not made.");
  }));

/** What has the keyboard: its class, and its text. */
const keyboard = (app: App) => app.page.run(() => {
  const on = document.activeElement as HTMLTextAreaElement;
  return `${on.closest(".ask") ? "card" : on.closest(".fbox") ? "field" : on.tagName}${on.matches(".qcom") ? ` ${on.value}` : ""}`;
});

test("a card takes the place of the message field, and gives it back with the message in it", () =>
  inApp({ mode: "manual", replies: [{ run: ["touch made.txt"] }, { text: "Not made." }, { run: ["ask-user -c A -c B -- Which one?"] }, { text: "C it is." }, { run: ["touch last.txt"] }, { text: "Nothing was made." }] }, async (app) => {
    await app.send("Make a file");
    await app.box(".ask .cmdp");
    await app.gone(".fbox");
    await expect.poll(() => keyboard(app)).toBe("card");
    // A message can come first, and the card is one line then.
    await app.click(".ask button", "Write a message");
    await app.box(".fbox");
    await app.box(".qlater code", "touch made.txt");
    await expect.poll(() => keyboard(app)).toBe("field");
    await app.page.type("Then test it");
    await app.click(".qlater button", "Answer");
    await app.gone(".fbox");
    // What is typed goes into its line, and Escape keeps that before it refuses.
    await app.page.type("use git");
    expect(await keyboard(app)).toBe("card use git");
    await app.page.press("Escape");
    expect(await keyboard(app)).toBe("card");
    await app.page.press("Escape");
    await app.gone(".ask");
    await app.says("Not made.");
    expect(app.world.requests().at(-1)).toContain("use git");
    expect(await app.field()).toMatchObject({ text: "Then test it", hasFocus: true });

    await app.page.press("Enter");
    await app.click(".ask button", "Once");
    await app.box(".ask .choice", "A");
    await expect.poll(() => keyboard(app)).toBe("card");
    await app.page.type("C");
    await app.page.press("Enter");
    await app.says("C it is.");
    expect(await app.field()).toMatchObject({ text: "", hasFocus: true });

    await app.send("Once more");
    await app.box(".ask .cmdp");
    await expect.poll(() => keyboard(app)).toBe("card");
    await app.page.press("Escape");
    await app.says("Nothing was made.");
  }));

test("a card that comes while the owner types is one line, and ⌘J opens it", () =>
  inApp({ mode: "manual", replies: [{ run: ["touch made.txt"], pause: 0.4 }, { text: "Made." }] }, async (app) => {
    await app.send("Make a file");
    for (let n = 0; n < 100 && !(await app.isThere(".qlater")); n += 1) await app.page.type("a");
    await app.box(".qlater code", "touch made.txt");
    expect(await keyboard(app)).toBe("field");
    app.shell.menu("card");
    await app.box(".ask .cmdp");
    await app.until("its first button has the keyboard", () => document.activeElement?.textContent === "No");
    await app.click(".ask button", "Once");
    await app.says("Made.");
    expect((await app.field()).text).toMatch(/^a+$/);
  }));

test("what is typed after a click in the conversation goes to the message field", () =>
  inApp({ replies: [{ text: "Some words to click on." }] }, async (app) => {
    await app.send("Begin");
    await app.says("Some words");
    await app.click('[role="log"] .px', "Some words");
    expect(await keyboard(app)).toBe("BODY");
    await app.page.type("And then");
    expect(await app.field()).toMatchObject({ text: "And then", hasFocus: true });
  }));

/** Note where each block of the conversation stands, at every frame. One that says `other` is not the one that is meant. */
async function watch(app: App, other = "") {
  await app.page.run((other: string) => {
    const own = window as never as { moves: [frame: number, order: string, top: number][] };
    own.moves = [];
    let frame = 0;
    const next = () => {
      frame += 1;
      requestAnimationFrame(next);
      if (other && document.querySelector('[role="log"]')?.textContent?.includes(other)) return;
      for (const it of document.querySelectorAll<HTMLElement>('[role="log"] [data-b]'))
        own.moves.push([frame, it.dataset.b!, it.getBoundingClientRect().top]);
    };
    requestAnimationFrame(next);
  }, other);
  return async () => {
    const all = await app.page.run(() => (window as never as { moves: [number, string, number][] }).moves);
    const last = new Map<string, [frame: number, top: number]>();
    const jumps: string[] = [];
    let total = 0;
    for (const [frame, order, top] of all) {
      const was = last.get(order);
      if (was && was[0] === frame - 1) {
        total += Math.abs(top - was[1]);
        if (top > was[1] + 1) jumps.push(`block ${order} went down by ${(top - was[1]).toFixed(1)} at frame ${frame}`);
      }
      last.set(order, [frame, top]);
    }
    return { jumps, total, frames: all.at(-1)?.[0] ?? 0 };
  };
}

/** Commands that print for a moment and then go into a fold, which makes the end of the conversation shorter. */
const WORK: Reply[] = [
  ...Array.from({ length: 5 }, () => ({ run: ["seq 1 12; sleep 0.3"] })),
  { thought: "Let me look at that for a moment.", text: "Step 0.", run: ["seq 1 30; sleep 0.2", "echo two"], pause: 0.01 },
  ...Array.from({ length: 3 }, (_, n) => ({ thought: "And the next one.", run: ["seq 1 12; sleep 0.3"], text: `Step ${n + 1}.`, pause: 0.01 })),
];

test("text only moves up while Servo works", () =>
  inApp({ replies: [{ text: LONG }, ...WORK, { text: "All done now." }] }, async (app) => {
    await app.send("Begin");
    await app.says("Line 39");
    await app.box('[role="log"] .fold, [role="log"] *', "Completed");
    await app.frames(30);
    const seen = await watch(app);
    await app.send("Go on");
    await app.says("All done now.");
    await app.frames(30);
    const { jumps, total } = await seen();
    expect(jumps).toEqual([]);
    // It did follow what came.
    expect(total).toBeGreaterThan(100);
  }));

test("a long conversation is at its end as soon as it shows", () =>
  inApp({ replies: [{ text: LONG }, ...WORK, { text: "All done now." }, { text: "Elsewhere." }] }, async (app) => {
    const row = 'nav[aria-label="Sessions"] [data-id]';
    await app.send("Begin");
    await app.says("Line 39");
    await app.send("Go on");
    await app.says("All done now.");
    await app.click("button", "New");
    await app.click('[role="menu"] .opt', "New Session");
    await app.send("Another");
    await app.says("Elsewhere.");
    const isAtEnd = async (how: string, seen: Awaited<ReturnType<typeof watch>>) => {
      await app.says("All done now.");
      await app.frames(45);
      const { total } = await seen();
      expect(total, `${how}: how far all blocks moved`).toBeLessThan(2);
      const [last, field] = [await app.box('[role="log"] p', "All done now."), await app.box(".field")];
      expect(last.bottom, how).toBeLessThan(field.top);
      expect(last.bottom, how).toBeGreaterThan(field.top - 200);
    };
    const seen = await watch(app, "Elsewhere.");
    // The new session's row comes in above the other one, and a click before that would reach the new one.
    await app.box(`${row}[aria-current="true"]`);
    await app.frames(15);
    await app.click(`${row}[aria-current="false"]`);
    await isAtEnd("another session", seen);
    let again: Awaited<ReturnType<typeof watch>>;
    await app.again(async () => { again = await watch(app); });
    await isAtEnd("the app is opened again", again!);
  }));

test("what is read stays in place while more comes, and one click leads to the end", () =>
  inApp({ replies: [{ text: LONG }, ...WORK, { text: "All done now." }] }, async (app) => {
    await app.send("Begin");
    await app.says("Line 39");
    await app.send("Go on");
    await app.says("Step 0.");
    const middle = { x: 760, y: 300 };
    for (let n = 0; n < 5; n += 1) await app.page.wheel(middle, -300);
    await app.box("button", "Go to the end");
    await app.frames(5);
    const top = () => app.page.run(() => {
      const it = [...document.querySelectorAll('[role="log"] p')].find((one) => one.textContent === "Line 20 of a long reply.");
      return it!.getBoundingClientRect().top;
    });
    const before = await top();
    await app.says("All done now.");
    await app.frames(10);
    expect(Math.abs((await top()) - before)).toBeLessThan(1.5);
    await app.click("button", "Go to the end");
    await app.gone(".toend");
    await app.frames(60);
    const end = await app.box('[role="log"] p', "All done now.");
    const field = await app.box(".field");
    expect(end.bottom).toBeLessThan(field.top);
  }));

test("a long reply comes smoothly: no word changes its line, and the owner can scroll up meanwhile", () => {
  const part = (n: number) => `Part ${n}: ${"and so ".repeat(n % 7)}each key now gets a hundred requests a minute, and a call over the limit is answered with a status that says how long to wait before the next one is taken, which the caller can read from a header or simply ignore if it does not care about it at all, because the retry logic in the client library already handles that case for everyone who uses it without any further configuration.\n\n- one\n- two\n\n`;
  const text = Array.from({ length: 30 }, (_, n) => part(n)).join("");
  return inApp({ replies: [{ text, pause: 0.008 }] }, async (app) => {
    await app.send("Begin");
    await app.says("Part 2:");
    await app.page.run(() => {
      const own = window as never as { hops: string[]; tops: number[] };
      own.hops = [];
      own.tops = [];
      let was = new Map<string, number>();
      let whole = 0;
      const next = () => {
        requestAnimationFrame(next);
        own.tops.push(document.querySelector(".read")!.scrollTop);
        const it = [...document.querySelectorAll('[role="log"] .px')].at(-1)!;
        const now = new Map<string, number>();
        const walk = document.createTreeWalker(it, NodeFilter.SHOW_TEXT);
        const range = document.createRange();
        let at = 0;
        const name = it.textContent!.slice(0, 8);
        for (let node = walk.nextNode() as Text | null; node; node = walk.nextNode() as Text | null)
          for (let n = 0; n < node.length; n += 1, at += 1) {
            if (at % 3 || !node.data[n]!.trim()) continue;
            range.setStart(node, n);
            range.setEnd(node, n + 1);
            now.set(`${name} ${at}`, range.getBoundingClientRect().top - it.getBoundingClientRect().top);
          }
        // Only the word that is still written can turn out too long for its line.
        const before = whole;
        whole = it.textContent!.trimEnd().lastIndexOf(" ") - 1;
        for (const [key, top] of now) if (Number(key.split(" ").at(-1)) < before && Math.abs((was.get(key) ?? top) - top) > 12) own.hops.push(key);
        was = now;
      };
      requestAnimationFrame(next);
    });
    await app.says("Part 11");
    expect(await app.page.run(() => (window as never as { hops: string[] }).hops)).toEqual([]);
    const from = await app.page.run(() => (window as never as { tops: number[] }).tops.push(-1));
    for (let n = 0; n < 6; n += 1) await app.page.wheel({ x: 760, y: 300 }, -120);
    await app.frames(20);
    const tops = (await app.page.run(() => (window as never as { tops: number[] }).tops)).slice(from);
    // From the first turn on it only goes up.
    const first = tops.findIndex((top, n) => n > 0 && top < tops[n - 1]!);
    expect(first).toBeGreaterThan(0);
    expect(tops.slice(first).filter((top, n, all) => n > 0 && top > all[n - 1]! + 1)).toEqual([]);
    expect(await app.talk()).not.toContain("Part 29");
  });
});

test("finished work opens where it is, and its text can be selected", () =>
  inApp({ replies: [{ text: LONG }, { run: ["echo marmalade", "echo two"] }, { text: "Counted them all." }] }, async (app) => {
    await app.send("Begin");
    await app.says("Line 39");
    await app.send("Count");
    await app.says("Counted them all.");
    await app.frames(20);
    const closed = await app.click("button.fold", "Ran 2 commands");
    await app.box('button[aria-expanded="true"].fold', "Ran 2 commands");
    await app.frames(30);
    expect(Math.abs((await app.box("button.fold", "Ran 2 commands")).top - closed.top)).toBeLessThan(1.5);
    await app.click("button.fold", "Ran 2 commands");
    await app.frames(30);

    const reply = await app.box('[role="log"] p', "Counted them all.");
    const scroll = () => app.page.run(() => document.querySelector(".read")!.scrollTop);
    const before = await scroll();
    await app.page.drag({ x: reply.left + 1, y: reply.y }, { x: reply.left + 60, y: reply.y }, { x: reply.left + 400, y: reply.y });
    expect(await app.page.run(() => getSelection()!.toString().trim())).toBe("Counted them all.");
    expect(await scroll()).toBe(before);
  }));

test("a turn is stopped with the button and with Escape", () =>
  inApp({ replies: [{ run: ["sleep 20"] }, { run: ["sleep 20"] }] }, async (app) => {
    await app.send("Wait");
    await app.click("button", "Stop the turn");
    await app.box("button", "Send");
    await app.until("the turn ended", () => document.querySelector<HTMLElement>('[role="log"]')!.innerText.match(/Stopped|Cancelled|Interrupted/i) !== null);
    await app.send("Wait again");
    await app.box("button", "Stop the turn");
    await app.page.press("Escape");
    await app.gone("button", "Stop the turn");
  }));

test("text is found in a conversation", () =>
  inApp({ replies: [{ text: LONG }] }, async (app) => {
    await app.send("Begin");
    await app.says("Line 39");
    app.shell.menu("find");
    await app.box(".findb");
    await app.page.type("Line 3 of");
    await app.until("one is found", () => /1/.test(document.querySelector<HTMLElement>(".findb .fcount")!.innerText));
    await app.until("it is in view", () => {
      const it = [...document.querySelectorAll('[role="log"] p')].find((one) => one.textContent === "Line 3 of a long reply.")!.getBoundingClientRect();
      return it.top > 50 && it.bottom < innerHeight - 100;
    });
    await app.page.press("Escape");
    await app.gone(".findb");
    await app.page.type("on");
    expect((await app.field()).text).toBe("on");
  }));

test("a search opens long code for as long as it is in its folded lines, and shows a path as it was written", () =>
  inApp({
    files: { "src/deep/main.ts": "1\n" },
    replies: [{ text: `It is in \`src/deep/main.ts:1\`.\n\n\`\`\`js\n${Array.from({ length: 60 }, (_, n) => `line${n + 1}();`).join("\n")}\n\`\`\`\n\nThat is all.` }],
  }, async (app) => {
    const isOpen = () => app.page.run(() => document.querySelector(".cbm")!.getAttribute("aria-expanded"));
    await app.send("Begin");
    await app.says("That is all.");
    await app.box(".md button.fm", "Show src/deep/main.ts");
    expect(await isOpen()).toBe("false");
    app.shell.menu("find");
    await app.box(".findb");
    await app.page.type("line55");
    await app.until("the line is in view", () => {
      const it = [...document.querySelectorAll(".cb pre>div")].find((one) => one.textContent === "line55();")!.getBoundingClientRect();
      return it.height > 0 && it.top > 50 && it.bottom < innerHeight - 100;
    });
    expect(await isOpen()).toBe("true");
    app.shell.menu("find");
    await app.frames(3);
    await app.page.type("src/deep");
    await app.until("the path is whole, and the code is folded again", () =>
      document.querySelector(".md button.fm")!.textContent === "src/deep/main.ts:1" && document.querySelector(".cbm")!.getAttribute("aria-expanded") === "false");
    await app.page.press("Escape");
    await app.until("the name is short again", () => document.querySelector(".md button.fm")!.textContent === "main.ts:1");
  }));

test("a question of another session is answered in the sidebar, and the session stays closed", () =>
  inApp({ replies: [{ run: ["ask-user -c Left -c Right -- Which side?"] }, { text: "Good." }] }, async (app) => {
    const card = '.needs[role="group"]';
    await app.send("Make it");
    await app.box(`${card} button`, "Left");
    await app.click("button", "New");
    await app.click('[role="menu"] .opt', "New Session");
    await app.box(`${card} p`, "Which side?");
    // The list is where its cards end.
    const [waiting, next] = [await app.box(card), await app.box('nav[aria-label="Sessions"] button', "Projects")];
    expect(next.top).toBeGreaterThanOrEqual(waiting.bottom);
    await app.click(`${card} button`, "Left");
    await app.page.move({ x: 900, y: 300 });
    await app.gone(card);
    await app.until("it goes on", () => !document.querySelector('nav[aria-label="Sessions"] [aria-current="true"]'));
    await app.box('nav[aria-label="Sessions"] [data-id]', "The title");
  }));

test("a command of another session is approved in the session, where all of it is shown", () =>
  inApp({ mode: "manual", replies: [{ run: ["touch made.txt"] }, { text: "Made." }] }, async (app) => {
    const card = '.needs[role="group"]';
    await app.send("Make it");
    await app.box(card);
    await app.click("button", "New");
    await app.click('[role="menu"] .opt', "New Session");
    expect(await app.isThere(card, "touch")).toBe(false);
    await app.click(`${card} .nm`);
    await app.until("the command is shown", () => [...document.querySelectorAll<HTMLElement>(".ask .cmdp")].some((it) => it.innerText.includes("touch made.txt")));
    await app.click(".ask button", "Once");
    await app.says("Made.");
  }));

test("a session that failed says so in the sidebar until it is put away", () =>
  inApp({ replies: [{ run: ["sleep 3"] }, { refuse: 400 }] }, async (app) => {
    const card = ".needs.is-error";
    await app.send("Find it");
    await app.click("button", "New");
    await app.click('[role="menu"] .opt', "New Session");
    await app.box(card);
    await app.click(`${card} .away`);
    await app.gone(card);
    await app.box('nav[aria-label="Sessions"] [data-id]', "The title");
  }));

test("what the sandbox refused a command of the owner opens while the search is at it", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    const isOpen = (is: boolean) => app.until(is ? "it is open" : "it is closed", (is: boolean) => document.querySelector<HTMLElement>(".shfo .grow")!.offsetHeight > 10 === is, is);
    writeFileSync(join(app.world.project, "out.txt"), "[sandbox denied: file-read-data /a/needle. Not run again.]\nIt is done.\n");
    await app.send("Hello");
    await app.says("Hello.");
    await app.send("!cat out.txt");
    await app.box(".shfo button", "The sandbox refused it once");
    await isOpen(false);
    app.shell.menu("find");
    await app.box(".findb");
    await app.page.type("needle");
    await isOpen(true);
    await app.page.press("Escape");
    await isOpen(false);
  }));
