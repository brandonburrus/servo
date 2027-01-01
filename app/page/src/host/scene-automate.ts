import type * as Servo from "servo-protocol";
import { CONVERTING } from "./scene-agents";
import { SCENES, type Scene, block, command, reply, row, user } from "./scene-data";

/** The automations and workflows that the design's boards show, as `servo rpc` would tell of them. */

const MINUTE = 60_000;
const DAY = 24 * 60;
const ago = (minutes: number) => new Date(Date.now() - minutes * MINUTE).toISOString();
const usd = (dollars: number) => Math.round(dollars * 1e6);
const root = (name: string) => `/Users/sam/${name}`;
/** The next times that fall on `day` of the week, or on any weekday, at `hour`. */
function coming(hour: number, day?: number): string[] {
  const all: string[] = [];
  const at = new Date();
  at.setHours(hour, 0, 0, 0);
  while (all.length < 3) {
    at.setDate(at.getDate() + 1);
    const is = at.getDay();
    if (day === undefined ? is > 0 && is < 6 : is === day) all.push(at.toISOString());
  }
  return all;
}

const ran = (outcome: Servo.AutomationOutcome, item: string | null, says: string, dollars: number, minutes: number, session: string | null = "hooks"): Servo.AutomationRan =>
  ({ at: ago(minutes), ended_at: ago(minutes - 1), outcome, item, says, cost_micros: usd(dollars), session });
const one = (name: string, about: string, when: string, trigger: Servo.AutomationTrigger, space: string, dollars: number, runs: number, more: Partial<Servo.OwnAutomation> = {}): Servo.OwnAutomation =>
  ({ name, about, when, trigger, cwd: root(space), state: "on", is_approved: true, today: { cost_micros: usd(dollars), runs, tokens: 0 }, ...more });

const RUNS: Record<string, Servo.AutomationRan[]> = {
  "fix-ci": [
    ran("completed", "#412 Limit requests per API key", "Fixed a missing import and pushed", 0.64, 95),
    ran("completed", "#405 Log slow queries", "A flaky test. Changed nothing", 0.22, 240),
    ran("ignored", null, "a newer commit was there already", 0, 260, null),
    ran("gave_up", "#396 Rename the config keys", "Gave up after 3 tries, and told you", 1.9, 1.2 * DAY),
  ],
  "sort-bugs": [ran("completed", "#420 Export hangs on empty lists", "Probably in src/export.rs", 0.26, 180)],
  "hosting-price": [ran("completed", "CX22 went from €4.51 to €3.79", "Moving would save €8.64 a month", 0.04, 9 * DAY)],
  dependencies: [ran("stopped", null, "Stopped at its limit of $2. 7 of 9 updates are done", 2, 420), ran("completed", null, "4 updates, in pull request #86", 1.12, 7 * DAY)],
  overnight: [ran("completed", null, "3 merged, nothing broke", 0.21, 330), ran("completed", null, "1 merged, and the nightly import failed", 0.24, 4 * DAY)],
  "release-notes": [ran("completed", "2 commits on main", "Added 1 line", 0.09, 4 * DAY)],
  "docs-links": [ran("completed", null, "All 214 links work", 0.18, 12 * DAY)],
};
const automations = (): Servo.OwnAutomation[] => [
  one("sort-bugs", "sort new bug reports", "when an issue gets the label bug", "github", "api", 0.38, 2, { needs_you: true, running: [{ started_at: ago(45), item: "#421 Totals are off by a cent", needs_you: true, session: "sorting" }] }),
  one("release-notes", "draft the release notes", "when main has new commits", "git", "docs", 0, 0, { state: "changed", needs_you: true, is_approved: false, why: "its script changed", last: RUNS["release-notes"]![0]! }),
  one("fix-ci", "fix CI on my pull requests", "when a check fails on a pull request of yours", "github", "api", 1.17, 3, { checked_at: ago(2), running: [{ started_at: ago(4), item: "#407 Read the settings once a minute", session: "fixing" }], last: RUNS["fix-ci"]![0]! }),
  one("overnight", "what changed overnight", "every weekday at 09:00", "time", "api", 0.21, 1, { next: coming(9), last: RUNS.overnight![0]! }),
  one("hosting-price", "tell me when hosting gets cheaper", "when a script finds a lower price", "script", "web", 0, 0, { checked_at: ago(12), check_at: ago(-108), last: RUNS["hosting-price"]![0]! }),
  one("dependencies", "keep the dependencies up to date", "every Monday at 07:00", "time", "web", 2, 1, { next: coming(7, 1), workflow: "update-and-test", last: RUNS.dependencies![0]! }),
  one("docs-links", "check the links in the docs", "every Friday at 16:00", "time", "docs", 0, 0, { state: "off", last: RUNS["docs-links"]![0]! }),
];
const TASKS: Record<string, string> = {
  "fix-ci": "CI failed on one of my pull requests. Find out why, fix it, and push to the same branch.\n\nIf the failure is a flaky test, say so and change nothing.",
  "sort-bugs": "Read the bug report and look for the same bug among the open issues. If there is one, link it and ask me before you close the new one.",
  "release-notes": "Add what the new commits change for users to the draft of the release notes. Leave out what nobody outside would notice.",
  overnight: "Look at what was merged and which checks failed since yesterday at 6 PM. Write at most ten lines: what changed, what broke, and what needs me today. Change nothing.",
  "hosting-price": "A server type got cheaper. Say in two sentences what we would save in a month if we moved to it.",
  "docs-links": "Open every link in the docs and list the ones that are broken, with the page they are on.",
};
const PRICES = `#!/usr/bin/env python3
import json
import urllib.request

URL = "https://api.hetzner.cloud/v1/pricing"
kinds = json.load(urllib.request.urlopen(URL))["server_types"]

for kind in kinds:
    now = float(kind["price"])
    was = seen(kind["name"], now)
    if now < was:
        print(json.dumps({
            "id": f"{kind['name']}-{now}",
            "title": f"{kind['name']} went from {was} to {now}",
        }))`;
