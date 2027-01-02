import type * as Servo from "servo-protocol";
import { expect, test, vi } from "vitest";
import { askOf, answerWith } from "../src/model/ask";
import { flowOf, groupsOf } from "../src/model/agents";
import { Automations, DRAFT, type Draft, askedOf, costOf, startOf } from "../src/model/automations";
import { SIZES, briefOf, commandsOf, drawn, linesOf, planOf, runOf } from "../src/model/flow-drawing";
import { FlowRun, firstOf, stateOf, topsOf } from "../src/model/flow-run";
import { Flows, flowTitle } from "../src/model/flows";
import { Problem } from "../src/model/server";
import { coming, dayLine, whenFully, withHours } from "../src/model/words";

const own = (name: string, more: Partial<Servo.OwnAutomation> = {}): Servo.OwnAutomation =>
  ({ name, about: `do ${name}`, state: "on", is_approved: true, today: { cost_micros: 0, runs: 0, tokens: 0 }, ...more });
function made(all: Servo.OwnAutomation[], answers: Record<string, unknown> = {}) {
  const calls: [string, unknown][] = [];
  const ask = vi.fn(async (method: string, params: unknown) => {
    calls.push([method, params]);
    const said = answers[method];
    if (said instanceof Error) throw said;
    return said ?? (method === "automations.list" ? { automations: all, day_cost_micros: 25e6, today: { cost_micros: 0, runs: 0, tokens: 0 } } : {});
  });
  const told: string[] = [];
  return { calls, told, it: new Automations({ ask } as never, (text) => told.push(text)), asked: (method: string) => calls.filter(([it]) => it === method).map(([, params]) => params) };
}

test("what needs the owner comes first, and one is in one group only", async () => {
  const { it } = made([own("a"), own("b", { state: "off" }), own("c", { needs_you: true }), own("d", { state: "changed", needs_you: true })]);
  await it.read();
  expect(it.groups.map((group) => [group.name, group.all.map((one) => one.name)])).toEqual([["Needs you", ["c", "d"]], ["On", ["a"]], ["Off", ["b"]]]);
  expect(it.needing).toBe(2);
});

test("one that the owner did not approve is never turned on without a look at it", async () => {
  const { it, asked, told } = made([own("a", { state: "off" }), own("b", { state: "changed", is_approved: false })], {
    "automations.look": { digest: "seen", page: { about: "", path: [], sections: [] } }, "automations.turn_on": { says: "it runs tomorrow" },
  });
  await it.read();
  await it.set("a", true);
  expect(asked("automations.turn_on")).toEqual([{ name: "a" }]);
  await it.set("b", true);
  expect(asked("automations.turn_on")).toHaveLength(1);
  await vi.waitFor(() => expect(it.asking).toMatchObject({ is: "look", name: "b", offer: { digest: "seen" } }));
  await it.turnOn("b");
  expect(asked("automations.turn_on")[1]).toEqual({ name: "b", digest: "seen" });
  expect([it.asking, told]).toEqual([null, ["It runs tomorrow"]]);
});

test("one that Servo turned off is looked at before it is on again", async () => {
  const { it, asked } = made([own("a", { state: "off", why: "its agent changed" })], { "automations.look": { digest: "seen", page: { about: "", path: [], sections: [] } } });
  await it.read();
  await it.set("a", true);
  expect([it.asking?.is, asked("automations.turn_on")]).toEqual(["look", []]);
});

test("what this version can't show is not turned on", async () => {
  const sections = [{ title: "New", lines: [{ type: "row", row: [] }] }];
  const { it, asked } = made([own("a", { state: "changed", is_approved: false })], { "automations.look": { digest: "seen", page: { about: "", path: [], sections } } });
  await it.read();
  it.looksAt("a");
  await vi.waitFor(() => expect(it.asking).toMatchObject({ offer: { digest: "seen" } }));
  await it.turnOn("a");
  expect(asked("automations.turn_on")).toEqual([]);
});

test("an answer about one never changes what is asked about another", async () => {
  const { it } = made([own("a"), own("b")], { "automations.run": { is: "full", why: "it used all" } });
  await it.read();
  const run = it.run("a");
  it.asksToRemove("b");
  await run;
  expect(it.asking).toMatchObject({ is: "remove", name: "b" });
  expect(it.refusal("a")?.message).toBe("It used all");
});

