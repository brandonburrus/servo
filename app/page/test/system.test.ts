import { expect, test } from "vitest";
import { keyed } from "../src/model/system";

test("shortcuts are written as the keyboard has them", () => {
  expect(keyed("New  ⇧⌘N")).toBe("New  ⇧⌘N");
  const all: [string, string][] = [
    ["⌘N", "Ctrl+N"], ["⇧⌘N", "Ctrl+Shift+N"], ["⌥⌘B", "Ctrl+Alt+B"], ["⌃`", "Ctrl+`"], ["Back  ⌘[", "Back  Ctrl+["], ["Stop  ⌘.", "Stop  Ctrl+."],
    ["Send into this turn  ⏎, or after it  ⌘⏎", "Send into this turn  Enter, or after it  Ctrl+Enter"], ["The one above  ⇧↩", "The one above  Shift+Enter"],
    ["⌘Return does the other one", "Ctrl+Enter does the other one"], ["Plan: 2 parts", "Plan: 2 parts"],
  ];
  for (const [apple, other] of all) expect(keyed(apple, false)).toBe(other);
});
