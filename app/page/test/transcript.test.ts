import type * as Servo from "servo-protocol";
import { expect, test } from "vitest";
import { firstNewer } from "../src/model/rows";
import { Transcript } from "../src/model/transcript";

const block = (order: number, content: object, more: object = {}): Servo.Block =>
  ({ id: `0.${order}`, order, state: "done", text: `text ${order}`, ...content, ...more }) as Servo.Block;
const reply = (order: number, markdown = "Yes", state = "done") =>
  block(order, { kind: "reply", markdown }, { state });
const command = (order: number, state = "done") =>
  block(order, { kind: "command", command: "make", ran: "ok", took_ms: 1000 }, {
    state, folds: true, counts: { commands: 1 },
  });
const thought = (order: number, markdown: string, state = "live") =>
  block(order, { kind: "thought", markdown }, { state, folds: true, counts: { thought_ms: 9 } });

const said = (it: Transcript) =>
  it.rows.map((row) =>
    row.kind === "fold"
      ? `${row.fold.isOpen ? "v" : ">"} ${row.fold.line}`
      : `${row.isInside ? "  " : ""}${row.isOpen ? "open " : ""}${row.order}${row.isFold ? " folded" : ""}`,
  );
const paced = () => {
  const it = new Transcript();
  const clock = { time: 0 };
  it.now = () => clock.time;
  return { it, clock };
};
const markdownOf = (it: Transcript, at = 0) => {
  const row = it.rows[at];
  return row?.kind === "block" && "markdown" in row.block ? row.block.markdown : "";
};

test("finished work is on one line until it is opened", () => {
  const it = new Transcript(false);
  it.show([reply(1), command(2), command(3), reply(4), command(5), command(6, "live")], false);
  expect(said(it)).toEqual(["1", "> Ran 2 commands", "4", "5 folded", "6"]);
  it.toggle(it.rows[1]!.id);
  it.toggle(it.rows[2]!.id);
  expect(said(it)).toEqual(["1", "v Ran 2 commands", "  open 2", "  3", "4", "5 folded", "6"]);
  // It grows and stays open.
  it.remove("0.4");
  expect(said(it)).toEqual(["1", "v Ran 3 commands", "  open 2", "  3", "  5", "6"]);
  it.toggle(it.rows[1]!.id);
  expect(said(it)).toEqual(["1", "> Ran 3 commands", "6"]);
});

test("the owner says how much shows", () => {
  const it = new Transcript(false);
  it.show([reply(1), command(2), command(3), reply(4), command(5)], false);
  it.detail = { folds: false, commands: "command" };
  expect(said(it)).toEqual(["1", "2", "3", "4", "5"]);
  it.detail = { folds: false, commands: "output" };
  expect(said(it)).toEqual(["1", "open 2", "open 3", "4", "open 5"]);
  it.toggle(it.rows[1]!.id);
  expect(said(it)).toEqual(["1", "2", "open 3", "4", "open 5"]);
});

test("what grows changes one row, and one that isn't there is passed over", () => {
  const it = new Transcript(false);
  it.show([reply(1), reply(2, "Wh", "live")], false);
  const first = it.rows[0];
  it.grow({ add: "y?", id: "0.2", part: "markdown" });
  expect(markdownOf(it, 1)).toBe("Why?");
  expect(it.rows[0]).toBe(first);
  it.grow({ add: "y?", id: "0.9", part: "markdown" });
  it.grow({ add: "y?", id: "nonsense", part: "markdown" });
  expect(it.rows.length).toBe(2);
});

test("older blocks go before", () => {
  const it = new Transcript(false);
  it.show([command(10), reply(11)], true);
  // It is before the first one, so it comes with its page.
  it.put(reply(3));
  expect(said(it)).toEqual(["10 folded", "11"]);
  it.putOlder([reply(3), command(9)], false);
  expect(said(it)).toEqual(["3", "> Ran 2 commands", "11"]);
  expect(it.oldest).toBe("0.3");
});

test("a quick command stays, and then the newest shows", () => {
  const { it, clock } = paced();
  it.show([reply(1, "Hi")], false);
  for (const order of [2, 3, 4, 5]) {
    it.put(command(order, "live"));
    it.put(command(order));
    clock.time += 0.1;
  }
  expect(said(it)).toEqual(["1", "2"]);
  clock.time = 0.95;
  it.pass();
  expect(said(it)).toEqual(["1", "> Ran 3 commands", "5"]);
  clock.time = 1.9;
  it.pass();
  expect(said(it)).toEqual(["1", "> Ran 4 commands"]);
  expect(it.due).toBeNull();
});

test("an answer folds them at once", () => {
  const { it } = paced();
  it.put(command(2));
  it.put(command(3, "live"));
  expect(said(it)).toEqual(["2"]);
  // Nothing to read yet.
  it.put(reply(4, "", "live"));
  expect(said(it)).toEqual(["2"]);
  it.grow({ add: "So", id: "0.4", part: "markdown" });
  expect(said(it)).toEqual(["2 folded", "3", "4"]);
});

