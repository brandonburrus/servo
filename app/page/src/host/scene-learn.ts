import type * as Servo from "servo-protocol";

/** What Servo learned and what it remembers, as the design draws them. */
const HOUR = 3600;
const now = () => Math.floor(Date.now() / 1000);
const days = (n: number) => now() - n * 24 * HOUR;
const root = (name: string) => `/Users/sam/${name}`;
const usd = (dollars: number) => Math.round(dollars * 1e6);

const FLOW = `---
name: roadmap-drift-cleanup
description: Walk open roadmap milestones, tick confirmed exit gates, close milestones, fix drift, and log changes
limits: { requests: 258 }
---

# Branch
- run: git checkout -b spec/roadmap-drift-cleanup main && git status --short

# Plan
- read only
- outputs: milestones (list)

Read spec/ROADMAP.md and spec/roadmap/milestones.md. List every milestone that is still open, the oldest first.

# Walk
- for each: milestone in Plan.milestones
- at once: 1
- stop when: any of Confirm.answer = stop

## Report
- read only
- outputs: features (list), gates (list), drift (list)

For {{milestone}}, read spec/roadmap/milestones.md, spec/roadmap/open/ and spec/roadmap/delivered/. List the features that are not done, the exit gates that are not ticked, and every line that no longer matches the code.

## Confirm
- ask: all, some, none, stop

For {{milestone}}, the open features are {{Report.features}}. The exit gates are {{Report.gates}}. Which ones are done?

## Update
- if: Confirm.answer = all or Confirm.answer = some

In {{milestone}}, tick the exit gates the owner confirmed done ({{Confirm.answer}}). Close the milestone if nothing is left, fix {{Report.drift}}, and add a line to spec/log.md.`;
const PLAN: Servo.PlannedStep[] = [
  { name: "Branch", kind: "command", depth: 0, text: "git checkout -b spec/roadmap-drift-cleanup main && git status --short" },
  { name: "Plan", kind: "agent", depth: 0, notes: ["read only", "gives milestones"], text: "Read spec/ROADMAP.md and spec/roadmap/milestones.md. List every milestone that is still open, the oldest first." },
  { name: "Walk", kind: "group", depth: 0, each: "milestone", notes: ["for each milestone", "one at a time", "ends when you say stop"] },
  { name: "Report", kind: "agent", depth: 1, notes: ["read only", "gives features, gates, drift"], text: "For {{milestone}}, read spec/roadmap/milestones.md, spec/roadmap/open/ and spec/roadmap/delivered/. List the features that are not done, the exit gates that are not ticked, and every line that no longer matches the code." },
  { name: "Confirm", kind: "ask", depth: 1, notes: ["all", "some", "none", "stop"], text: "For {{milestone}}, the open features are {{Report.features}}. The exit gates are {{Report.gates}}. Which ones are done?" },
  { name: "Update", kind: "agent", depth: 1, notes: ["if you say all or some"], text: "In {{milestone}}, tick the exit gates the owner confirmed done ({{Confirm.answer}}). Close the milestone if nothing is left, fix {{Report.drift}}, and add a line to spec/log.md." },
];

const same = (...all: string[]): Servo.DiffLine[] => all.map((text) => ({ side: "both", text }));
const plus = (...all: string[]): Servo.DiffLine[] => all.map((text) => ({ side: "after", text }));
const change = (at: number, above: string[], gone: string[], added: string[], below: string[]): Servo.FileDiff => ({
  kind: "hunks", hunks: [{ before: at, after: at, lines: [...same(...above), ...gone.map((text): Servo.DiffLine => ({ side: "before", text })), ...plus(...added), ...same(...below)] }],
});
const ROADMAP = ["Let’s create a new branch to do some roadmap drift cleanup. Then tell me the exit gates for M9 and M10", "M9 and M10 are both done. Across M8 to M11, where are the features not done?", "Next milestone", "Next milestone", "All of M11’s exit gates are done too. What about M12?", "Next milestone", "All of those are done, close the exit gates", "Next milestone", "Installing the release binary is done. Is everything from F129 closed?", "It’s not done yet. Okay, next milestone", "Next milestone", "Add a line to the log for what we closed"];

const one = (id: string, cwd: string, kind: Servo.SuggestionKind, title: string, ago: number, more: Partial<Servo.Suggested>): Servo.Suggested =>
  ({ id, cwd: root(cwd), kind, title, at: days(ago), state: "waits", session: "rate", ...more });
