import { readFileSync, writeFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import type { Ask } from "../src/model/ask";
import type { Conversation } from "../src/model/conversation";
import type { Desk } from "../src/model/desk";
import type { Host, Notice } from "../src/model/host";
import type { Look, LookChange } from "../src/model/look";
import { Notices, saidOf } from "../src/model/notices";
import { type NodeHost, type Reply, SERVO, World, linesOf, until } from "./world";

const now = { state: "needs_you", surfaces: 0, attended: false, since: "" };
const row = (line: string | null = null, title: string | null = "Page load times") => ({ title, running: { ...now, line } as never });
const waits = { at: "1", kind: "needs_you", line: "Needs you: permission" } as const;
const ask = (it: Partial<Ask>): Ask =>
  ({ order: 4, title: "Build the site", reasons: [], choices: [], ...it }) as Ask;
const question = (it: object) => ({ id: "q", choices: [], notes: [], takesWords: true, takesSeveral: false, previews: [], ...it }) as never;
const names = (it: { acts: { name: string }[] }) => it.acts.map((one) => one.name);

describe("what a notice says", () => {
  const no = { kind: "no", answer: { no: true } } as never;
  const build = ask({ command: "npm run build", dir: "/work/web", choices: [no] });

  test("a command is refused from it, and approved in the app", () => {
    const said = saidOf(row(), waits, build, true);
    expect(said.title).toBe("Page load times");
    expect(said.body).toBe("Build the site in /work/web?\nnpm run build");
    expect(names(said)).toEqual(["No", "Open"]);
  });

  test("one that leaves the sandbox is not shown", () => {
    const said = saidOf(row(), waits, { ...build, isRerun: true }, true);
    expect(said.body).toBe("Wants to run a command outside the sandbox. Open it to see all of it.");
    expect(names(said)).toEqual(["No", "Open"]);
  });

  test("what a page shows is answered where all of it can be read", () => {
    const save = ask({ title: "Save this automation?", sheet: { title: "", path: [], sections: [] }, question: question({ choices: ["Save and turn on", "Save", "No"], takesWords: false }) });
    expect(names(saidOf(row(), waits, save, true))).toEqual(["Open"]);
  });

  test("a question has its choices, and room for other words", () => {
    const limit = ask({ title: "Which limit should admins get?", question: question({ choices: ["The same", "No limit"] }) });
    expect(names(saidOf(row(), waits, limit, true))).toEqual(["The same", "No limit", "Something else…"]);
    const hidden = saidOf(row(), { ...waits, line: "Needs you: question" }, limit, false);
    expect([hidden.body, ...names(hidden)]).toEqual(["Needs you: question", "Answer…", "Open"]);
  });

  test("what it can't show whole is answered in the app", () => {
    const long = ask({ title: "Which?", question: question({ choices: ["x".repeat(41)] }) });
    const several = ask({ title: "Which?", question: question({ choices: ["a", "b"], takesSeveral: true }) });
    const noted = ask({ title: "Which?", question: question({ choices: ["a", "b"], notes: ["", "Sends your code to b"] }) });
    expect([long, several, noted].map((it) => names(saidOf(row(), waits, it, true)))).toEqual([["Open"], ["Open"], ["Open"]]);
  });

  test("the end of the work has the first words of the reply, unless they are hidden", () => {
    const done = { at: "1", kind: "finished", line: "Finished in 4m 12s" } as const;
    expect(saidOf(row("Six pages are **shorter**"), done, null, true).body).toBe("Finished in 4m 12s. Six pages are shorter.");
    expect(saidOf(row("Six pages are shorter"), done, null, false).body).toBe("Finished in 4m 12s");
    const failed = { at: "1", kind: "error", line: "Stopped: error" } as const;
    const said = saidOf(row("the provider refused the key"), failed, null, true);
    expect([said.body, ...names(said)]).toEqual(["Stopped: the provider refused the key.", "Reply…", "Open"]);
  });

  test("its picture says what the session wants, and there is none when the work is done", () => {
    const limit = ask({ title: "Which limit?", question: question({ choices: ["a", "b"] }) });
    const kind = (line: string, it: Ask | null) => saidOf(row(), { ...waits, line }, it, true).kind;
    expect([kind("Needs you: permission", build), kind("Needs you: question", limit), kind("Needs you: a plan to approve", limit), kind("Needs you: keychain", null)])
      .toEqual(["permission", "question", "plan", "permission"]);
    const ended = (kind: "error" | "finished") => saidOf(row(), { at: "1", kind, line: "Over" }, null, true).kind;
    expect([ended("error"), ended("finished")]).toEqual(["error", undefined]);
  });

  test("hidden characters are spelled out", () => {
    const said = saidOf(row(null, "a\u202eb"), waits, { ...build, command: "rm\u202e x" }, true);
    expect(said.title + said.body).not.toContain("\u202e");
  });
});

test("who else has a session open is known only once the list has caught up with the app leaving it", async () => {
  const said: string[] = [];
  const host = {
    acted() {}, fronts() {}, look: async () => ({}), notifying: async () => "on", withdraw() {},
    notify: (it: { body: string }) => said.push(it.body),
  };
  const rows: unknown[] = [];
  let at = 100_000;
  const desk = {
    server: { state: { is: "starting" } }, isListed: true, get all() { return rows; }, row: () => rows[0],
    isShown: () => false, hasOpen: () => false, leftAt: () => 100_000, isOwn: () => true, views() {},
  };
  const notices = new Notices(desk as never, host as never, () => at);
  await notices.start();
  const done = (surfaces: number, at: string) =>
    [{ id: "a", title: "A", running: { state: "idle", surfaces, since: "", line: null, event: { at, kind: "finished", line: `Finished ${at}` } } }];
  const lists = async (surfaces: number, name: string) => {
    rows.splice(0, 1, ...done(surfaces, name));
    notices.look();
    await Promise.resolve();
  };
  // The app itself is still counted.
  await lists(1, "1");
  expect(said).toEqual([]);
  await lists(0, "1");
  expect(said).toEqual(["Finished 1"]);
  // This is a terminal, which tells it itself.
  at += 10_000;
  await lists(1, "2");
  await lists(0, "2");
  expect(said).toEqual(["Finished 1"]);
  notices.leave();
});

/** The app against a real `servo rpc`, with a stand-in for the system. */
describe.skipIf(!SERVO)("a notice", { timeout: 30_000 }, () => {
  interface At { desk: Desk; host: NodeHost; it: Conversation; world: World }
  const inWorld = (replies: Reply[], run: (at: At) => Promise<void>, mode = "all") =>
    World.with(replies, mode, async (world) => {
      const config = JSON.parse(readFileSync(world.config, "utf8"));
      writeFileSync(world.config, JSON.stringify({ ...config, tui: { notifications: { min_work_s: 0 } } }));
      const { desk, host } = await world.opens();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      it.write("Go");
      it.send();
      await until("it works", () => it.isWorking);
      await run({ desk, host, it, world });
    });
  const only = async (host: NodeHost, what: string) => {
    await until(what, () => host.notices.size === 1);
    return [...host.notices.values()][0]!;
  };
  /** Longer than the first moment, in which it takes no answer. */
  const reads = () => new Promise((done) => setTimeout(done, 1100));

  const ASKS: Reply[] = [{ run: ["sleep 1; ask-user -c 'The same' -c 'No limit' -- Which limit?"] }, { text: "Good." }];

  test("asks a question and takes the answer", () =>
    inWorld(ASKS, async ({ desk, host, it }) => {
      host.comes(false);
      const asked = await only(host, "it asks");
      expect([asked.body, asked.isLoud, ...names(asked)]).toEqual(["Which limit?", true, "The same", "No limit", "Something else…"]);
      // It was meant for whatever was there before.
      host.answers(asked.id, "choice-1");
      expect(host.notices.size).toBe(1);
      expect(it.asks.length).toBe(1);
      await reads();
      host.answers(asked.id, "words", "Ten times more");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      expect(JSON.stringify(it.transcript.rows)).toContain("Ten times more");
      await until("it tells the end", () => host.said.some((body) => body.startsWith("Finished in ") && body.endsWith(" Good.")));
      expect(host.shown).toBe(0);
      expect(desk.isShown(it.session!)).toBe(true);
    }));

  test("goes away once it was answered elsewhere, and a late answer changes nothing", () =>
    inWorld(ASKS, async ({ desk, host, it }) => {
      host.comes(false);
      const asked = await only(host, "it asks");
      await reads();
      it.writesOwn(it.asks[0]!, "No limit");
      it.replyWith(it.asks[0]!);
      await until("it goes away", () => !host.notices.has(asked.id));
      host.answers(asked.id, "choice-0");
      await until("it says so", () => host.said.includes("This was answered already, so your answer changed nothing."));
      const opened: string[] = [];
      desk.notices.opens = (session) => opened.push(session);
      host.answers([...host.notices.keys()].find((id) => id.endsWith(" said"))!, "open");
      expect(opened).toEqual([it.session]);
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      expect(JSON.stringify(it.transcript.rows)).not.toContain('"The same"]');
    }));

  test("refuses a command, and does not approve one", () =>
    inWorld([{ run: ["sleep 1; touch made.txt"] }, { text: "Fine." }], async ({ host, it }) => {
      host.comes(false);
      const asked = await only(host, "it asks");
      expect(names(asked)).toEqual(["No", "Open"]);
      expect(asked.body).toContain("touch made.txt");
      await reads();
      host.answers(asked.id, "no");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      expect(linesOf(it).join()).not.toContain("(done)");
    }, "manual"));

  test("is not there for a session in front, and leaves when the owner comes back", () =>
    inWorld(ASKS, async ({ desk, host, it }) => {
      await until("it asks", () => it.asks.length === 1);
      await until("the list knows", () => desk.row(it.session!)?.running?.state === "needs_you");
      await new Promise((done) => setTimeout(done, 1500));
      expect(host.said).toEqual([]);
      it.writesOwn(it.asks[0]!, "No limit");
      it.replyWith(it.asks[0]!);
      host.comes(false);
      const done = await only(host, "it tells the end");
      expect(done.isLoud).toBe(false);
      host.comes(true);
      expect(host.notices.size).toBe(0);
    }));

  test("takes a reply for a session that nothing has open", () =>
    inWorld([{ run: ["sleep 1"] }, { text: "One." }, { text: "Two." }], async ({ desk, host, it }) => {
      it.write("A draft");
      desk.leaves(it);
      const done = await only(host, "it tells the end");
      expect(names(done)).toEqual(["Reply…", "Open"]);
      await reads();
      host.answers(done.id, "reply", "And now?");
      await until("it goes on", () => host.said.some((body) => body.endsWith(" Two.")));
      expect(it.draft).toBe("A draft");
      expect(host.shown).toBe(0);
    }));

  test("opens its session", () =>
    inWorld([{ run: ["sleep 1"] }, { text: "One." }], async ({ desk, host, it }) => {
      const opened: string[] = [];
      desk.notices.opens = (session) => opened.push(session);
      desk.leaves(it);
      const done = await only(host, "it tells the end");
      host.answers(done.id, null);
      expect([opened, host.shown]).toEqual([[it.session], 1]);
    }));

  test("is offered once a session has worked for a while, and only then asked for", () =>
    World.with([{ run: ["sleep 3"] }, { text: "One." }], "all", async (world) => {
      const { desk, host } = await world.opens();
      host.standing = "unasked";
      host.comes(true);
      const at = desk.notices as unknown as { now: () => number };
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      it.write("Go");
      it.send();
      await until("the list knows", () => desk.row(it.session ?? "")?.running?.state === "working");
      expect(desk.notices.isOffered).toBe(false);
      at.now = () => Date.now() + 30_000;
      desk.notices.look();
      expect(desk.notices.isOffered).toBe(true);
      await desk.notices.allow();
      expect([desk.notices.isOffered, desk.notices.standing]).toEqual([false, "on"]);
    }));
});

test("closing the window says once that the sessions go on, and only when some work", () => {
  const told: string[] = [];
  const looks = { now: {} as Look, set(it: LookChange) { Object.assign(this.now, it); } };
  const desk = { working: [] as object[] };
  const notices = new Notices(desk as unknown as Desk, { notify: (it: Notice) => told.push(it.id) } as unknown as Host);
  const closes = () => notices.goesOn(looks);
  notices.standing = "on";
  closes();
  desk.working.push({});
  notices.standing = null;
  closes();
  expect([told, looks.now]).toEqual([[], {}]);
  notices.standing = "on";
  closes();
  closes();
  expect(told).toEqual(["goes-on"]);
});