test("a thought shows its newest line for a second", () => {
  const { it, clock } = paced();
  const grow = (add: string) => it.grow({ add, id: "0.1", part: "markdown" });
  it.put(thought(1, "**Read"));
  expect(it.rows[0]!.line).toBe("Read");
  clock.time = 0.2;
  grow("ing** the file\n\n");
  expect(it.rows[0]!.line).toBe("Reading the file");
  grow("Second");
  grow(" one\nThird");
  expect(it.rows[0]!.line).toBe("Reading the file");
  clock.time = 1;
  it.pass();
  expect(it.rows[0]!.line).toBe("Third");
  it.toggle(it.rows[0]!.id);
  expect(markdownOf(it)).toBe("**Reading** the file\n\nSecond one\nThird");
  it.put(thought(1, "All", "done"));
  expect(it.due).toBeNull();
});

test("text comes evenly and is never late", () => {
  const { it, clock } = paced();
  it.put(reply(1, "", "live"));
  let before = 0;
  let most = 0;
  for (let frame = 0; frame < 60; frame += 1) {
    clock.time = frame * 0.033;
    if (frame < 40 && frame % 4 === 0) it.grow({ add: "a".repeat(40), id: "0.1", part: "markdown" });
    it.pass();
    const shown = markdownOf(it).length;
    most = Math.max(most, shown - before);
    before = shown;
  }
  expect(before).toBe(400);
  expect(most).toBeLessThan(32);
  // What ends it shows it whole.
  it.grow({ add: "bbbbbbbbbb", id: "0.1", part: "markdown" });
  expect(markdownOf(it).length).toBe(402);
  it.put(reply(1, "Done and whole"));
  expect(markdownOf(it).length).toBe(14);
  expect(it.due).toBeNull();
});

test("any changes in any order leave each row once", () => {
  let state = 7;
  const random = (most: number) => (state = (state * 48_271) % 2_147_483_647) % most;
  for (let round = 0; round < 40; round += 1) {
    const it = new Transcript(false);
    it.show([reply(500)], false);
    for (let step = 0; step < 80; step += 1) {
      const order = 1 + random(40);
      const what = random(10);
      if (what === 0) it.remove(`0.${order}`);
      else if (what === 1) it.toggle(it.rows[random(20)]?.id ?? "");
      else if (what < 5) it.put(reply(order, order % 7 === 0 ? "" : "Yes"));
      else it.put(command(order, what === 5 ? "live" : "done"));
      expect(new Set(it.rows.map((row) => row.id)).size).toBe(it.rows.length);
    }
  }
});

test("a page that goes on from what is there keeps the older pages", () => {
  const it = new Transcript(false);
  it.show([reply(5), reply(6)], true);
  it.putOlder([reply(3), reply(4)], true);
  it.show([reply(5), reply(6, "More"), reply(7)], true);
  expect([said(it), it.hasOlder]).toEqual([["3", "4", "5", "6", "7"], true]);
  // All there is, and a page that has nothing in common with it, stand in its place.
  it.show([reply(1), reply(5)], false);
  expect([said(it), it.hasOlder]).toEqual([["1", "5"], false]);
  it.show([reply(8), reply(9)], true);
  expect([said(it), it.hasOlder]).toEqual([["8", "9"], true]);
});

test("what is new begins at the same row while commands come and go into their fold", () => {
  const it = new Transcript(false);
  it.show([reply(1), command(2), command(3)], false);
  const at = () => firstNewer(it.rows, 3);
  expect(at()).toBe(-1);
  const seen: number[] = [];
  for (const order of [4, 5, 6]) {
    for (const state of ["live", "done"]) {
      it.put(command(order, state));
      seen.push(at());
    }
  }
  it.put(reply(7));
  expect([...seen, at()]).toEqual([1, 1, 1, 1, 1, 1, 1]);
  // Without work before it, it begins at what is new itself.
  it.show([reply(1), reply(2)], false);
  it.put(command(4, "live"));
  expect(at()).toBe(2);
});

test("what was allowed says nothing before its command has ended", () => {
  const it = new Transcript(false);
  const asked = { kind: "permission", permission_id: "p", line: "make", answer: "once" };
  const kinds = () => it.rows.map((row) => (row.kind === "block" ? row.block.kind : row.fold.line));
  it.show([reply(1), block(2, asked)], false);
  expect(kinds()).toEqual(["reply"]);
  it.put(command(3, "live"));
  expect(kinds()).toEqual(["reply", "command"]);
  it.put(command(3));
  expect(kinds()).toEqual(["reply", "Ran 1 command"]);
  it.put(block(2, { ...asked, answer: "deny" }));
  expect(kinds()).toContain("permission");
});
