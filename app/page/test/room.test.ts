import { expect, test } from "vitest";
import { roomFor } from "../src/model/room";

const room = (window: number, more: Partial<Parameters<typeof roomFor>[0]> = {}) => {
  const it = roomFor({ window, hasPanel: true, isWide: false, hasSide: true, keepsSide: false, chosen: null, ...more });
  return `${it.is} ${it.is === "beside" ? it.width : ""}${it.tucks ? " tucks" : ""}`.trim();
};

test("a side question has a column of its own, and what gives way goes in one order", () => {
  expect([1600, 1440, 1439, 1168, 1167].map((it) => room(it))).toEqual(["beside 348", "beside 348", "beside 348 tucks", "beside 348 tucks", "over"]);
  // Without the panel there is more room, and below 900 there is no panel.
  expect([1060, 1059, 788, 787].map((it) => room(it, { hasPanel: false }))).toEqual(["beside 348", "beside 348 tucks", "beside 348 tucks", "over"]);
  expect(room(900)).toBe("beside 348 tucks");
  expect(room(1100, { isWide: true })).toBe("beside 348");
  expect(room(1099, { isWide: true })).toBe("beside 348 tucks");
});

test("a sidebar that the owner showed or hid stays that way", () => {
  expect(room(1300, { keepsSide: true })).toBe("over");
  expect(room(1500, { keepsSide: true })).toBe("beside 348");
  expect(room(1300, { hasSide: false })).toBe("beside 348");
});

test("a column that was made wide gives way first, and a narrow one leaves more room", () => {
  expect([1700, 1500, 1440, 1439].map((it) => room(it, { chosen: 500 }))).toEqual(["beside 500", "beside 408", "beside 348", "beside 500 tucks"]);
  expect(room(1400, { chosen: 308 })).toBe("beside 308");
});
