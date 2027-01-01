import type * as Servo from "servo-protocol";
import { expect, test } from "vitest";
import { askOf } from "../src/model/ask";
import { callOf, kindOf } from "../src/model/calls";
import type { Item } from "../src/model/sidebar";

const item = (more: Partial<Item> = {}) => ({ id: "s", name: "Export", mark: "needsYou", line: null, pull: null, ...more }) as Item;
const block = (more: object) => ({ id: "1.0", order: 1, state: "live", text: "", ...more }) as never;
const details = (more: object) => ({ card: null, ask: null, ...more });

test("a command is never approved on the card, which doesn't show it", () => {
  const ask = askOf(block({
    kind: "permission", permission_id: "p", call_id: "c", line: "git push", items: [{ kind: "command", verdict: "ask", suggested: "git *", cause: { type: "mode", mode: "ask" } }],
  }), () => ({ kind: "command", call_id: "c", command: "git push", description: "Push it" }) as never);
  expect(callOf(item(), details({ ask }), "Needs you: permission")).toEqual({ kind: "permission", title: "Push it", does: "open" });
});

test("a question has its choices, or opens its session", () => {
  const ask = (choices: string[]) => askOf(block({ kind: "question", question_id: "q", question: "Which side?", title: "Which side?", choices }), () => undefined);
  expect(callOf(item(), details({ ask: ask(["Left", "Right"]) }), undefined)).toMatchObject({ kind: "question", title: "Which side?", brief: { choices: [{ name: "Left" }, { name: "Right" }] } });
  const open = callOf(item(), details({ ask: ask([]) }), undefined);
  expect([open.brief, open.does]).toEqual([undefined, "open"]);
});

test("a plan has its title", () => {
  const plan = { id: 1, state: "proposed", title: "keep it" } as unknown as Servo.PlanFacts;
  expect(callOf(item(), details({ plan }), "Needs you: a plan to approve")).toEqual({ kind: "plan", title: "Keep it", does: "open" });
});

test("what stopped says why, and what can be done", () => {
  const failed = (more: object) => callOf(item({ mark: "failed" }), details({ blocks: [block({ kind: "failure", text: "anthropic is overloaded", ...more })] }), undefined);
  expect(failed({ hint: "try later", cause: "overloaded" })).toEqual({ kind: "error", title: "Anthropic is overloaded", does: "retry" });
  // Another try can't help before something else is done.
  for (const cause of ["invalid_key", "context_length"]) expect(failed({ cause, provider: "anthropic" }).does).toBe("open");
  expect(callOf(item({ mark: "failed" }), null, undefined)).toMatchObject({ kind: "error", title: "It stopped with an error" });

  const paused = (line: string, text: string, more = {}) => callOf(item({ mark: "paused", line, ...more }), details({ blocks: [block({ kind: "note", text })] }), undefined);
  const merge = ["Needs you: Auto-Merge is paused", "Auto-Merge is paused for #7: it pushed 10 times"] as const;
  expect(paused(...merge, { pull: { number: 7 } })).toEqual({ kind: "warning", title: "Auto-Merge is paused", does: "pull" });
  expect(paused(...merge).does).toBe("open");
  expect(paused("Needs you: the goal needs input", "Goal needs input: which database?")).toEqual({ kind: "question", title: "Which database?", does: "open" });
});

test("what waits has its kind before its log is read", () => {
  const kind = (event: string) => callOf(item(), null, event).kind;
  expect(["permission", "keychain", "a plan to approve", "question"].map((it) => kind(`Needs you: ${it}`))).toEqual(["permission", "permission", "plan", "question"]);
  // A later Servo can wait for something that has no name here. What it asks then says more.
  const asks = (question: object | null) => ({ question }) as never;
  expect([kindOf("Needs you: more", asks(null)), kindOf("Needs you: more", asks({})), kindOf("Needs you: a plan to approve", asks({}))]).toEqual(["permission", "question", "plan"]);
});
