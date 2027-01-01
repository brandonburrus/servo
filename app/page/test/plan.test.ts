import { describe, expect, test } from "vitest";
import type * as Servo from "servo-protocol";
import type { Conversation } from "../src/model/conversation";
import { firstTasks, isWhole, planLine, tasksIn, wordsOf } from "../src/model/review";
import { opens } from "../src/model/rows";
import { type Reply, SERVO, World, linesOf, until } from "./world";

test("an answer says what was written for its fields", () => {
  const goal = {
    id: "goal", label: "Run", says: "At most ${cost}{check}.", with_notes: null,
    more: { label: "", title: "", fields: [{ id: "cost", label: "Cost", value: "10" }, { id: "check", label: "Check", value: "", said: ", until {} passes" }] },
  };
  expect(wordsOf(goal, false).says).toBe("At most $10.");
  expect(wordsOf(goal, true, { cost: "2", check: "a $& b" }).says).toBe("At most $2, until a $& b passes.");
  expect(wordsOf({ id: "ok", label: "Approve", says: "Now", with_notes: { label: "With notes", says: "First the notes" } }, true)).toEqual({ label: "With notes", says: "First the notes" });
});

test("a line about a plan is told apart from what it is about", () => {
  expect(planLine("Changed plan Move it  1 new, 1 removed\nBecause")).toEqual({ head: "Changed plan", about: "Move it", rest: "1 new, 1 removed", below: "Because" });
  expect(planLine("Plan approved with notes")).toMatchObject({ head: "Plan approved with notes", about: "" });
  expect(planLine("Plan mode: Creating a plan")).toMatchObject({ head: "Plan mode:", about: "Creating a plan" });
  expect(planLine("Task: Write `a.sql`  1 of 7")).toMatchObject({ head: "Task:", about: "Write `a.sql`", rest: "1 of 7" });
  expect(planLine("Planted trees")).toMatchObject({ head: "", about: "Planted trees" });
});

test("the first tasks keep what they are below, and the rest is counted", () => {
  const one = (number: string, below?: Servo.PlanItem[]) => ({ type: "task" as const, number, words: number, ...(below ? { below } : {}) });
  const all: Servo.PlanItem[] = [one("1", [{ type: "any_order", tasks: [one("1.1"), one("1.2")] }, one("1.3")]), one("2", [one("2.1")]), one("3")];
  const { items, left } = firstTasks(all, 2);
  expect(items).toEqual([one("1", [{ type: "any_order", tasks: [one("1.1"), one("1.2")] }])]);
  expect(left.map((it) => it.number)).toEqual(["1.3", "2.1", "3"]);
  expect(firstTasks(all, 5)).toEqual({ items: all, left: [] });
});

test("only the notes of a line about a plan are behind a click", () => {
  const can = (plan: Servo.PlanNote, text: string) => opens({ kind: "note", id: "b_1", order: 1, state: "done", about: "plan", plan, text } as unknown as Servo.Block);
  expect([can("approved", "Plan approved with notes\nNow"), can("approved", "Plan approved"), can("mode", "Plan mode: On\nA warning"), can("not_enforced", "It is not held\nA warning")]).toEqual([true, false, false, false]);
});

test("a plan that this version can't show whole approves nothing", () => {
  expect(isWhole({ tabs: [{ name: "Plan", parts: [{ type: "markdown", text: "" }, { type: "rule" }] }] })).toBe(true);
  expect(isWhole({ tabs: [{ name: "Plan", parts: [{ type: "unknown" }] }] })).toBe(false);
});

const WRITE = `cat > "$SESSION/plan/1/plan.md" <<'END'
---
title: Greet in two languages
tasks:
  - Write the greeting
  - Translate it
---

It says hello, as in the [notes](notes.md).
END
echo Later > "$SESSION/plan/1/notes.md"; plan propose`;
const notesOf = (it: Conversation) => linesOf(it).filter((line) => /^(Changed plan|Plan) /.test(line));

