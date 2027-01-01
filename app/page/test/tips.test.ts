import { beforeEach, expect, test, vi } from "vitest";
import { tipOf } from "../src/model/tips";

const store = new Map<string, string>();
beforeEach(() => {
  store.clear();
  vi.stubGlobal("localStorage", { getItem: (key: string) => store.get(key) ?? null, setItem: (key: string, text: string) => store.set(key, text) });
});

const made = (more: object = {}) => ({ isChat: false, usualWay: "steer", commands: null, ...more }) as never;
const says = (at: never) => tipOf(at).map((it) => it.text).join("");

test("each new session has the next tip, and keeps it", () => {
  const first = made();
  expect(tipOf(first)).toEqual([{ text: "Type ", isKey: false }, { text: "/", isKey: true }, { text: " to see every command", isKey: false }]);
  expect(says(made())).toMatch(/^Say what you want/u);
  expect(says(first)).toBe("Type / to see every command");
  const all = new Set(Array.from({ length: 40 }, () => says(made())));
  expect(all.size).toBe(19);
  expect(all).toContain("While Servo works, Return steers it and ⌘Return queues your message");
  for (const it of all) expect(it).not.toMatch(/[{}]/u);
});

test("a tip that is not for this session is passed over", () => {
  const chats = new Set(Array.from({ length: 40 }, () => says(made({ isChat: true, commands: [{ name: "cost" }], usualWay: "queue" }))));
  const all = [...chats].join("\n");
  expect(all).not.toMatch(/⌘1|@|btw|undo/u);
  expect(all).toContain("/cost shows where the money went");
  expect(all).toContain("Return queues your message and ⌘Return steers it");
});