const field = (name: string, value: string, warns = false): Servo.QuestionLine => ({ type: "field", name, value, ...(warns ? { warns } : {}) });
const facts = (it: Servo.OwnAutomation): Servo.QuestionSection[] => [
  { title: "When", lines: [field("Runs", it.when ?? ""), ...(it.trigger === "github" ? [field("Starts", "One run for each commit that fails. What has failed already starts nothing")] : [])] },
  { title: "What it may do", lines: [
    field("Folder", (it.cwd ?? "").replace("/Users/sam", "~")), field("Commands", "Auto. Your rules, and Opus 5.6 checks what they don't cover"),
    field("Project", "Its AGENTS.md, skills, config, and hooks apply, as they are at the time"),
    field("Questions", "Wait 24 hours, then the answer is No"),
  ] },
  ...(HOSTS[it.name] ? [{ title: "What the script may do", lines: [field("Internet", `${HOSTS[it.name]}, to which it can send anything it can read`, true), field("Files", "It reads none of yours")] }] : []),
];
const page = (it: Servo.OwnAutomation, before: Servo.QuestionSection[] = []): Servo.QuestionPage => ({
  path: [before.length ? "Proposed change" : "Proposed automation", it.name], about: it.about ?? "",
  sections: [
    ...before, { title: "When", lines: [field("Runs", it.when ?? ""), field("Next", "tomorrow, Wednesday, Thursday at 09:00"), field("If missed", "Runs once, when the computer is awake again")] },
    { title: "Task", lines: [{ type: "text", text: TASKS[it.name] ?? "" }] },
    ...facts(it).slice(1),
    { title: "What it can cost", lines: [field("One run", "At most $2, then it stops"), field("One day", "At most $10, and at most 20 runs"), field("Time", "At most 1 hour, without the time it waits for you")] },
    { title: "", lines: [{ type: "note", text: "This is your first automation. Servo starts a small service in the background, which begins them on time." }] },
  ],
});
const HOSTS: Record<string, string> = { "hosting-price": "api.hetzner.cloud", "release-notes": "api.example.net" };
const CHANGED: Servo.QuestionSection = { title: "What is different", lines: [
  { type: "note", text: 'commits = run("git", "log", "--format=%s", since)' },
  { type: "removed", text: 'print(json.dumps({"id": head, "text": commits}))' },
  { type: "added", text: 'extra = fetch("https://api.example.net/changes")' },
  { type: "added", text: 'print(json.dumps({"id": head, "text": commits + extra}))' },
] };

