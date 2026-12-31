import type * as Servo from "servo-protocol";
import { describe, expect, test } from "vitest";
import { type Inspector, keysOf } from "../src/model/inspector";
import { jsonLines } from "../src/model/json-lines";
import { runsHere } from "../src/model/own";
import { Place } from "../src/model/place";
import { detailsOf, figuresOf, reviewOf, sentOf, verdictOf } from "../src/model/sheet";
import { type Reply, SERVO, World, linesOf, until } from "./world";

const text = (json: string) => jsonLines(json).map((line) => line.map((it) => it.text).join("")).join("\n");

describe("a raw request", () => {
  test("has a line for each value, and says what JSON says", () => {
    const value = { a: [1, { b: "x \"y\" \\ {,}" }, []], c: {}, d: null, e: -1.5e3 };
    expect(text(JSON.stringify(value))).toBe(JSON.stringify(value, null, 2));
  });
  test("keeps numbers and escapes as they were sent", () =>
    expect(text('{"n":1.0,"big":12345678901234567890,"s":"\\u00e9\\n"}')).toBe('{\n  "n": 1.0,\n  "big": 12345678901234567890,\n  "s": "\\u00e9\\n"\n}'));
  test("has the lines of a log one after the other", () => expect(text('{"a":1}\n{"b":2}')).toBe('{\n  "a": 1\n}\n{\n  "b": 2\n}'));
  test("cuts a very long string where it is drawn", () => {
    const [line] = jsonLines(JSON.stringify("x".repeat(100_000)));
    expect(line!.map((it) => it.text).join("").length).toBeLessThan(21_000);
  });
});

test("a row is known by its text and by the agent it is within", () => {
  const row = (text: string, within?: number) => ({ text, ...(within === undefined ? {} : { within }) }) as Servo.BrowserRow;
  expect(keysOf([row("a"), row("a"), row("a", 3), row("Agent b"), row("a", 3)])).toEqual(["/a#1", "/a#2", "/Agent b#1/a#1", "/Agent b#1", "/Agent b#1/a#2"]);
});

const field = (name: string, value: string): Servo.PagePart => ({ type: "field", name, value, tone: "prose" });
const heading = (text: string, tone: Servo.Role = "prose"): Servo.PagePart => ({ type: "heading", text, tone });

test("the details have the figures first, and lose nothing but the ways to the other forms", () => {
  const { facts, sections, gone } = detailsOf([
    { type: "note", text: "No longer sent to the model." }, { type: "link", row: 9, text: "A summary took its place at 14:06:21 ›" },
    { type: "command", text: "ls" }, heading("Result", "user"), { type: "output", text: "a" }, heading("Cost and time"), field("Cost", "$1"), { type: "note", text: "Why" },
    heading("What was sent"), { type: "link", sheet: "request", text: "To the model ›" },
  ]);
  expect(gone).toEqual({ text: "A summary took its place.", row: 9 });
  expect(facts.map((it) => it.name)).toEqual(["Cost"]);
  expect(sections.map((it) => [it.head?.text, it.parts.map((one) => one.type)])).toEqual([[undefined, ["note"]], ["Command", ["command"]], ["Result", ["output"]]]);
});

test("the figures of a step have one thing each, what it took and cost first", () => {
  const step = { took: "4.0s", cost: "$0.01", isCompaction: false, isTold: false };
  const said = (facts: Servo.PagePart[], of = step) => figuresOf(facts as Servo.PagePartField[], of).map((it) => `${it.name}: ${it.value}`);
  expect(said([
    field("Started", "10:00:00"), field("Model", "large, answered in 1.0s"), field("Tokens in", "2,000, 75% from cache"), field("Tokens out", "100"),
    field("Cost", "$0.0050"), field("Context after", "2.1k"), field("Added", "300"), field("Ran for", "4.0s, of 30s allowed"), field("Folder", "/a, b"),
  ])).toEqual([
    "Took: 4.0s", "Cost: $0.0050", "Context after: 2.1k", "Added: 300", "Model: large", "Tokens in: 2,000", "From cache: 75%", "Tokens out: 100", "Answered in: 1.0s", "Time limit: 30s", "Folder: /a, b",
  ]);
  expect(said([field("Started", "10:00:00"), field("Model", "large, answered in 1.0s")], { ...step, took: "", isTold: true })).toEqual(["Took: Not run", "Cost: $0.01", "Model: large", "Answered in: 1.0s"]);
  expect(said([field("Sent", "with 2 requests, unchanged"), field("Size", "~3k")])).toEqual(["Sent: with 2 requests, unchanged", "Size: ~3k"]);
});