test("why a run was not repaired stays while the run is read again", async () => {
  const ask = vi.fn(async (method: string) => {
    if (method === "workflow.repair") throw new Problem("it has ended");
    return { run: run([]) };
  });
  const flow = new FlowRun({ ask } as never, () => undefined);
  await flow.read();
  await flow.repair("Test", false);
  await flow.read();
  expect(flow.refusal?.message).toBe("It has ended");
});

test("a switch goes back when Servo refuses, and says why", async () => {
  const { it } = made([own("a", { state: "off" })], { "automations.turn_on": new Problem("no service") });
  await it.read();
  const done = it.set("a", true);
  expect(it.find("a")!.state).toBe("on");
  await done;
  expect([it.find("a")!.state, it.refusal("a")!.message]).toEqual(["off", "No service"]);
});

test("a run past the limit of a day is asked about", async () => {
  const { it, asked } = made([own("a")], { "automations.run": { is: "full", why: "it used all" } });
  await it.read();
  await it.run("a");
  expect(it.asking).toMatchObject({ is: "full", why: "it used all" });
  await it.run("a", true);
  expect(asked("automations.run")).toEqual([{ name: "a" }, { name: "a", past_limits: true }]);
});

test("which automation started a session is read once", async () => {
  const { it, asked } = made([], { "automations.of": { run: { name: "a" } } });
  it.origin("s");
  it.origin("s");
  await vi.waitFor(() => expect(it.known("s")?.run?.name).toBe("a"));
  expect(asked("automations.of")).toHaveLength(1);
});

const permission = (cause: object, more: object = {}) => askOf({
  id: "1.0", order: 1, state: "live", text: "", kind: "permission", permission_id: "p", line: "workflow start convert",
  items: [{ kind: "command", verdict: "ask", suggested: "workflow start convert", cause: { type: "start", question: "Start it?", about: ["One\u202e"], ...cause }, ...more }],
} as unknown as Servo.Block, () => undefined)!;

test("a workflow asks to start with what it does, and Always keeps its name", () => {
  const workflow = { workflow: "convert-files", description: "change many files", diagram: "", steps: ["Find"], limits: "Stops at $10" };
  const ask = permission({ workflow });
  expect([ask.title, ask.reasons, ask.command, ask.flow?.limits]).toEqual(["Start the workflow Convert Files?", ["Change many files"], undefined, "Stops at $10"]);
  expect(ask.choices.map((it) => it.name)).toEqual(["Cancel", "Always allow Convert Files", "Start"]);
  expect(answerWith(ask, ask.choices[1]!, [])).toEqual({ permission_id: "p", answer: { always: [{ access: null, kind: "command", pattern: "workflow start convert" }] } });
  // One that is new here is only allowed once.
  expect(permission({ workflow }, { suggested: null }).choices.map((it) => it.name)).toEqual(["Cancel", "Start"]);
});

test("other work that would start says what it is, with nothing hidden", () => {
  const ask = permission({});
  expect([ask.title, ask.page, ask.reasons]).toEqual(["Start it?", "One\\u{202e}", []]);
});

test("the lines of a start are drawn as the steps that they name", () => {
  const parts = linesOf(["Find", "Convert: for each file in Find.files", "  Rewrite", "  Test: runs cargo test, now", "Look: in parallel", "  Speed", "  Races", "Loop: up to 5 times", "  Fix", "Approve: asks you", "More: the workflow other"]);
  const said = parts.map((it) => ("box" in it ? `${it.box.name} ${it.box.kind}` : `${it.name} ${it.note}${it.repeats ? " again" : ""}: ${it.rows.map((row) => row.map((box) => `${box.name} ${box.kind}`).join(" > ")).join(" | ")}`));
  expect(said).toEqual(["Find agent", "Convert each file: Rewrite agent > Test command", "Look at the same time: Speed agent | Races agent", "Loop up to 5 times again: Fix agent", "Approve ask", "More workflow"]);
  const { width, height, boxes } = drawn(parts, SIZES.card);
  expect(boxes).toHaveLength(8);
  for (const { at } of boxes) expect(at.left >= 0 && at.top >= 0 && at.left + at.width <= width && at.top + at.height <= height).toBe(true);
});

test("a start says each command that it runs", () => {
  expect(commandsOf(["Find", "  Test: for each file in Find.files, runs cargo test, now, under a condition", "Loop: gh pr list starts up to 5 steps", "Look: in parallel"])).toEqual([
    { name: "Test", text: "cargo test, now" }, { name: "Loop", text: "gh pr list" },
  ]);
});