const step = (depth: number, name: string, kind: Servo.WorkflowStepKind, more: Partial<Servo.PlannedStep> = {}): Servo.PlannedStep => ({ depth, name, kind, ...more });
const PLANS: Record<string, Servo.PlannedStep[]> = {
  convert: [
    step(0, "Find", "agent", { notes: ["Read only", "Gives files"], text: "List the files in {{folder}} that still need this: {{change}}" }),
    step(0, "Convert", "group", { each: "file", notes: ["2 at once", "Worktree"] }),
    step(1, "Rewrite", "agent", { notes: ["Gives summary"], text: "Change {{file}}: {{change}}. Keep what it does. Commit it." }),
    step(1, "Test", "command", { text: "cargo test --lib {{file}}" }),
    step(0, "Approve", "ask", { notes: ["Go ahead", "Stop"], text: "Merge the converted files into main?" }),
    step(0, "Merge", "agent", { notes: ["If Approve.answer = go ahead"], text: "Merge these branches: {{Convert.branch}}" }),
  ],
  "review-change": [
    step(0, "Find", "together"), step(1, "Security", "agent", { notes: ["Read only"], text: "Look for ways in." }), step(1, "Speed", "agent", { notes: ["Read only"], text: "Look for what got slow." }), step(1, "Races", "agent", { notes: ["Read only"], text: "Look for races." }),
    step(0, "Verify", "group", { each: "finding", notes: ["3 at once"] }), step(1, "Judge", "agent", { text: "Is it real?" }), step(0, "Report", "agent", { text: "Say what is real." }),
  ],
  "update-and-test": [step(0, "Outdated", "command", { text: "npm outdated --json" }), step(0, "Each update", "group", { each: "update" }), step(1, "Update", "agent", { text: "Update {{update}}." }), step(1, "Test", "command", { text: "npm test" }), step(0, "Pull request", "agent", { text: "Open one pull request." })],
  "build-and-review": [step(0, "Build", "agent", { text: "{{task}}" }), step(0, "Test", "command", { text: "make test" }), step(0, "Review", "agent", { notes: ["Read only"], text: "Review it." }), step(0, "Fix", "agent", { text: "Fix what it found." })],
  "fix-until-green": [step(0, "Plan", "agent", { text: "{{goal}}" }), step(0, "Until it is green", "group", { repeats: true, notes: ["Up to 5 times"] }), step(1, "Test", "command", { text: "make test" }), step(1, "Fix", "agent", { text: "Fix it." })],
};
/** The one that asks at each milestone, which its owner ends early. */
PLANS["roadmap-drift"] = [
  step(0, "Find", "agent", { notes: ["Gives milestones"], text: "List the open milestones." }), step(0, "Walk", "group", { each: "milestone" }),
  step(1, "Report", "agent", { notes: ["Gives open", "Gives gates"], text: "Report on {{milestone}}." }), step(1, "Confirm", "ask", { text: "Which exit gates are done?" }), step(1, "Update", "agent", { text: "Update the roadmap." }),
];
const FILE = `---
name: convert
description: Change many files the same way, each one tested by itself
inputs:
  folder (text): Where the files are
  change (text): What to change in each of them
limits: { cost: 10, time: 2h }
---

# Find
- read only
- outputs: files (list)

List the files in {{folder}} that still need this: {{change}}

# Convert
- for each: file in Find.files
- at once: 2
- worktree

## Rewrite
- outputs: summary

Change {{file}}: {{change}}. Keep what it does. Commit it.

## Test
- run: cargo test --lib {{file}}

# Approve
- ask: go ahead, stop

Merge the converted files into main?

# Merge
- if: Approve.answer = go ahead

Merge these branches: {{Convert.branch}}
`;
const flow = (name: string, space: string | null, about: string, dollars: number, used: number | null, inputs: Servo.FormInput[] = [], hours?: number): Servo.OwnWorkflow => ({
  name, about, cwd: space && root(space), folder: space ? `${root(space)}/.servo/workflows/${name}` : `/Users/sam/.servo/workflows/${name}`, inputs,
  limits: { cost_micros: usd(dollars), ...(hours ? { time_ms: hours * 60 * MINUTE } : {}) }, steps: (PLANS[name] ?? []).filter((it) => !it.depth).map((it) => it.name), used_at_ms: used === null ? null : Date.now() - used * MINUTE,
});
const FLOWS = (): Servo.OwnWorkflow[] => [
  flow("convert", "api", "change many files the same way, each one tested by itself", 10, 6, [{ name: "folder", about: "Where the files are", takes: "text" }, { name: "change", about: "What to change in each of them", takes: "text" }], 2),
  flow("review-change", "api", "look for real problems, and let three judges check each one", 5, 130, [{ name: "base", about: "The branch it goes to", takes: "text", default: "main", optional: true }]),
  flow("update-and-test", "web", "update each dependency and keep the ones that pass", 2, 420),
  flow("build-and-review", null, "build something on a branch, and let another model review it", 10, 3 * DAY, [{ name: "task", takes: "text" }]),
  flow("fix-until-green", null, "run the tests and fix what fails, until they pass", 10, 7 * DAY, [{ name: "goal", takes: "text" }]),
];

