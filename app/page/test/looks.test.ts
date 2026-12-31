import type * as Servo from "servo-protocol";
import { describe, expect, test } from "vitest";
import { colored } from "../src/model/colors";
import { isShown, rowsOf } from "../src/model/rows";
import { effortName, ended } from "../src/model/words";
import { price, room } from "../src/ui/ModelCard";
import { SPACE_ICONS, iconsFor, isSpaceIcon } from "../src/ui/icons";

describe("the card of a model", () => {
  test("says its room", () => {
    expect([200_000, 262_144, 1e6, 1_048_576, 8192, 512].map(room)).toEqual(["200k", "262k", "1M", "1M", "8.2k", "512"]);
  });
  test("says a price with the cents it needs", () => {
    expect([4e6, 2.5e6, 200_000, 42_000, 0].map(price)).toEqual(["$4", "$2.50", "$0.20", "$0.042", "$0"]);
  });
  test("names the efforts", () => {
    expect(["low", "xhigh", ""].map(effortName)).toEqual(["Low", "XHigh", ""]);
  });
});

describe("code in colors", () => {
  test("a language that is known", () => {
    expect(colored('let a = "<b>";', "rust")).toEqual([[
      { text: "let", color: "--kk" }, { text: " ", color: null }, { text: "a", color: "--kv" }, { text: " = ", color: null }, { text: '"<b>"', color: "--ks" }, { text: ";", color: null },
    ]]);
  });
  test("one that is not known, and no language", () => {
    expect(colored("a\nb", "no-such")).toEqual([[{ text: "a", color: null }], [{ text: "b", color: null }]]);
    expect(colored("a", null)).toEqual([[{ text: "a", color: null }]]);
  });
  test("loses no text", () => {
    const code = 'fn main() {\n    println!("{} & <i>", 1);\n}';
    expect(colored(code, "rust").map((line) => line.map((it) => it.text).join("")).join("\n")).toBe(code);
  });
});

test("a turn ends in whole seconds, but for one that took less", () => {
  const turn = (took_ms: number | null, reason = "completed") => ended({ kind: "turn_end", reason, took_ms } as unknown as Servo.TurnEndBlock);
  expect([turn(41_900), turn(91_000), turn(300), turn(null), turn(2000, "error")])
    .toEqual(["Completed in 41s", "Completed in 1m 31s", "Completed in 300ms", "Completed", "Failed after 2s"]);
});

test("a command that waits for its card has no line of its own", () => {
  const held = (ran: Servo.CommandState, order: number) => ({
    block: { kind: "command", command: "ls", id: `${order}.0`, order, ran, state: "live", text: "List", counts: {} } as unknown as Servo.Block,
    order, revision: 0, line: "",
  });
  const detail = { folds: true, commands: "command" } as Parameters<typeof rowsOf>[3];
  expect(rowsOf([held("waiting", 1), held("running", 2)], new Set(), null, detail).map((it) => it.order)).toEqual([2]);
});

test("a question that was just allowed is not shown beside its command", () => {
  const asked = (answer: string | null, state: string) => isShown({ kind: "permission", answer, state } as unknown as Servo.Block);
  expect([asked(null, "live"), asked("once", "live"), asked("deny", "live"), asked("once", "done")]).toEqual([false, false, true, true]);
});

test("the icon of a workspace is found by its name, by another word for it, and by its category", () => {
  const found = (text: string) => iconsFor(text).flatMap((it) => it.icons);
  expect(iconsFor("")).toHaveLength(SPACE_ICONS.length);
  expect(found("tree pine")).toEqual(["tree-pine"]);
  expect(found("Money")).toContain("wallet");
  expect(found("food")).toEqual(expect.arrayContaining(["pizza", "coffee"]));
  expect(iconsFor("no such thing")).toEqual([]);
  // No icon is there twice, and one that a workspace may have from before is still there.
  expect(new Set(found("")).size).toBe(found("").length);
  for (const name of ["folder", "zap", "leaf", "message-circle", "git-branch"]) expect(isSpaceIcon(name)).toBe(true);
});
