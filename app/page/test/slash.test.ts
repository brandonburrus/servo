import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type * as Servo from "servo-protocol";
import { describe, expect, test } from "vitest";
import { beganBy } from "../src/model/began";
import { groupsOf } from "../src/model/browse";
import type { Conversation } from "../src/model/conversation";
import { Place } from "../src/model/place";
import { suggestionTitle } from "../src/model/reflection";
import { typedIn } from "../src/model/rows";
import type { SheetOf } from "../src/model/slash";
import { type Reply, SERVO, World, linesOf, until } from "./world";

const inWorld = (replies: Reply[], act: (world: World) => Promise<void>) => World.with(replies, "all", act);

async function begin(world: World) {
  const desk = await world.desk();
  const place = new Place(desk);
  place.new(await desk.add(world.project));
  return { desk, place, it: place.conversation! };
}
const say = (it: Conversation, line: string) => {
  it.write(line);
  it.send();
};
const top = <K extends SheetOf<"page">["is"] | "question" | "text" | "usage">(it: Conversation, kind: K) =>
  it.slash.sheets.findLast((sheet) => sheet.is === kind) as SheetOf<K> | undefined;
async function sheet<K extends "page" | "question" | "text" | "usage">(it: Conversation, kind: K) {
  await until(`a ${kind} opens`, () => top(it, kind) !== undefined || it.notice !== null);
  expect(it.notice).toBeNull();
  return top(it, kind)!;
}
const over = (it: Conversation) => until("the command ends", () => it.slash.running === null);
const pageOf = (it: SheetOf<"page">) => (it.content as Servo.ShownContentBrowser).browser;