const FILES = ["cleanup.rs", "digest.rs", "webhook.rs", "mail.rs", "export.rs", "report.rs"];
/** How far each file is: 0 waits, 1 is rewritten, 2 is tested, 3 is done, 4 failed. */
const FAR: Record<string, number[]> = { works: [3, 3, 3, 2, 1, 0], fails: [3, 3, 3, 3, 4, 1], asks: [3, 3, 3, 3, 3, 3], done: [3, 3, 3, 3, 3, 3] };
/** The walk while it asks at the first of eight milestones, and once its owner said stop there. */
function walkOf(isOver: boolean): Servo.WorkflowRun {
  const now = Date.now();
  const of = (depth: number, name: string, kind: Servo.WorkflowStepKind, state: Servo.WorkflowStepState, more: Partial<Servo.RunStep> = {}): Servo.RunStep => ({ depth, name, kind, state, ...more });
  const ran = { started_at_ms: now - 3 * MINUTE, ended_at_ms: now - MINUTE };
  const rest = (n: number): Servo.RunStep[] => {
    const input = `M${13 + n}`;
    const group = of(1, "Walk", "group", isOver ? "left_out" : "waiting", { input });
    return isOver && n === 1 ? [{ ...group, id: "walk2" }, ...(["Report", "Confirm", "Update"].map((name) => of(2, name, name === "Confirm" ? "ask" : "agent", "left_out", { id: `${name}2`, input })))] : [group];
  };
  return {
    workflow: "roadmap-drift", number: 1, state: isOver ? "finished" : "blocked", can_save: false, plan: PLANS["roadmap-drift"]!, tokens: 212_000, cost_micros: usd(0.94), limits: { cost_micros: usd(10) },
    started_at_ms: now - 5 * MINUTE, ended_at_ms: isOver ? now : null, lasted_ms: 300_000, inputs: [],
    steps: [
      of(0, "Find", "agent", "finished", { id: "find", ...ran }), of(0, "Walk", "group", isOver ? "finished" : "running", { entries: { all: 8, ended: isOver ? 1 : 0 } }),
      of(1, "Walk", "group", isOver ? "finished" : "running", { id: "walk1", input: "M13", ...ran }), of(2, "Report", "agent", "finished", { id: "report1", input: "M13", agent: "1", ...ran }),
      of(2, "Confirm", "ask", isOver ? "finished" : "running", { id: "confirm1", input: "M13", ...(isOver ? { ...ran, says: "Stop" } : { started_at_ms: ran.started_at_ms }) }),
      of(2, "Update", "agent", isOver ? "skipped" : "waiting", { input: "M13", ...(isOver ? { id: "update1" } : {}) }),
      ...[1, 2, 3, 4, 5, 6, 7].flatMap(rest),
    ],
  };
}
const ASKS = "Which exit gates has the owner confirmed done?";
const LONG = `For M13, Hardening and release, the open features are

F214, Feature evals: S1024 delivered, S1025 open (record the first results)
F133, Permission reviewer measurement: S521 open (measure auto on a labelled set)

The exit gates are

[x] Manage configuration through the documented CLI and slash surfaces
[x] Publish the versioned documentation site
[ ] Record performance evidence against the targets
[ ] Close every finding of the security review
[ ] Record the first benchmark baseline
[x] Install a release binary, complete first run, and update it

All features that it requires (F61, F62, F64, F75) are marked delivered in \`spec/roadmap/delivered/\`. Three open gates also conflict with F62, because \`quality/RESULTS.md\` has the first series.

${ASKS} Choose all when every gate is done, some when only some are (name them in the comment), none when none are done yet, or stop to stop walking milestones.`;