const SUGGESTED = (): Servo.Suggested[] => [
  one("roadmap", "api", "workflow", "roadmap-drift-cleanup", 1, { about: "walks the open milestones, ticks the exit gates you confirm, closes what is done, fixes drift and logs the changes", by_hand: true }),
  one("checks", "api", "instructions", "Run only the checks that changed", 2, { about: "so that Servo stops running the whole suite after each small change", place: "AGENTS.md", said: "Don’t run the whole suite, only what changed" }),
  one("push", "web", "permission", "Ask before every git push", 3, { about: "Servo asks you each time, also in Auto", place: ".servo.json", said: "Never push without asking me first", session: "deps" }),
  one("ticket", "api", "outside", "API-42 names the wrong limit", 4, { about: "changes the ticket, so that it doesn’t mislead the next person", place: "Linear", said: "The ticket is wrong, the limit is 500" }),
  one("tests", "api", "instructions", "Use the test database in tests", 12, { place: "AGENTS.md", state: "accepted", decided_at: days(10), read_since: 6 }),
  one("prices", "web", "instructions", "Look up prices in src/plans.ts", 16, { place: "AGENTS.md", state: "accepted", decided_at: days(14), read_since: 9, repeated_at: days(2) }),
];
type Detail = Pick<Servo.SuggestionDetail, "edits" | "evidence" | "text"> & Partial<Servo.SuggestionDetail>;
const DETAILS: Record<string, () => Detail> = {
  roadmap: () => ({
    text: FLOW, plan: PLAN, limits: "at most 258 requests", edits: [{ path: ".servo/workflows/roadmap-drift-cleanup/WORKFLOW.md", is_new: true, diff: change(1, [], [], FLOW.split("\n"), []) }],
    evidence: [{ title: "What you did by hand", quotes: ROADMAP, at: days(1) }],
  }),
  checks: () => ({
    text: "Run `task verify:changed` after a change. Leave the full suite to CI.",
    edits: [{ path: "AGENTS.md", diff: change(12, ["## Commands", "", "- `cargo build` builds the server"], [], ["- Run `task verify:changed` after a change. Leave the full suite to CI."], ["- `cargo run` starts it on port 8080", "", "## Style"]) }],
    evidence: [{ title: "What you said", quotes: ["Don’t run the whole suite, only what changed"], at: days(2) }],
  }),
  push: () => ({
    text: "git push *", edits: [{ path: ".servo.json", diff: change(4, ['  "permissions": {', '    "ask": ['], [], ['      "git push *"'], ["    ]", "  }"]) }],
    evidence: [{ title: "What you said", quotes: ["Never push without asking me first"], at: days(3) }],
  }),
  ticket: () => ({
    text: "A key may send 500 requests a minute.",
    edits: [{ path: "API-42", diff: change(1, ["Limit requests per API key", ""], ["A key may send 100 requests a minute."], ["A key may send 500 requests a minute."], ["After that, answer with 429 and say when to try again."]) }],
    evidence: [{ title: "What you said", quotes: ["The ticket is wrong, the limit is 500"], at: days(4) }],
  }),
};
const BRANCH: Record<string, string> = { roadmap: "reflect/roadmap-drift-cleanup", checks: "reflect/run-only-checks", push: "reflect/ask-before-push" };

const memory = (name: string, cwd: string | null, about: string, details: string, by: Servo.MemoryAuthor, ago: number, important = false): Servo.OwnMemory => ({
  name, about, details, by, important, seen: name, saved: new Date(days(ago) * 1000).toLocaleDateString("sv"), ...(cwd ? { cwd: root(cwd) } : {}),
});
const MEMORIES = (): Servo.OwnMemory[] => [
  memory("server", "api", "Run the integration tests with a real server", "On 2026-12-19 the stand-in server hid a bug in how connections close.\n`cargo test --test limits` starts a real one:\n- It listens on `127.0.0.1:0`, so two runs never meet.\n- `LIMITS_KEEP=1` leaves it running after a test that failed, with its log in `target/limits.log`.\nFix a test that needs the stand-in rather than adding another one.", "owner", 13, true),
  memory("utc", "api", "Times in the database are in UTC", "The page turns them into local time.", "model", 21),
  memory("mara", "api", "mara reviews everything in src/webhook", "Mara wrote most of it.", "owner", 28),
  memory("tax", "web", "Prices are shown with tax in Europe", "", "reflection", 3),
  memory("present", null, "Write commit messages in the present tense", "Add, not added.", "owner", 34),
];