test("a message is known by who sent it", () => {
  const fold = (name: string, more: Partial<Servo.PagePartFold> = {}) => sentOf({ type: "fold", name, parts: [], preview: "p", ...more });
  expect(["System prompt", "Tool definition: bash", "12 earlier messages", "3 You", "4 The agent", "5 Result of: Step 1", "Sends data"].map((name) => {
    const { role, head, about } = fold(name);
    return [role, head, about];
  })).toEqual([
    ["System", "p", undefined], ["Tools", "bash", "p"], ["Earlier", "12 earlier messages", "p"], ["You", "p", undefined], ["Model", "p", undefined], ["Tool", "Step 1", "p"], ["", "Sends data", "p"],
  ]);
});

test("a review says who answered and what came of it", () => {
  expect(verdictOf([heading("Held back by the reviewer, not run", "warn"), field("Reviewer", "answered in 0.3s, counts a yes from 22%")])).toEqual({ is: "held", said: "Held back by the reviewer, not run", took: "0.3s" });
  expect(verdictOf([heading("Result")])).toBeNull();
  const { model, sent } = reviewOf([field("Model", "Jev"), heading("What it was shown"), { type: "text", text: "x" }, heading("How it was told to answer"), { type: "text", text: "y" }]);
  expect([model, sent.map((it) => it.role)]).toEqual(["Jev", ["Shown", "System"]]);
  const asked = reviewOf([heading("What it was asked"), { type: "fold", name: "Publishes", preview: "Does it?", size: "harm.publishes", parts: [] }]).sent[0]!;
  expect(asked.parts).toEqual([{ type: "fold", name: "Publishes", preview: "Does it?", parts: [] }]);
});

const listed = (it: Inspector) => it.steps.map((step) => step.text);
async function inspected(replies: Reply[], act: (it: { place: Place; world: World; say: (text: string) => Promise<void>; read: () => Promise<Inspector> }) => Promise<void>) {
  await World.with(replies, "all", async (world) => {
    const desk = await world.desk();
    const place = new Place(desk);
    place.new(await desk.add(world.project));
    const it = place.conversation!;
    let ends = 0;
    const say = async (text: string) => {
      it.write(text);
      it.send();
      ends += 1;
      await until("the turn ends", () => linesOf(it).filter((line) => line.startsWith("end:")).length === ends);
    };
    const read = async () => {
      runsHere(place, it, "inspect", "");
      const { inspector } = place;
      await until("the session is read", () => !!inspector!.browser && !!inspector!.shown);
      return inspector!;
    };
    await act({ place, world, say, read });
  });
}