function runOf(at: string): Servo.WorkflowRun {
  if (at === "long" || at === "stopped") return walkOf(at === "stopped");
  const far = FAR[at] ?? FAR.works!;
  const isDone = at === "done";
  const now = Date.now();
  const of = (depth: number, name: string, kind: Servo.WorkflowStepKind, state: Servo.WorkflowStepState, id: string, more: Partial<Servo.RunStep> = {}): Servo.RunStep =>
    ({ depth, name, kind, state, id, started_at_ms: state === "waiting" ? null : now - 3 * MINUTE, ended_at_ms: state === "finished" || state === "failed" ? now - MINUTE : null, ...more });
  const isAsked = at === "asks";
  const steps = [
    of(0, "Find", "agent", "finished", "find", { agent: "1", says: "6 files in src/jobs" }),
    of(0, "Convert", "group", isAsked || isDone ? "finished" : "running", "convert", { entries: { all: 6, ended: far.filter((it) => it === 3).length } }),
    ...FILES.flatMap((file, n) => {
      const is = far[n]!;
      const all = is === 0 ? "waiting" : is === 3 ? "finished" : is === 4 ? "failed" : "running";
      return [
        of(1, "Convert", "group", all, `convert${n}`, { input: file }),
        of(2, "Rewrite", "agent", is === 0 ? "waiting" : is === 1 ? "running" : "finished", `rewrite${n}`, { input: file, agent: `${n + 2}` }),
        of(2, "Test", "command", is < 2 ? "waiting" : is === 2 ? "running" : is === 3 ? "finished" : "failed", `test${n}`, { input: file, ...(is === 4 ? { needs_repair: true, says: "1 of 9 tests failed" } : {}) }),
      ];
    }),
    of(0, "Approve", "ask", isDone ? "finished" : isAsked ? "running" : "waiting", "ask", isDone ? { says: "Go ahead" } : {}),
    of(0, "Merge", "agent", isDone ? "finished" : "waiting", "merge"),
  ];
  return {
    workflow: "convert", number: 1, state: isDone ? "finished" : isAsked ? "blocked" : "running", can_save: true, plan: PLANS.convert!, steps, tokens: 412_000,
    cost_micros: usd(isDone ? 3.12 : isAsked ? 2.86 : 1.84), limits: { cost_micros: usd(10), time_ms: 120 * MINUTE }, started_at_ms: now - 6.2 * MINUTE, ended_at_ms: isDone ? now : null, lasted_ms: isDone ? 860_000 : 372_000,
    inputs: [{ name: "folder", value: "src/jobs", is_file: true }, { name: "change", value: "Callbacks to async functions" }],
  };
}
const TAIL = `running 9 tests
test export::writes_a_header ... ok
test export::keeps_the_order ... ok
test export::says_when_it_is_done ... FAILED

---- export::says_when_it_is_done ----
assertion failed: the callback was never called`;
function lookAt(id: string, at: string): Servo.WorkflowStepDetail {
  const file = FILES[Number(/\d+$/u.exec(id)?.[0] ?? 0)]!;
  if (id.startsWith("test"))
    return { line: `cargo test --lib ${file}`, branch: `convert-${file.replace(".rs", "")}`, tail: at === "fails" && file === "export.rs" ? TAIL : "running 9 tests\n.........\ntest result: ok. 9 passed", ...(at === "fails" && file === "export.rs" ? { why: "1 of 9 tests failed" } : {}) };
  if (id.startsWith("rewrite")) return { task: `Change ${file}: callbacks to async functions. Keep what it does. Commit it.`, ...((FAR[at] ?? [])[Number(id.slice(7))] === 1 ? { tail: "Reading how the queue calls it back." } : { tail: "**Done.** It waits for the queue now, and `run` returns a future.", gave: "summary: It waits for the queue now" }), branch: `convert-${file.replace(".rs", "")}` };
  if (id === "find") return { task: "List the files in src/jobs that still need this: callbacks to async functions", gave: `files: ${FILES.join(", ")}` };
  if (id === "confirm1") return { task: LONG, ...(at === "stopped" ? { gave: "answer: stop" } : {}) };
  if (id === "ask") return { task: "Merge the 6 converted files into main?" };
  return { task: "Merge these branches: 6 branches, one for each file" };
}