/** `?off` is before reflection was turned on, `?accepted` after two were accepted, and `?nothing` while none waits. */
export function learn(at: URLSearchParams) {
  let settings: Servo.ReflectionSettings = { auto: !at.has("off"), every_minutes: 30, idle_hours: 3, day_micros: usd(1) };
  let all = at.has("off") ? [] : SUGGESTED();
  let memories = MEMORIES();
  let waits: Servo.WaitingMemory[] = [{ memory: { ...memory("limits", "api", "Limits are counted per API key, never per address", "", "model", 0), session: "rate" }, why: "customers behind one office share an address, so a limit per address would stop all of them", at: now() - 12 * 60 }];
  let learned: Servo.LearnedMemory[] = [
    { name: "staging", cwd: root("api"), about: "The staging server listens on port 8443", did: "added", session: "rate", at: days(2) },
    { name: "tax", cwd: root("web"), about: "Prices are shown with tax in Europe", did: "corrected", session: "deps", at: days(3) },
  ];
  const set = (id: string, more: Partial<Servo.Suggested>) => { all = all.map((it) => (it.id === id ? { ...it, ...more } : it)); };
  const words: Record<string, string> = {};
  const last = () => all.find((it) => it.made?.branch && !it.made.pull)?.made?.branch ?? null;
  const accept = (id: string, to: Servo.SuggestionPlace) => {
    const branch = to === "new_branch" ? BRANCH[id] : to === "last_branch" ? last() : null;
    set(id, { state: "accepted", decided_at: now(), ...(branch ? { made: { branch, can_undo: true } } : {}) });
  };
  if (at.has("accepted")) {
    accept("roadmap", "new_branch");
    accept("checks", "new_branch");
    set("checks", { made: { branch: BRANCH.checks!, pull: { number: 431, url: "https://github.com/acme/api/pull/431" } } });
  }
  if (at.has("branched")) accept("checks", "new_branch");
  if (at.has("nothing")) all = all.filter((it) => it.state !== "waits");
  return (method: string, params: Record<string, unknown>): unknown => {
    switch (method) {
      case "reflection.read": {
        const decided = all.filter((it) => it.state === "accepted").sort((a, b) => b.decided_at! - a.decided_at!);
        return {
          settings, spent_micros: at.has("off") ? 0 : usd(0.14), suggestions: [...all.filter((it) => it.state === "waits"), ...decided], memories: at.has("off") ? [] : learned,
          read: at.has("off") ? [] : [
            { session: "rate", cwd: root("api"), at: now() - 8 * 60, suggestions: 1, memories: 1, cost_micros: usd(0.03) }, { session: "deps", cwd: root("web"), at: now() - 9 * 60, suggestions: 1, memories: 1, cost_micros: usd(0.02) },
            { session: "login", cwd: root("api"), at: now() - 10 * 60, suggestions: 0, memories: 0, cost_micros: usd(0.01) },
          ],
        } satisfies Servo.ReflectionReport;
      }
      case "reflection.suggestion": {
        const suggestion = all.find((it) => it.id === params.id);
        if (!suggestion) throw new Error("That suggestion is not there any more");
        const detail = DETAILS[suggestion.id]?.() ?? { edits: [], evidence: [], text: null };
        const text = words[suggestion.id] ?? detail.text;
        const edits = detail.edits!.map((it): Servo.SuggestionEdit => (it.diff.kind === "hunks" && text !== detail.text && !it.is_new ? { ...it, diff: { kind: "hunks", hunks: it.diff.hunks.map((hunk) => ({ ...hunk, lines: hunk.lines.map((line) => (line.side === "after" ? { ...line, text: text! } : line)) })) } } : it));
        const branch = BRANCH[suggestion.id];
        return { suggestion, seen: `${suggestion.id} ${text}`, model: "anthropic/claude-haiku-5-5", ...detail, edits, text: text ?? null, ...(branch ? { places: { branch, last: last(), open: "main", can_pull: true } } : {}) } satisfies Servo.SuggestionDetail;
      }
      case "reflection.decide": {
        const { id, decision } = params as unknown as Servo.DecideSuggestion;
        if (decision.do === "accept") accept(id, decision.to);
        else if (decision.do === "decline") set(id, { state: "declined" });
        else if (decision.do === "take_back") set(id, { state: "waits", made: null, decided_at: null });
        else if (decision.do === "edit") words[id] = decision.text;
        return { made: all.find((it) => it.id === id)?.made ?? null } satisfies Servo.SuggestionDecided;
      }
      case "reflection.pull": {
        const pull = { number: 432, url: "https://github.com/acme/api/pull/432" };
        all = all.map((it) => (it.made?.branch === params.branch ? { ...it, made: { ...it.made, pull } } : it));
        return pull;
      }
      case "reflection.review": return {};
      case "config.set": case "config.unset": {
        const key = String(params.key).replace(/^reflection[.]/u, "");
        if (key === params.key) return null;
        settings = key === "day_cost" ? { ...settings, day_micros: usd(Number(params.value)) } : { ...settings, [key]: params.value ?? null };
        return {};
      }
      case "memories.list": return { waiting: waits, memories } satisfies Servo.OwnMemories;
      case "memories.change": {
        const { name, to } = params as unknown as Servo.ChangeMemory;
        const all = { memories, waits };
        if (to.do === "approve") memories = [{ ...waits[0]!.memory }, ...memories];
        if (to.do === "approve" || to.do === "decline") waits = [];
        else if (to.do === "ask") [memories, waits] = before;
        else if (to.do === "remove") memories = memories.filter((it) => it.name !== name);
        else if (to.do === "edit") memories = memories.map((it) => (it.name === name ? { ...it, about: to.about, details: to.details ?? "", by: "owner" } : it));
        else if (to.do === "mark") memories = memories.map((it) => (it.name === name ? { ...it, important: to.important } : it));
        else if (to.do === "move") memories = memories.map((it) => (it.name === name ? { ...it, cwd: it.cwd ? null : (params.cwd as string) } : it));
        else if (to.do === "undo" && learned.some((it) => it.name === name)) learned = learned.filter((it) => it.name !== name);
        else if (to.do === "undo") [memories, waits] = before;
        before = [all.memories, all.waits];
        return {};
      }
      default: return null;
    }
  };
}
let before: [Servo.OwnMemory[], Servo.WaitingMemory[]] = [[], []];