/** The app's state against a real \`servo rpc\`. */
describe.skipIf(!SERVO)("a plan", { timeout: 40_000 }, () => {
  const begun = async (world: World) => {
    const desk = await world.desk();
    const it = desk.newConversation(await desk.add(world.project));
    desk.shows(it);
    it.run("plan", "Greet people");
    await until("the plan opens by itself", () => it.isReviewing && !!it.review);
    return { desk, it };
  };
  const PLANS: Reply[] = [{ run: [WRITE] }, { text: "Read it, please." }];

  test("is put aside with its notes, approved with them, and followed to its end", () =>
    World.with([...PLANS, { run: ["plan done 1"] }, { run: ["plan done 2"] }, { text: "It greets." }], "all", async (world) => {
      const { it } = await begun(world);
      const { review } = it;
      expect([review!.tabs.map((tab) => tab.name), review!.tabs[1]!.parts.flatMap((part) => (part.type === "tasks" ? tasksIn(part.tasks) : [])).map((one) => one.words)]).toEqual([["Plan", "Tasks", "notes.md"], ["Write the greeting", "Translate it"]]);
      expect(it.asks).toEqual([]);
      review!.write("Say it politely");
      expect([it.isPanelOpen, it.panelTab]).toEqual([true, "Plan"]);
      it.closesPlan();
      expect([it.isReviewing, it.isPanelOpen, it.openTabs.includes("Plan")]).toEqual([false, false, false]);
      await until("it waits no more", () => !it.review && !it.isWorking);
      expect(it.plan!.state).toBe("waiting");
      it.write("typed meanwhile");
      it.opensPlan();
      await until("it is there again", () => it.isReviewing && !!it.review);
      expect([it.review!.notes, it.draft]).toEqual(["Say it politely", "typed meanwhile"]);
      it.settlesPlan(it.review!.answers[0]!);
      // The tab stays, to follow the work in.
      await until("the plan is worked on", () => it.plan?.state === "working" || !it.plan);
      it.readsPlan();
      await until("it is completed", () => notesOf(it).some((line) => line.startsWith("Plan completed")) && !it.plan);
      expect([it.plan, it.review, it.isReviewing]).toEqual([null, null, false]);
      expect([it.panelTab, it.planOver?.done]).toEqual(["Plan", 2]);
      await until("no command is held up by it", () => !it.slash.running);
      it.closesPlan();
      expect([it.hasTab("Plan"), it.isPanelOpen]).toEqual([false, false]);
      expect(world.requests().at(-1)).toContain("Say it politely");
    }));

  test("needs notes to be sent back, and is canceled", () =>
    World.with(PLANS, "all", async (world) => {
      const { it } = await begun(world);
      const answer = (id: string) => it.review!.answers.find((one) => one.id === id)!;
      it.settlesPlan(answer("send_back"));
      expect([it.review!.wants, it.isReviewing]).toEqual([true, true]);
      it.settlesPlan(answer("cancel"));
      await until("it is gone", () => !it.review && !it.plan);
      expect([it.hasTab("Plan"), it.isPanelOpen]).toEqual([false, false]);
      expect(notesOf(it).at(-1)).toContain("canceled");
    }));

  test("is handed off to a session that begins with it", () =>
    World.with([...PLANS, { to: "Greet in two languages", text: "I begin." }], "all", async (world) => {
      const { desk, it } = await begun(world);
      let next: Conversation | null = null;
      desk.shown = (to) => {
        next = to;
        desk.shows(to);
      };
      it.settlesPlan(it.review!.answers.find((one) => one.id === "hand_off")!);
      await until("the other session works", () => !!next && linesOf(next).some((line) => line.startsWith("reply:")));
      expect(next!.session).not.toBe(it.session);
      await until("it has the plan", () => next!.plan?.state === "working");
      expect(it.plan).toBeNull();
    }));

  test("is read once, doesn't open a hidden panel, and leaves nothing of itself to the next one", () =>
    World.with([...PLANS, { run: ["sleep 2; plan done 1 2"] }, { text: "It greets." }, { text: "What else?" }], "all", async (world) => {
      const { it } = await begun(world);
      // Approved within the turn, the model would read of it with the reply that ends the turn, and have nothing more to say.
      await until("the model has asked to read it", () => !it.isWorking);
      it.settlesPlan(it.review!.answers[0]!);
      await until("it is worked on", () => it.plan?.state === "working");
      const { slash } = it;
      const [really, ran] = [slash.run, [] as string[]];
      slash.run = (name, args) => (ran.push(name), Promise.resolve());
      it.readsPlan();
      await Promise.resolve();
      it.readsPlan();
      expect(ran).toEqual(["plan"]);
      slash.run = really;
      it.opensPlan();
      await until("its text is there", () => !!it.planRead);
      it.showPanel(false);
      await until("it is completed", () => !it.plan);
      expect([it.isPanelOpen, it.hasTab("Plan")]).toEqual([false, false]);
      it.write("typed meanwhile");
      await until("the turn is over", () => !it.isWorking && !it.slash.running);
      it.run("plan", "Something else");
      await until("the next one begins", () => it.plan?.state === "planning");
      expect([it.planRead, it.isPanelOpen]).toEqual([null, false]);
    }));

  test("can still be read while Servo changes it", () =>
    World.with([...PLANS, { run: [`sleep 2; ${WRITE.replace("two languages", "three languages")}`] }, { text: "Read the new one." }], "all", async (world) => {
      const { it } = await begun(world);
      await until("the model has asked to read it", () => !it.isWorking);
      const { review } = it;
      review!.turns(2);
      review!.write("In three");
      it.settlesPlan(review!.answers.find((one) => one.id === "send_back")!);
      await until("Servo changes it", () => !it.review && it.plan?.state === "planning");
      expect([it.planSent!.tabs.map((tab) => tab.name), it.planSent!.tab, it.planSent!.question, it.planSent!.answers, it.panelTab, it.draft]).toEqual([["Plan", "Tasks", "notes.md"], 2, null, [], "Plan", ""]);
      await until("the next one is there", () => it.isReviewing && it.review !== review);
      expect([it.review!.title, it.planSent]).toEqual([expect.stringContaining("three languages"), null]);
    }));
});