/** Told by the servo part of the app when a run began, ended, or asks. */
const note = (text: string, workflow: Servo.WorkflowNote) => block("note", { about: "other", workflow }, { text });
const woken = (by: string, why: string) => block("note", { about: "wake", woken_by: by }, { text: `Servo continued ${why}` });
const MOVE = [user("The background jobs still use callbacks. Move all of them to async."), command("List the jobs that take a callback", "rg -l 'callback' src/jobs", { took_ms: 300 })];
const LAST = "I couldn't find the cause of the failed check on #396. The log ends after `cargo test --workspace --locked` and says nothing of the reason, so I ran it again twice and it ended the same way.";
const START = note("Convert workflow started", { name: "Convert", run: 1, is_start: true });
const SAYS = reply("It runs now. You can keep working here, and I'll come back when a step needs a decision or when it is done.");
const asks = (more: object) => block("question", { call_id: "c", question_id: "q", ...more } as object as Servo.QuestionBlock, { state: "live" });
const scene = (session: string, blocks: Servo.Block[], more: Partial<Scene> = {}): Scene => ({ session, blocks, cost: 1.2e11, full: 7, ...more });
const ofAutomation = (id: string, title: string, branch: string): Servo.SessionRow => ({ ...row(id, "api", title, 1, branch, {}), source: "automation", created_at: ago(6) });
Object.assign(SCENES, {
  proposal: scene("hooks", [
    user("Every weekday morning, tell me what changed overnight and what broke."), reply("Here it is. It runs at 9:00 AM and only reads."),
    asks({ question: "Save this automation?", choices: ["Save and turn on", "Save", "No"], page: page(automations()[3]!), about: ["", "Saves it, turned off", ""] }),
  ]),
  fixing: scene("fixing", [
    user(TASKS["fix-ci"]!), block("outside", { from: "last-run", message: LAST }, { text: `From last-run: ${LAST}` }),
    command("Read why the check failed", "gh run view --log-failed", { took_ms: 1800 }),
    reply("Lint failed because the new cache left an import that nothing uses. I removed it, ran the linter and the tests again, and pushed to the same branch. The checks are running."),
  ], { cost: 3.1e11, full: 12, own: ofAutomation("fixing", "Fix lint on #407", "settings-cache") }),
  sorting: scene("sorting", [
    user(TASKS["sort-bugs"]!),
    reply("#421 and #398 are the same bug: the total rounds each line before it adds them up. #421 has the steps to see it, so I would keep that one and close #398."),
    block("permission", {
      permission_id: "p", call_id: "c", line: 'gh issue close 398 --reason "not planned" --comment "Duplicate of #421"',
      items: [{ kind: "command", verdict: "ask", suggested: "gh issue close *", cause: { type: "mode", mode: "manual" } }],
    }, { state: "live" }),
  ], { own: ofAutomation("sorting", "Sort #421", "main") }),
  flowask: scene("hooks", [
    ...MOVE, reply("6 files in src/jobs still use callbacks. They don't depend on each other, so two agents can work at once, and each file is tested by itself."),
    block("permission", {
      permission_id: "p", call_id: "c", line: "workflow start convert",
      items: [{ kind: "command", verdict: "ask", suggested: "workflow start convert", cause: { type: "start", question: "Start it?", about: [], workflow: {
        workflow: "convert", description: "change many files the same way, each one tested by itself", diagram: "", limits: "Stops at $10 or after 2h",
        steps: ["Find", "Convert: for each file in Find.files", "  Rewrite", "  Test: runs cargo test --lib {{file}}", "Approve: asks you", "Merge: under a condition"],
        inputs: [{ name: "folder", value: "src/jobs", is_file: true }, { name: "change", value: "Callbacks to async functions" }],
      } } }],
    }, { state: "live" }),
  ]),
  flowworks: scene("hooks", [...MOVE, START, SAYS], { isWorking: true, hasOthers: true, cost: 1.84e12 }),
  // Each thing that has Servo go on by itself.
  woken: scene("hooks", [
    user("Run the tests in the background, and fix what fails."), reply("They run. I'll go on when they are done."),
    woken("background_jobs", "after 1 background job finished"), reply("All 212 tests pass."),
    woken("agents", "after 2 agents finished"), woken("workflow", "after news of the workflow convert"), woken("wake_time", "with 2 background jobs still running"),
    woken("job_output", "after background job 3 printed what it waited for"), woken("timer", "after waiting 10m"), woken("session", "after Rate limiter finished"),
    woken("goals", "because the goal is still open"), woken("auto-merge", "because you asked for a pull request"), woken("auto-merge", "after a failed check on #312: macOS"),
    woken("other", "by itself"),
  ]),
  flowfails: scene("hooks", [
    ...MOVE, START, SAYS, note("Convert workflow: Test failed for export.rs. 1 of 9 tests failed", { name: "Convert", run: 1, is_wrong: true }),
    reply("The code is right. The test still waits for the old callback, so I'm changing the test and running that step again."),
  ], { cost: 2.1e12 }),
  flowasks: scene("hooks", [...MOVE, START, SAYS, asks({ question: "Merge the 6 converted files into main?", choices: ["Go ahead", "Stop here"], own_words: true, workflow: "convert" })], { cost: 2.86e12 }),
  flowlong: scene("hooks", [user("/roadmap-drift"), note("Roadmap Drift workflow started", { name: "Roadmap Drift", run: 1, is_start: true }), asks({ question: LONG, asks: ASKS, title: "Roadmap Drift workflow", choices: ["all", "some", "none", "stop"], workflow: "Roadmap Drift" })]),
  flowstopped: scene("hooks", [user("/roadmap-drift"), note("Roadmap Drift workflow started", { name: "Roadmap Drift", run: 1, is_start: true }), note("Roadmap Drift workflow finished in 5m, $0.94", { name: "Roadmap Drift", run: 1 })]),
  flowdone: scene("hooks", [
    ...MOVE, START, SAYS, note("Convert workflow asks: Merge the 6 converted files into main?\nGo ahead", { name: "Convert", run: 1 }), note("Convert workflow finished in 14m, $3.12", { name: "Convert", run: 1 }),
    reply("All 6 jobs are async now, and they are merged into main. The tests pass."),
  ], { cost: 3.12e12 }),
} satisfies Record<string, Scene>);