const step = (depth: number, name: string, state: Servo.WorkflowStepState, more: Partial<Servo.RunStep> = {}): Servo.RunStep => ({ depth, name, state, kind: "agent", id: `${name}#${more.input ?? ""}`, ...more });
const run = (steps: Servo.RunStep[], more: Partial<Servo.WorkflowRun> = {}): Servo.WorkflowRun => ({ workflow: "convert", number: 1, state: "running", plan: [
  { depth: 0, name: "Convert", kind: "group", each: "file" }, { depth: 1, name: "Rewrite", kind: "agent" }, { depth: 1, name: "Test", kind: "command" }, { depth: 0, name: "Merge", kind: "agent" },
], steps, tokens: 0, limits: {}, started_at_ms: 0, lasted_ms: 0, ...more });

test("a run is drawn with a row for each entry, and what failed is what the owner sees first", () => {
  const it = run([
    step(0, "Convert", "running", { kind: "group", id: null, entries: { all: 2, ended: 1 } }),
    step(1, "Convert", "finished", { kind: "group", input: "a.js" }), step(2, "Rewrite", "finished", { input: "a.js" }), step(2, "Test", "finished", { input: "a.js", kind: "command" }),
    step(1, "Convert", "running", { kind: "group", input: "b.js" }), step(2, "Rewrite", "finished", { input: "b.js" }), step(2, "Test", "failed", { input: "b.js", kind: "command", needs_repair: true }),
    step(0, "Merge", "waiting", { id: null }),
  ]);
  const [convert, merge] = runOf(it);
  expect(convert).toMatchObject({ name: "Convert", note: "each file, 1 of 2 done", sign: "bad", rows: [[{ note: "a.js", sign: "ok" }, { sign: "ok" }], [{ note: "b.js" }, { sign: "bad" }]] });
  expect(merge).toMatchObject({ box: { name: "Merge", note: "Waits", sign: "wait" } });
  expect([stateOf(it), firstOf(it.steps)?.id, topsOf(it.steps).map((top) => top.sign)]).toEqual(["1 step failed", "Test#b.js", ["bad", "wait"]]);
  // What has not begun is drawn from the plan.
  expect(runOf(run([step(0, "Convert", "waiting", { id: null }), step(0, "Merge", "waiting", { id: null })]))[0]).toMatchObject({ rows: planOf(it.plan).flatMap((part) => ("rows" in part ? part.rows : [])) });
  expect(stateOf(run([step(0, "Approve", "running", { kind: "ask" })], { state: "blocked" }))).toBe("Waits for you");
});

test("one of the owner's does not start where a project has its own of that name", async () => {
  const [mine, theirs] = [{ name: "convert" }, { name: "convert", cwd: "/api" }] as Servo.OwnWorkflow[];
  const flows = new Flows({ ask: async () => ({ workflows: [mine, theirs] }) } as never, () => ["/api", "/web"]);
  await flows.read();
  expect([flows.isTaken(mine!, "/api"), flows.isTaken(mine!, "/web"), flows.isTaken(theirs!, "/api")]).toEqual([true, false, false]);
});

test("names and times are as the app says them", () => {
  expect(flowTitle("review-change")).toBe("Review Change");
  expect(withHours("every weekday at 09:00; every day at 16:30")).toBe("every weekday at 9:00 AM; every day at 4:30 PM");
  const now = new Date(2026, 0, 5, 8);
  expect([5, 6, 7, 15].map((day) => coming(new Date(2026, 0, day, 9).toISOString(), now))).toEqual(["today at 9:00 AM", "tomorrow at 9:00 AM", "Wednesday at 9:00 AM", "Jan 15 at 9:00 AM"]);
  expect([5, 4, 1, -20, -400].map((day) => dayLine(new Date(2026, 0, day, 23).toISOString(), now))).toEqual(["Today", "Yesterday", "Thursday", "Dec 11", "Nov 26, 2024"]);
  expect(whenFully(new Date(2026, 0, 4, 21, 5).toISOString(), now)).toBe("Sunday, January 4 at 9:05 PM");
});

