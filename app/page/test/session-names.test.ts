import type * as Servo from "servo-protocol";
import { expect, test } from "vitest";
import type { Desk } from "../src/model/desk";
import { Finder } from "../src/model/offers";
import { aboutSession, listed, nearbyIn, nearbyOf, sessionNamed, sessionsSource } from "../src/model/session-names";

const row = (id: string, title: string | null, more: Partial<Servo.SessionRow> = {}) =>
  ({ id, title, root: "/work", cwd: "/work", updated_at: `2027-01-0${id.at(-1)}`, ...more }) as Servo.SessionRow;
const ROWS = [
  row("01KAAAAAAAAAAAAAAAAAAAAAA1", "Rate limiter", { running: { state: "working" } as Servo.Now }),
  row("01KBBBAAAAAAAAAAAAAAAAAAA2", "Same name"), row("01KBBBBAAAAAAAAAAAAAAAAAA3", "Same name"),
  row("01KCCCAAAAAAAAAAAAAAAAAAA4", 'Say "hello"'), row("01KDDDAAAAAAAAAAAAAAAAAAA5", null),
  row("01KEEEAAAAAAAAAAAAAAAAAAA6", "Rate limiter of billing", { root: "/other", cwd: "/other", running: { state: "needs_you" } as Servo.Now }),
  row("01KFFFAAAAAAAAAAAAAAAAAAA7", "Put away", { archived: true }), row("01KGGGAAAAAAAAAAAAAAAAAAA8", "An agent", { parent_id: "01KAAA" }),
  row("01KHHHAAAAAAAAAAAAAAAAAAA9", "This one"),
];
const OWN = "01KHHHAAAAAAAAAAAAAAAAAAA9";
const desk = { all: ROWS, nameOf: (root: string) => ({ "/other": "Billing" })[root] ?? root } as unknown as Desk;

test("a name is a title in quotes, or the start of an ID where a title does not tell one from the others", () => {
  expect(nearbyIn(desk, "/work", OWN, "").map((it) => [it.value, it.project])).toEqual([
    ["01KDDD", null], ["01KCCC", null], ["01KBBBB", null], ["01KBBBA", null], ['"Rate limiter"', null], ['"Rate limiter of billing"', "Billing"],
  ]);
  expect(nearbyIn(desk, "/work", OWN, '"RATE').map((it) => it.state)).toEqual(["working", "needs the user"]);
  expect(nearbyIn(desk, "/work", OWN, "01kccc").map((it) => it.title)).toEqual(['Say "hello"']);
});

test("a name leads to its session, first in the project", () => {
  const found = (path: string, isQuoted = false, root = "/work") => sessionNamed(desk, root, OWN, { path, isQuoted })?.id.slice(0, 6) ?? null;
  expect([found("Rate limiter", true), found("01kaaa"), found("01KEEE"), found("Rate limiter of billing", true)]).toEqual(["01KAAA", "01KAAA", "01KEEE", "01KEEE"]);
  expect([found("rate limiter", true), found("Put away", true), found("An agent", true), found("This one", true), found("01KZZZ")]).toEqual([null, null, null, null, null]);
  expect(aboutSession(desk, "/work", ROWS[5]!)).toBe("Billing, needs you");
});

test("a title is listed as Servo does it", () => {
  expect(listed("  two\n words ")).toBe("two words");
  expect([...listed("x".repeat(61))]).toHaveLength(60);
  expect(listed("x".repeat(61)).endsWith("x…")).toBe(true);
});

test("the list after an & has this project first, and opens for no other &", async () => {
  const given: Servo.Completions = { rows: [
    { value: '"Rate limiter"', label: '"Rate limiter"', detail: "working · 01KAAA" }, { value: "01KBBBA", label: '"Same name"', detail: "saved · 01KBBBA" }, { value: "01KDDD", detail: "idle · 01KDDD" },
    { value: "", detail: "1 more", kind: "elsewhere" },
  ] };
  const others: Servo.Completions = { rows: [{ value: '"Invoices"', label: '"Invoices"', detail: "billing · needs the user · 01KEEE" }] };
  const asked: string[] = [];
  const finder = new Finder([sessionsSource(async (typed) => {
    asked.push(typed);
    return typed === "none" ? [] : [...nearbyOf(given), ...nearbyOf(others, true)];
  })], (text, at) => finder.look(text, at));
  const types = async (text: string) => {
    finder.look(text, text.length);
    await Promise.resolve().then(() => {});
  };
  for (const text of ["a && b", "R&D", "a & b", "!ls &"]) {
    await types(text);
    expect(finder.isOpen, text).toBe(false);
  }
  await types('Ask &"Rate l');
  expect(asked).toEqual(["Rate l"]);
  expect(finder.offers!.rows.map((it) => [it.name, it.note, it.group, it.tags?.map((tag) => tag.text), it.put])).toEqual([
    ["Rate limiter", undefined, "This project", ["Working"], '&"Rate limiter" '],
    ["Same name", undefined, "This project", ["01KBBBA"], "&01KBBBA "],
    ["Session 01KDDD", undefined, "This project", [], "&01KDDD "],
    ["Invoices", "billing", "Other projects", ["Needs you"], '&"Invoices" '],
  ]);
  await types("&none");
  expect([finder.isOpen, finder.offers!.none]).toEqual([true, "No session is called that"]);
});