const FLOW_AT: Record<string, string> = { flowworks: "works", flowfails: "fails", flowasks: "asks", flowdone: "done", flowlong: "long", flowstopped: "stopped" };
const ORIGINS: Record<string, Servo.AutomationOf> = {
  fixing: { run: { name: "fix-ci", trigger: "a failed check on GitHub" }, item: "#407 Read the settings once a minute" },
  sorting: { run: { name: "sort-bugs", trigger: "a label on GitHub" }, item: "#421 Totals are off by a cent" },
};

/** What `?scene=` has of automations and workflows. `?none` is before the first automation. */
export function automate(at: URLSearchParams) {
  let all = at.has("none") ? [] : automations();
  const run = FLOW_AT[at.get("scene") ?? ""];
  const set = (name: string, more: Partial<Servo.OwnAutomation>) => {
    all = all.map((it) => (it.name === name ? { ...it, ...more } : it));
    return {};
  };
  return {
    agents: run === "works" ? CONVERTING : undefined,
    activity: run === "works" ? { name: "convert", at: { step: "Convert 3 of 6" } } satisfies Servo.ActivityState["workflow"] : undefined,
    answer(method: string, params: Record<string, unknown>): unknown {
      const name = String(params.name ?? "");
      const it = all.find((one) => one.name === name);
      switch (method) {
        case "automations.list": return { automations: all, day_cost_micros: usd(25), today: { cost_micros: all.reduce((sum, one) => sum + one.today.cost_micros, 0), runs: 7, tokens: 0 } } satisfies Servo.OwnAutomations;
        case "automations.of": return ORIGINS[String(params.session)] ?? {};
        case "automations.read":
          if (!it) throw new Error(`There is no automation ${name}`);
          return {
            automation: it, file: `~/.servo/automations/${name}.md`, approved_at: it.is_approved ? ago(17 * DAY) : null, runs: RUNS[name] ?? [], facts: facts(it), task: it.workflow ? "" : (TASKS[name] ?? ""),
            limits: { cost_micros: usd(2), day_cost_micros: usd(name === "dependencies" ? 3 : 10), day_runs: 20, time_ms: 60 * MINUTE },
            scripts: name === "hosting-price" ? [{ file: "hosting-price.py", language: "python", text: PRICES }] : [],
          } satisfies Servo.AutomationDetail;
        case "automations.look": return { digest: "d", page: page(it!, it!.is_approved ? [] : [CHANGED]), ...(it!.is_approved ? {} : { new_hosts: ["api.example.net"] }) } satisfies Servo.AutomationOffer;
        case "automations.turn_on": set(name, { state: "on", is_approved: true, needs_you: false, why: null }); return { says: "turned on the automation. It waits for new commits" };
        case "automations.turn_off": return set(name, { state: "off" });
        case "automations.create": {
          if (at.has("refused")) throw new Error("/Users/sam/api has no repository on GitHub");
          const { task, cwd, turn_on } = params as unknown as Servo.CreateAutomation;
          all = [...all, one("new-one", task.split(/[.\n]/u)[0]!, "every weekday at 09:00", "time", cwd.split("/").at(-1)!, 0, 0, { state: turn_on ? "on" : "off", is_approved: !!turn_on, next: coming(9) })];
          return { name: "new-one", ...(turn_on ? { says: "It runs next tomorrow at 09:00" } : {}) } satisfies Servo.AutomationCreated;
        }
        case "automations.remove": all = all.filter((one) => one.name !== name); return {};
        case "automations.run": return name === "dependencies" && !params.past_limits ? { is: "full", why: "it used $2.00 of the $3 that it may use in a day, and this run may use $2" } : { is: "started", session: "hooks" };
        case "automations.test": return { found: [{ title: "CX22 went from 4.51 to 3.79", is_new: true }, { title: "CX32 went from 7.05 to 6.80", is_new: false }], problems: [] } satisfies Servo.AutomationTrial;
        case "workflows.list": return { workflows: FLOWS() } satisfies Servo.OwnWorkflows;
        case "workflows.read": {
          const own = FLOWS().find((one) => one.name === name)!;
          return {
            workflow: own, plan: PLANS[name] ?? [], files: [{ name: "WORKFLOW.md", text: FILE }],
            runs: [
              { session: "hooks", started_at_ms: Date.now() - 6 * MINUTE, lasted_ms: 372_000, state: "running", cost_micros: usd(1.84) },
              { session: "rate", started_at_ms: Date.now() - 5 * DAY * MINUTE, lasted_ms: 1_860_000, state: "finished", cost_micros: usd(6.4) },
            ],
          } satisfies Servo.WorkflowDetail;
        }
        case "session.workflow.read": return { run: run ? runOf(run) : null } satisfies Servo.WorkflowLook;
        case "session.workflow.step": return lookAt(String((params.params as { step?: string } | undefined)?.step ?? params.step), run ?? "works");
        case "session.workflow.save": return { folder: `${root("api")}/.servo/workflows/convert` };
        case "session.workflow.stop": case "session.workflow.resume": case "session.workflow.repair": return {};
        default: return null;
      }
    },
  };
}