describe.skipIf(!SERVO)("a command with the real Servo", { timeout: 60_000 }, () => {
  test("says a short thing above the field, and a long one in a dialog", () =>
    inWorld([{ text: "First." }], async (world) => {
      const { it, desk } = await begin(world);
      say(it, "Hello");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      const named = () => desk.lists.groups.flatMap((group) => group.items).find((one) => one.id === it.session)?.name;
      await until("it is listed", () => named() !== undefined);
      say(it, "/rename Tidy up");
      await until("it says so", () => it.slash.said?.isWorking === false);
      expect(it.slash.said).toMatchObject({ name: "rename", text: "The session is now named Tidy up", isWorking: false });
      // The session says its name just after the command said that it is done.
      await until("the list has the name", () => named() === "Tidy up");
      // What the list hears a moment later doesn't bring the old name back.
      for (const later = Date.now() + 1500; Date.now() < later;) {
        expect(named()).toBe("Tidy up");
        await new Promise((done) => setTimeout(done, 20));
      }
      await over(it);
      say(it, "/storage");
      expect((await sheet(it, "text")).title).toBe("Storage");
      await over(it);
      expect(it.draft).toBe("");
    }));

  test("opens a session for a purpose, which has a command that no other session has", () =>
    inWorld([{ text: "First." }, { run: ["reflect show a"] }, { text: "I read it." }], async (world) => {
      const line = { line: "Use pnpm here, never npm", folder: null, instead_of: null };
      const waits = [{ id: "a", session: "ses_gone", at: 1_798_000_000, does: { line }, rank: 0 }];
      const folder = join(world.home, ".servo/plugins/reflection");
      mkdirSync(folder, { recursive: true });
      writeFileSync(join(folder, "suggestions.json"), JSON.stringify({ projects: { [world.project]: waits } }));
      const { it, desk, place } = await begin(world);
      say(it, "Hello");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      say(it, "/reflect");
      await until("its page is there", () => place.page?.is === "reflection");
      await desk.reflection.read();
      expect(desk.reflection.waiting.map(suggestionTitle)).toEqual([expect.stringContaining("Use pnpm here")]);
      await place.reviews(desk.reflection.waiting[0]!);
      await until("the review is shown", () => place.conversation !== it);
      const review = place.conversation!;
      expect(review.draft).toContain("Use pnpm here, never npm");
      say(review, "Is it so?");
      await until("the turn ends", () => linesOf(review).at(-1) === "end: completed");
      const [first, second, third] = world.requests();
      expect(first).not.toContain("reflect revise");
      expect(second).toContain("reflect revise a");
      expect(third).toContain("Use pnpm here, never npm");
    }));

  test("shows a page whose rows can be read, and asks on it", () =>
    inWorld([], async (world) => {
      const { it } = await begin(world);
      say(it, "/permissions");
      const page = await sheet(it, "page");
      const rows = pageOf(page).rows;
      const mode = rows.findIndex((row) => row.text === "Mode");
      const look = { view: 0, within: mode, typed: "", found: [], sorted: null };
      expect(groupsOf(pageOf(page), look).flatMap((group) => group.lines.map((line) => line.text))).toEqual(["All", "Auto", "Manual"]);
      expect((await it.slash.read(page, mode, "details")).length).toBeGreaterThan(0);
      it.slash.act(page, "add", []);
      const question = await sheet(it, "question");
      it.slash.close(question);
      // Going back from a question leaves the page.
      expect(it.slash.sheets.map((one) => one.is)).toEqual(["page"]);
      it.slash.close(top(it, "page")!);
      // The next one waits for it.
      say(it, "/mcp");
      expect((await sheet(it, "page")).title).toContain("MCP");
      it.slash.close(top(it, "page")!);
      await over(it);
      expect(it.slash.isIdle).toBe(true);
    }));

  test("starts a goal from its form", () =>
    inWorld([{ text: "Done." }, { text: "Done." }], async (world) => {
      const { it } = await begin(world);
      say(it, "/goal");
      const question = await sheet(it, "question");
      const fields = question.question.form!.fields!;
      expect(fields.map((field) => field.name)).toEqual(["Goal", "Check", "Spend at most", "Turns at most"]);
      it.slash.answer(question, { answer: { filled: { typed: ["It works", "", "", "1"], on: [], picked: [] } } });
      // It asks again, and says at which line.
      await until("it asks again", () => !!top(it, "question")?.question.error);
      const again = top(it, "question")!;
      expect([again.question.form!.field, again.question.form!.fields![0]!.text]).toEqual([2, "It works"]);
      it.slash.answer(again, { answer: { filled: { typed: ["It works", "", "$5", "1"], on: [], picked: [] } } });
      await until("the turn begins", () => linesOf(it).some((line) => line.startsWith("user:")));
      expect(linesOf(it)[0]).toBe("user: /goal It works");
      expect(it.slash.sheets).toEqual([]);
      // Servo reports a failure when it stops a session in the middle of a goal's turn.
      await until("the goal rests", () => !it.isWorking && linesOf(it).at(-1)?.startsWith("end") === true);
    }));

  test("runs a skill and shows what was typed", () =>
    inWorld([{ text: "Tidy." }], async (world) => {
      const folder = join(world.home, ".servo/skills/tidy");
      mkdirSync(folder, { recursive: true });
      writeFileSync(join(folder, "SKILL.md"), "---\nname: tidy\ndescription: Tidy the code\n---\nLong words for the model.\n");
      const { it } = await begin(world);
      say(it, "/tidy the tests");
      await until("the turn ends", () => linesOf(it).at(-1)?.startsWith("end") === true);
      // The model reads the skill, and the conversation keeps what was typed for it.
      expect(world.requests()[0]).toContain("Long words for the model.");
      const row = it.transcript.rows[0]!;
      expect(row.kind === "block" && row.block.kind === "user" && typedIn(row.block.message)).toBe("/tidy the tests");
    }));

  test("asks a side question", () =>
    inWorld([{ text: "First." }, { text: "Because." }, { text: "Still so." }], async (world) => {
      const { it } = await begin(world);
      say(it, "Hello");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      say(it, "/btw why?");
      const { slash } = it;
      const answered = () => until("it is answered", () => slash.side?.text != null || !!slash.side?.problem);
      await answered();
      expect(slash.side).toMatchObject({ question: "why?", text: "Because.", problem: null });
      // Hiding it keeps the answer.
      slash.hideSide();
      say(it, "/btw");
      expect(slash.isSideOpen).toBe(true);
      expect(slash.side!.text).toBe("Because.");
      await over(it);
      slash.writeSide("And now?");
      slash.askSide();
      await until("it asks the next one", () => slash.side?.question === "And now?");
      await answered();
      expect(slash.side).toMatchObject({ text: "Still so.", problem: null });
      expect([slash.sideDraft, it.draft, slash.isIdle]).toEqual(["", "", true]);
      expect(linesOf(it).filter((line) => line.startsWith("user"))).toEqual(["user: Hello"]);
    }));

  test("goes on in the copy that a fork made, and in a new session", () =>
    inWorld([{ text: "First." }], async (world) => {
      const { it, place, desk } = await begin(world);
      say(it, "Hello");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      say(it, "/fork");
      await until("the copy is shown", () => place.conversation !== it);
      const copy = place.conversation!;
      expect(copy.session).not.toBe(it.session);
      expect(linesOf(copy)).toEqual(linesOf(it));
      expect(desk.own.sessions).toContain(copy.session);
      await over(it);
      expect(it.notice).toBeNull();
      say(copy, "/new");
      expect(place.conversation!.isNew).toBe(true);
    }));

  test("shows what the session cost, and what a project used", () =>
    inWorld([{ text: "First." }], async (world) => {
      const { it, desk, place } = await begin(world);
      say(it, "Hello");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      say(it, "/cost");
      const inspector = place.inspector!;
      await until("the steps are read", () => inspector.steps.length > 0);
      expect([inspector.isTable, inspector.steps.map((step) => step.text)]).toEqual([true, expect.arrayContaining(["First."])]);
      place.leaveInspector();
      say(it, "/usage");
      await until("its page is there", () => place.page?.is === "usage");
      const used = await desk.server.ask("usage", { cwd: it.cwd });
      expect(used.rows!.length).toBeGreaterThan(0);
      expect((await it.spent()).report!.entries.length).toBeGreaterThan(0);
    }));

  test("runs a command line of the owner", () =>
    inWorld([], async (world) => {
      const { it } = await begin(world);
      say(it, "!echo hi; exit 3");
      await until("it ran", () => it.transcript.rows.some((row) => row.kind === "block" && row.block.kind === "shell" && row.block.state === "done"));
      const row = it.transcript.rows.find((one) => one.kind === "block" && one.block.kind === "shell")!;
      expect(row).toMatchObject({ block: { command: "echo hi; exit 3", exit_code: 3, output: { end: "hi\n" } } });
      expect([it.draft, it.notice]).toEqual(["", null]);
    }));

  test("leaves the message of a goal, which says how the goal stands", () =>
    inWorld([{ run: ["sleep 60"] }], async (world) => {
      const { it, desk } = await begin(world);
      say(it, "/goal the tests pass");
      const goal = () => it.transcript.loaded.flatMap(({ block }) => (block.kind === "user" ? [beganBy(typedIn(block.message), block.command)] : []));
      await until("it is there", () => goal()[0]?.used !== undefined);
      expect(goal()).toMatchObject([{ title: "/goal", words: "The tests pass", side: "Working", used: { turns: "Turn 1 of 50" } }]);
      say(it, "/goal end");
      await until("it has ended", () => goal()[0]?.side === "Ended");
      expect(goal()).toHaveLength(1);
      // As it was stored.
      const { blocks } = await desk.server.ask("sessions.read", { id: it.session! });
      expect(blocks.find((one) => one.kind === "user")).toMatchObject({ command: { kind: "goal", state: "ended" } });
    }));

  test("shows where the work was handed off to, and what for", () =>
    inWorld([{ text: "First." }, { text: "Second." }], async (world) => {
      const { it, desk, place } = await begin(world);
      say(it, "Hello");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      expect(it.handoffs).toEqual([]);
      // As a terminal does it.
      const { opened } = (await desk.server.ask("sessions.open", { new: { cwd: world.project, handed_off_from: it.session! } })) as { opened: Servo.OpenedSession };
      await desk.server.askIn(opened.handle, "send", { text: "Go on with the page. All about it is here.", typed: "the page" });
      await until("it is there", () => it.handoffs.length === 1);
      await until("it says what for", () => it.handoffs[0]?.words === "the page");
      it.goesTo(opened.id);
      await until("it is shown", () => place.conversation?.session === opened.id);
    }));
});