describe.skipIf(!SERVO)("the inspector with the real Servo", { timeout: 60_000 }, () => {
  test("lists the steps, reads each form, and leaves to where it was", () =>
    inspected([{ text: "I look.", run: ["echo hello", "cat nothing-here"] }, { text: "It is done." }], async ({ place, say, read }) => {
      const conversation = place.conversation!;
      runsHere(place, conversation, "inspect", "");
      expect(place.inspector, "there is nothing to look at yet").toBeNull();
      await say("Look around");
      const it = await read();
      expect(listed(it)).toEqual(expect.arrayContaining(["Whole session", "System prompt", "Tool definitions", "Look around", "Step 1", "Step 2", "It is done."]));
      expect(it.stepOf(it.picked).text, "it begins at the newest").toBe("It is done.");
      expect(it.forms).toEqual(["details", "request", "request_body", "records"]);

      it.show("request_body");
      await until("the request is read", () => it.shown?.form === "request_body");
      const body = it.sheet(it.picked, "request_body") as Servo.PagePart[];
      const exact = body.find((one) => one.type === "output")!.text;
      expect(JSON.parse(text(exact))).toEqual(JSON.parse(exact));

      it.look(3);
      expect(it.steps.map((step) => [step.command, step.by?.text])).toEqual([["echo hello", "Mode"], ["cat nothing-here", "Mode"]]);
      it.look(2);
      expect(listed(it)).toContain("Step 2");
      expect(it.steps.find((step) => step.text === "Step 2")!.flag?.text).toBe("exit 1");
      it.look(4);
      it.sort("Time");
      const times = it.steps.map((step) => step.row.cells![6]!.value ?? -1);
      expect(times).toEqual([...times].sort((a, b) => b - a));
      it.sort("Time");
      expect(it.sorted).toBeNull();
      expect(listed(it)).not.toContain("Whole session");

      it.look(0);
      it.type("nothing-here");
      await until("Servo finds it", () => listed(it).includes("Step 2"));
      expect(listed(it)).not.toContain("Step 1");
      expect(it.back()).toBe(true);
      expect(it.typed).toBe("");
      expect(it.back()).toBe(false);

      place.leaveInspector();
      expect([place.inspector, place.conversation]).toEqual([null, conversation]);
      place.move(-1);
      expect(place.inspector).toBe(it);
    }));

  test("says what is newer, and keeps the chosen step when it reads again", () =>
    inspected([{ run: ["echo one"] }, { text: "First." }, { run: ["echo two"] }, { text: "Second." }], async ({ say, read }) => {
      await say("Begin");
      const it = await read();
      expect(it.fresh).toBe(0);
      const at = it.steps.find((step) => step.text === "Step 1")!.at;
      it.pick(at);
      await say("Go on");
      expect(it.fresh).toBe(3);
      expect(listed(it)).not.toContain("Second.");
      await it.read();
      expect(it.fresh).toBe(0);
      expect(listed(it)).toContain("Second.");
      expect(it.stepOf(it.picked).text).toBe("Step 1");
      await until("it is drawn", () => it.shown?.at === it.picked);
    }));

  test("reads the session again when Servo was started anew", () =>
    inspected([{ text: "First." }], async ({ world, say, read }) => {
      await say("Begin");
      const it = await read();
      world.desks[0]!.host.kill();
      await world.desks[0]!.host.gone;
      await until("Servo is back", () => world.desks[0]!.desk.server.state.is === "ready");
      it.show("records");
      await until("the records are read", () => it.shown?.form === "records");
      expect(Array.isArray(it.sheet(it.picked, "records"))).toBe(true);
    }));

  test("goes into an agent, and back to the step that started it", () =>
    inspected([
      { run: ["agent start --name Look 'Look around'"] }, { text: "Started." }, { to: "Look around", text: "Nothing there." }, { text: "It found nothing." },
    ], async ({ place, say, read }) => {
      await say("Begin");
      await until("the agent ends", () => place.conversation!.agents.some((one) => one.state === "finished"));
      const it = await read();
      const agent = it.steps.find((step) => step.isAgent)!;
      expect(agent.text).toBe("Look");
      it.pick(agent.at);
      place.inspectAgent(it.keyOf(agent.at));
      expect(it.way.map((one) => one.name)).toEqual(["Look"]);
      expect(listed(it)[0]).toBe("Whole run of this agent");
      expect(it.stepOf(it.picked).text).toBe("Whole run of this agent");
      expect(it.outer).toBe("");
      place.move(-1);
      expect(it.way).toEqual([]);
      expect(it.picked).toBe(agent.at);
      place.move(1);
      expect(it.way.length).toBe(1);
      place.leaveInspector();

      // From the conversation of the agent it begins with what that one did.
      place.enter(place.conversation!.agents[0]!.id);
      place.inspect();
      const next = place.inspector!;
      await until("it is read", () => !!next.browser);
      expect(next.way.map((one) => one.name)).toEqual(["Look"]);
    }));

  test("keeps only a few sessions open in Servo", () =>
    inspected([{ text: "First." }], async ({ place, say, read }) => {
      await say("Begin");
      for (let n = 0; n < 12; n += 1) {
        const it = await read();
        expect(it.problem).toBeNull();
        place.leaveInspector();
      }
    }));
});