test("in a narrow place the steps for each entry are drawn once", () => {
  const entry = (name: string, rewrite: Servo.WorkflowStepState, test: Servo.WorkflowStepState) => [
    step(1, "Convert", "running", { kind: "group", input: name }), step(2, "Rewrite", rewrite, { input: name }), step(2, "Test", test, { input: name, kind: "command" }),
  ];
  const at = (ended: number, ...entries: Servo.RunStep[][]) => briefOf(run([step(0, "Convert", "running", { kind: "group", id: null, entries: { all: 2, ended } }), ...entries.flat(), step(0, "Merge", "waiting", { id: null })]))[0];
  expect(at(1, entry("a", "finished", "finished"), entry("b", "finished", "running"))).toMatchObject({ name: "Convert", note: "1 of 2", rows: [[{ name: "Rewrite", sign: "ok", id: "Rewrite#b" }, { name: "Test", sign: "live", id: "Test#b", also: ["Test#a", "Test#b"] }]] });
  expect(at(2, entry("a", "finished", "finished"), entry("b", "finished", "finished"))).toMatchObject({ rows: [[{ sign: "ok" }, { sign: "ok" }]] });
});

test("a form says what starts a new automation", () => {
  const now = new Date(2026, 0, 5, 10);
  const of = (more: Partial<Draft>) => startOf({ ...DRAFT, ...more }, now);
  expect([of({}), of({ repeats: "hour" }), of({ repeats: "monday", time: "07:30" }), of({ repeats: "once" }), of({ repeats: "once", time: "18:05" }), of({ time: "" })]).toEqual([
    { is: "cron", line: "0 9 * * 1-5" }, { is: "every", every: "1h" }, { is: "cron", line: "30 7 * * 1" }, { is: "once", at: "2026-01-06T09:00" }, { is: "once", at: "2026-01-05T18:05" }, null,
  ]);
  expect([of({ by: "github" }), of({ by: "github", event: "review_requested" }), of({ by: "github", event: "labeled" }), of({ by: "github", event: "labeled", label: " bug ", isMine: false })]).toEqual([
    { is: "github", event: "ci_failed", mine: true }, { is: "github", event: "review_requested" }, null, { is: "github", event: "labeled", label: "bug" },
  ]);
  expect([of({ by: "git", branch: " " }), of({ by: "files", files: "docs/**, *.md" })]).toEqual([null, { is: "files", paths: ["docs/**", "*.md"] }]);
  expect(["$2", "0.50", "1,5", "0", "two", "$1.234"].map(costOf)).toEqual([2_000_000, 500_000, 1_500_000, null, null, null]);
  expect([askedOf({ ...DRAFT, root: "/api" }), askedOf({ ...DRAFT, task: " Look ", root: "/api", hasWorktree: true })]).toEqual([null, { task: "Look", cwd: "/api", start: { is: "cron", line: "0 9 * * 1-5" }, cost_micros: 2_000_000, worktree: true }]);
});

test("a new automation is saved once, and one that could not be turned on says why", async () => {
  const asked: unknown[] = [];
  const told: string[] = [];
  const own = new Automations({ ask: async (method: string, params: unknown) => {
    if (method !== "automations.create") return { automations: [], today: {}, day_cost_micros: 0 };
    asked.push(params);
    return { name: "look", trouble: "no service" };
  } } as never, (text) => told.push(text));
  own.fills({});
  const it = askedOf({ ...DRAFT, task: "Look", root: "/api" })!;
  expect(await Promise.all([own.create(it, true), own.create(it, true)])).toEqual(["look", null]);
  expect([asked.length, own.form, own.refusal("look")?.message, told]).toEqual([1, null, "No service", []]);
});

test("agents stand under the workflow that they work for, what works first", () => {
  const agent = (id: string, state: Servo.AgentState, number?: number) => ({ id, state, label: id, ...(number ? { workflow: { name: "convert", number } } : {}) }) as Servo.AgentInfo;
  const all = [agent("1", "finished", 1), agent("2", "running", 2), agent("2.1", "finished"), agent("3", "finished", 2), agent("4", "running"), agent("5", "running", 2)];
  const { flows, others } = groupsOf(all);
  expect(flows.map((it) => [it.of.number, it.all.map((one) => one.id)])).toEqual([[2, ["5", "2", "2.1", "3"]], [1, ["1"]]]);
  expect([others.map((it) => it.id), flowOf(all[2]!, all)?.number, flowOf(all[4]!, all)]).toEqual([["4"], 2, null]);
});
