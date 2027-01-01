import type * as Servo from "servo-protocol";
import { expect, test, vi } from "vitest";
import { Memories } from "../src/model/memories";
import { Reflection, dayOfSeconds, kindOf, longAgo, onDay, quotesOf, sinceOf, suggestionTitle, whyOf } from "../src/model/reflection";

const one = (id: string, more: Partial<Servo.Suggested> = {}): Servo.Suggested => ({ id, cwd: "/api", kind: "instructions", state: "waits", title: `do ${id}`, at: 1, ...more }) as Servo.Suggested;
const detailOf = (suggestion: Servo.Suggested, more: Partial<Servo.SuggestionDetail> = {}) =>
  ({ suggestion, seen: "seen", edits: [], places: { branch: "reflect/a", last: null, open: "main", can_pull: true }, ...more }) as Servo.SuggestionDetail;
const settings: Servo.ReflectionSettings = { auto: true, every_minutes: 30, idle_hours: 3, day_micros: 1e6, model: null };

/** A stand-in for Servo that keeps what it was asked, with what there is to read and to say. */
function asked(answers: Record<string, unknown>) {
  const calls: [string, unknown][] = [];
  const ask = vi.fn(async (method: string, params: unknown) => {
    calls.push([method, params]);
    const said = answers[method];
    if (said instanceof Error) throw said;
    return said ?? {};
  });
  const told: { says: string; undo?: () => void }[] = [];
  const failed: unknown[] = [];
  const manage = { tell: (says: string, act?: { does: () => void }) => told.push({ says, ...(act ? { undo: act.does } : {}) }), fails: (it: unknown) => failed.push(it), hush: () => told.push({ says: "" }) };
  return { answers, calls, told, failed, server: { ask } as never, manage: () => manage as never, of: (method: string) => calls.filter(([it]) => it === method).map(([, params]) => params) };
}
function learned(suggestions: Servo.Suggested[], answers: Record<string, unknown> = {}) {
  const at = asked({ "reflection.read": { suggestions, settings, spent_micros: 0 }, ...answers });
  const settled = vi.fn();
  return { ...at, settled, it: new Reflection(at.server, () => ["/api"], at.manage, settled) };
}

test("an accepted one goes to a new branch, leaves the list at once, and can be undone", async () => {
  const a = one("a");
  const { it, of, told } = learned([a, one("b")], { "reflection.decide": { made: { branch: "reflect/a", can_undo: true } } });
  await it.read();
  expect(it.count).toBe(2);
  const accepting = it.accept(detailOf(a));
  expect(it.waiting.map(({ id }) => id)).toEqual(["b"]);
  await accepting;
  expect(of("reflection.decide")).toEqual([{ cwd: "/api", id: "a", decision: { do: "accept", to: "new_branch" }, seen: "seen" }]);
  expect(of("reflection.pull")).toEqual([]);
  told[0]!.undo!();
  await vi.waitFor(() => expect(told.at(-1)!.says).toBe(""));
  expect(of("reflection.decide")[1]).toEqual({ cwd: "/api", id: "a", decision: { do: "take_back" } });
});

test("a pull request follows only where the owner chose one and there is a branch", async () => {
  const a = one("a");
  const { it, of } = learned([a], { "reflection.decide": { made: { branch: "reflect/a", can_undo: true } } });
  it.flipPulls();
  it.goesTo("open_files");
  await it.accept(detailOf(a));
  expect(of("reflection.pull")).toEqual([]);
  // There is no last branch here, so it is a new one.
  it.goesTo("last_branch");
  await it.accept(detailOf(a));
  expect(of("reflection.decide").at(-1)).toMatchObject({ decision: { to: "new_branch" } });
  expect(of("reflection.pull")).toEqual([{ cwd: "/api", branch: "reflect/a" }]);
});

test("what starts a session or can't be taken back offers no Undo, and a declined one does", async () => {
  const ticket = one("t", { kind: "outside" });
  const { it, answers, told } = learned([ticket]);
  await it.accept(detailOf(ticket, { places: null }));
  answers["reflection.decide"] = { made: { can_undo: false } };
  await it.accept(detailOf(one("a")));
  await it.decline(one("a"));
  expect(told.map(({ says, undo }) => [says, !!undo])).toEqual([["Accepted the suggestion", false], ["Accepted the suggestion", false], ["Declined the suggestion", true]]);
});

test("one that Servo could not accept is back in the list, and read again", async () => {
  const a = one("a");
  const { it, of, failed } = learned([a], { "reflection.decide": new Error("it changed") });
  await it.read();
  await it.accept(detailOf(a));
  expect([it.waiting.length, failed.length, of("reflection.suggestion").length]).toEqual([1, 1, 1]);
});

test("a setting shows what was chosen while Servo writes it, and the true one after a failure", async () => {
  const { it, answers, of, settled } = learned([]);
  await it.read();
  const writing = it.set("day_cost", 3);
  expect(it.settings!.day_micros).toBe(3e6);
  await writing;
  expect([of("config.set"), settled.mock.calls.length]).toEqual([[{ key: "reflection.day_cost", value: 3 }], 1]);
  await it.set("model", null);
  expect(of("config.unset")).toEqual([{ key: "reflection.model" }]);
  answers["config.set"] = new Error("read only");
  await it.set("auto", false);
  expect(it.settings!.auto).toBe(true);
});

