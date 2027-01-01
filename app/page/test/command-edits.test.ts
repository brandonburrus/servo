import type * as Servo from "servo-protocol";
import { expect, test } from "vitest";
import { CommandEdits, type Edited, callsIn, editOf } from "../src/model/command-edits";
import { Transcript } from "../src/model/transcript";
import type { Asks } from "../src/model/undo";

const file = (path: string, status: Servo.ChangeStatus, added = 0, removed = 0): Servo.ChangedFile =>
  ({ path, status, content: [null, null], sizes: [null, null], counts: { added, removed } });
const set = (call: string, ...files: Servo.ChangedFile[]): Edited => ({ about: "", view: { kind: "command", call }, files });
const command = (order: number, call: string, more: object = {}): Servo.Block =>
  ({ id: `0.${order}`, order, state: "done", text: "", kind: "command", command: "make", call_id: call, ran: "ok", folds: true, counts: { commands: 1 }, ...more }) as Servo.Block;
const settled = () => new Promise((done) => setTimeout(done));

test("a file counts once, as what became of it, with the lines of every command", () => {
  const made = set("1", file("a", "added", 10));
  expect(editOf([])).toBeNull();
  expect(editOf([made, set("2", file("a", "modified", 2, 1))])).toEqual({ kind: "new", files: 1, counts: { added: 12, removed: 1 } });
  expect(editOf([made, set("2", file("b", "modified", 1, 1))])).toMatchObject({ kind: "edit", files: 2 });
  expect(editOf([made, set("2", { ...file("b", "renamed"), renamed_from: "a" })])).toMatchObject({ kind: "new", files: 1 });
  expect(editOf([set("1", file("a", "deleted", 0, 4)), set("2", file("b", "deleted"))])).toEqual({ kind: "gone", files: 2, counts: { added: 0, removed: 4 } });
  expect(editOf([made, set("2", file("a", "deleted", 0, 10))])).toMatchObject({ kind: "edit", files: 1 });
  expect(editOf([set("1", file("a", "modified", 1, 1)), set("2", file("a", "deleted", 0, 9))])).toMatchObject({ kind: "gone", files: 1 });
  // A picture has no lines.
  expect(editOf([set("1", { ...file("a.png", "added"), counts: null })])?.counts).toEqual({ added: 0, removed: 0 });
});

test("finished work says what changed once it is known, and keeps it", () => {
  const it = new Transcript(false);
  const blocks = [command(1, "1"), command(2, "2"), command(3, "3")];
  const parts = () => it.rows.flatMap((row) => (row.kind === "fold" ? row.fold.parts.map((one) => one.text) : []));
  it.show(blocks, false);
  expect(parts()).toEqual(["Ran 3 commands"]);
  const before = it.rows[0];
  it.learns([set("2", file("a", "added", 3))]);
  expect(it.rows[0]).not.toBe(before);
  expect(parts()).toEqual(["Ran 3 commands", "Created 1 file"]);
  it.learns([set("3", file("b", "modified", 1, 1))]);
  expect(parts()).toEqual(["Ran 3 commands", "Changed 2 files"]);
  it.put(command(3, "3", { took_ms: 9 }));
  it.show(blocks, false);
  expect(parts()).toEqual(["Ran 3 commands", "Changed 2 files"]);
  it.toggle(it.rows[0]!.id);
  expect(it.rows.slice(1).map((row) => row.kind === "block" && row.edited?.files.length)).toEqual([undefined, 1, 1]);
});

test("two commands with the same id of a call say nothing, since nobody can tell whose files they are", () => {
  const it = new Transcript(false);
  const text = () => it.rows.flatMap((row) => (row.kind === "fold" ? row.fold.parts.map((one) => one.text) : []));
  it.show([command(1, "1"), command(2, "2")], false);
  it.learns([set("1", file("a", "added", 3)), set("2", file("b", "modified", 1))]);
  expect(text()).toEqual(["Ran 2 commands", "Changed 2 files"]);
  it.put(command(3, "1"));
  expect(text()).toEqual(["Ran 3 commands", "Changed 1 file"]);
});

test("only a command that ran is asked for, and each of them once", async () => {
  const calls = callsIn([command(1, "1"), command(2, "2", { state: "live" }), command(3, "3", { ran: "refused" }), command(4, "4", { ran: "failed" })]);
  expect(calls).toEqual(["1", "4"]);
  const asked: string[][] = [];
  const found: Edited[] = [];
  let isGone = false;
  const ask = async (_: string, params: { calls: string[] }) => {
    asked.push(params.calls);
    if (isGone) throw new Error("gone");
    return { sets: params.calls.includes("4") ? [set("4", file("a", "added"))] : [] };
  };
  const it = new CommandEdits({ ask } as unknown as Asks, (sets) => found.push(...sets));
  it.look(calls);
  // What ends meanwhile is asked for together.
  it.look(["5"]);
  it.look(["5", "6"]);
  await settled();
  expect(asked).toEqual([["1", "4"], ["5", "6"]]);
  expect(found.map((it) => it.files.length)).toEqual([1]);
  isGone = true;
  it.look(["7"]);
  await settled();
  isGone = false;
  it.look(["7", "1"]);
  await settled();
  expect(asked.slice(2)).toEqual([["7"], ["7"]]);
});

test("the lines of a file are read once, and again after a failure", async () => {
  let [reads, isGone] = [0, true];
  const ask = async () => {
    reads += 1;
    if (isGone) throw new Error("gone");
    return { kind: "hunks", hunks: [{ before: 1, after: 1, lines: [{ side: "after", text: "x" }] }] };
  };
  const it = new CommandEdits({ ask } as unknown as Asks, () => {});
  const own = set("1", file("a", "added", 1));
  expect((await it.linesOf(own, own.files[0]!)).is).toBe("failed");
  isGone = false;
  expect((await it.linesOf(own, own.files[0]!)).is).toBe("lines");
  await it.linesOf(own, own.files[0]!);
  expect(reads).toBe(2);
});
