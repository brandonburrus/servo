import type * as Servo from "servo-protocol";
import { expect, test } from "vitest";
import { type Ask, askOf, hasMore, partsOf } from "../src/model/ask";
import { briefly } from "../src/model/manage";
import { saidOf } from "../src/model/notices";
import { answered, begun, isWritten, previewOf, saidIn } from "../src/model/steps";
import { Transcript } from "../src/model/transcript";

const STORAGE = {
  title: "Storage", question: "Where do the orders go?", choices: ["SQLite", "PostgreSQL"], own_words: true, recommended: 1, details: ["One file", "Needs a server"],
};
const asks = (more: object): Servo.Block => ({
  id: "1.0", order: 4096, kind: "question", state: "live", text: "Two questions", call_id: "c", question_id: "q", question: "Two questions", ...more,
}) as never;
const asked = (more: object): Ask => askOf(asks(more), () => undefined)!;

test("several questions each have their words, choices, and the one that is recommended", () => {
  const ask = asked({ steps: [STORAGE, { title: "Name", question: "What is it called?" }] });
  expect(ask.steps!.map((it) => [it.title, it.text, it.choices.length, it.takesWords, it.recommended, it.first]))
    .toEqual([["Storage", "Where do the orders go?", 2, true, 1, 1], ["Name", "What is it called?", 0, true, null, 0]]);
  // Nothing but its steps can be answered.
  expect([ask.question!.takesWords, ask.question!.choices]).toEqual([false, []]);
});

test("an answer brings the next step, and leaving one out drops what it had", () => {
  let it = begun(asked({ steps: [STORAGE, STORAGE] }).steps!);
  it = answered(it, { answered_choices: { choices: ["SQLite"], context: "For now" } });
  expect([it.at, it.replies.map(saidIn)]).toEqual([1, ["SQLite. For now", null]]);
  it = answered(it, { answered: "Later" });
  expect([it.at, it.replies.map(saidIn)]).toEqual([2, ["SQLite. For now", "Later"]]);
  expect(answered({ ...it, at: 0 }, null).replies.map(saidIn)).toEqual([null, "Later"]);
});

test("a preview that is one block of code is colored in its language, and any other is as it is", () => {
  expect(previewOf("```sql\nselect 1;\n```")).toEqual({ text: "select 1;", language: "sql" });
  expect(previewOf("```\n+---+\n```\n")).toEqual({ text: "+---+", language: null });
  for (const it of ["+---+\n|   |", "```sql\na\n```\nmore\n```\nb\n```", "```sql", "``` a`b\nx\n```"]) expect(previewOf(it)).toEqual({ text: it, language: null });
});

test("what a notice or the sidebar can't show whole is answered in the session", () => {
  const event = { kind: "needs_you", line: "Asks you something", at: "" } as never;
  const row = { title: "Orders", running: {} } as never;
  const acts = (more: object) => saidOf(row, event, asked(more), true).acts.map((it) => it.id);
  const plain = { choices: ["a", "b"], only_choices: true };
  expect(acts(plain)).toEqual(["choice-0", "choice-1"]);
  expect(briefly(asked(plain))).not.toBeNull();
  for (const more of [{ steps: [STORAGE, STORAGE] }, { ...plain, previews: ["+---+", ""] }]) {
    expect(acts(more)).toEqual(["open"]);
    expect(briefly(asked(more))).toBeNull();
  }
});

test("a question that waits is there although it was asked before what is loaded", () => {
  const it = new Transcript(false);
  const reply = { id: "9.0", order: 9 * 4096, kind: "reply", state: "done", text: "", markdown: "Done" } as never;
  it.show([reply], true, [asks({ later: true })]);
  expect(it.waiting.map((one) => one.order)).toEqual([4096]);
  it.put(asks({ later: true, state: "done", outcome: "answered" }));
  expect(it.waiting).toEqual([]);
  it.show([reply], true, [asks({ later: true })]);
  // Its page has it too.
  it.putOlder([asks({ later: true })], false);
  expect(it.waiting).toHaveLength(1);
});

test("a preview in Markdown is drawn, unless all of it is code", () => {
  for (const it of ["| a |\n|---|", "```mermaid\nflowchart LR\n```", "One\n```sql\na\n```"]) expect(isWritten(it)).toBe(true);
  for (const it of ["```sql\na\n```", "```\n+--+\n```"]) expect(isWritten(it)).toBe(false);
});

test("a long question has the sentence at its end that asks for a title", () => {
  expect(partsOf("- a\n- b\n\nWhich `one`?")).toEqual({ asks: "Which `one`?", before: "- a\n- b" });
  for (const it of ["Say how\n\n- this?", "Why?\n\n- a", "x\n| a?"]) expect(partsOf(it)).toEqual({ asks: null, before: it });
});

test("a question is Markdown only when Servo says so", () => {
  const asked = (more: object) =>
    askOf({ kind: "question", id: "1.0", order: 1, state: "live", text: "Which one?", question_id: "q", call_id: "c", question: "- a\n\nWhich **one**?", ...more } as never, () => undefined)!;
  const it = asked({ markdown: true });
  expect([it.title, it.question!.words, it.tells, hasMore(it)]).toEqual(["Which one?", "- a\n\nWhich **one**?", undefined, true]);
  expect(hasMore(asked({ markdown: true, question: "Which **one**?" }))).toBe(false);
  expect([asked({}).question!.words, hasMore(asked({}))]).toEqual([null, true]);
});