test("a suggestion is told in words of the owner", () => {
  expect([one("a", { place: "AGENTS.md" }), one("a", { place: "AGENTS.md", state: "accepted" }), one("a", { kind: "workflow", changes: true }), one("a", { kind: "outside", place: "Linear" }), one("a", { kind: "later" as never })].map(kindOf))
    .toEqual(["New line in AGENTS.md", "Line in AGENTS.md", "Changed workflow", "Correction in Linear", "Suggestion"]);
  expect([suggestionTitle(one("a", { kind: "workflow", title: "tidy-up" })), suggestionTitle(one("a"))]).toEqual(["Tidy Up", "Do a"]);
  expect([whyOf(one("a", { by_hand: true })), whyOf(one("a", { said: "never push" }))]).toEqual(["You did this by hand", "“never push”"]);
  expect(quotesOf(["next", "stop", "next"])).toEqual([{ text: "next", times: 2 }, { text: "stop", times: 1 }]);
});

test("an accepted one says whether it helped", () => {
  const now = new Date(2026, 5, 20, 12).getTime();
  const since = (more: Partial<Servo.Suggested>) => sinceOf(one("a", { state: "accepted", decided_at: now / 1000 - 60, ...more }), now);
  expect(since({ repeated_at: now / 1000 - 5 * 86_400 })).toEqual({ says: "Came up again on Jun 15", isBad: true });
  expect(since({ read_since: 1 })!.says).toBe("Did not come up again in 1 session");
  expect(since({})!.says).toBe("Works from your next session");
  expect(since({ made: { branch: "b", can_undo: true } as never })).toBeNull();
  expect(since({ decided_at: now / 1000 - 3 * 86_400 })).toBeNull();
});

test("a time is said so that nobody has to count", () => {
  const now = new Date(2027, 0, 1, 12);
  const at = (seconds: number) => now.getTime() / 1000 - seconds;
  expect([longAgo(at(5), now), longAgo(at(60), now), longAgo(at(7300), now), longAgo(at(86_400), now)]).toEqual(["just now", "1 minute ago", "2 hours ago", "yesterday"]);
  expect([dayOfSeconds(at(5), now), onDay(at(3600), now)]).toEqual(["Now", "at 11:00 AM"]);
  // The year is said only once the day alone could be taken for another.
  expect([dayOfSeconds(at(3 * 86_400), now), dayOfSeconds(at(340 * 86_400), now)]).toEqual(["Dec 29", "Jan 26, 2026"]);
});

const memory = (name: string, more: Partial<Servo.OwnMemory> = {}) => ({ name, about: `About ${name}`, cwd: "/api", by: "owner", seen: `${name} seen`, ...more }) as Servo.OwnMemory;
function kept(answers: Record<string, unknown> = {}) {
  const at = asked({ "memories.list": { memories: [memory("a"), memory("b", { cwd: null, details: "In UTC" })], waiting: [{ memory: memory("w"), at: 1 }] }, ...answers });
  return { ...at, it: new Memories(at.server, () => ["/api", "/web"], at.manage) };
}

test("memories stand by project, then those for every project, and a search looks in all their words", async () => {
  const { it } = kept();
  await it.read();
  expect(it.shelves.map(({ cwd, all }) => [cwd, all.map(({ name }) => name)])).toEqual([["/api", ["a"]], [null, ["b"]]]);
  it.finds(" utc ");
  expect([it.shelves.map(({ cwd }) => cwd), it.waiting, it.count]).toEqual([[null], [], 1]);
});

test("a decision on a memory names what the owner saw, and can be taken back", async () => {
  const { it, of, told } = kept();
  await it.read();
  const settling = it.settle(it.waiting[0]!, true);
  expect(it.waiting).toEqual([]);
  await settling;
  expect(of("memories.change")).toEqual([{ name: "w", cwd: "/api", to: { do: "approve" }, seen: "w seen" }]);
  told[0]!.undo!();
  await vi.waitFor(() => expect(told.at(-1)!.says).toBe(""));
  expect(of("memories.change")[1]).toEqual({ name: "w", cwd: "/api", to: { do: "ask" } });
});

test("a memory moves between its project and every project", async () => {
  const { it, of } = kept();
  await it.move(memory("a"), null);
  await it.move(memory("b", { cwd: null }), "/web");
  expect(of("memories.change")).toEqual([
    { name: "a", cwd: "/api", to: { do: "move" }, seen: "a seen" }, { name: "b", cwd: "/web", everywhere: true, to: { do: "move" }, seen: "b seen" },
  ]);
});

test("a memory that could not be removed is there again", async () => {
  const { it, failed } = kept({ "memories.change": new Error("it changed") });
  await it.read();
  expect(await it.remove(it.shelves[0]!.all[0]!)).toBe(false);
  expect([it.shelves[0]!.all.length, failed.length]).toEqual([1, 1]);
});
