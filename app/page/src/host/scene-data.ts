import type * as Servo from "servo-protocol";
import { LIMIT } from "./scene-files";
import { FORMATS, GRAPHS, KEYS, LANGUAGES, PAPERS } from "./scene-formats";
import { CALLS, DATA, MATH, PAGES, PATCH, TROUBLE } from "./scene-shown";

/** The sessions and conversations that the design's boards show, as `servo rpc` would tell them. */
export interface Scene {
  session: string;
  blocks: Servo.Block[];
  /** What comes while the owner is in another window. */
  later?: Servo.Block[];
  isWorking?: boolean;
  /** It never answers, as while it starts. */
  isSilent?: boolean;
  /** Nothing is set up yet. */
  isFirst?: boolean;
  /** There are workspaces, and no provider. */
  hasNoModel?: boolean;
  needs?: Servo.Need;
  queue?: Servo.QueuedInput[];
  /** A session that this one was handed off to, and what was typed for it. */
  handed?: Servo.SessionRow;
  handedFor?: string;
  /** Its row, when only this scene has the session. */
  own?: Servo.SessionRow;
  /** It has agents and background jobs. */
  hasOthers?: boolean;
  cost?: number;
  full?: number;
  ports?: Servo.ServedPort[];
  sites?: Servo.SiteGrants;
  /** Its plan, when there is one. */
  plan?: Servo.PlanFacts;
}

const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();
const DAY = 24 * 60;

const root = (name: string) => `/Users/sam/${name}`;
export const SPACES: Servo.Workspace[] = [
  { name: "Public API", root: root("api"), icon: "zap", color: "teal", trusted: true },
  { name: "Billing", root: root("billing"), icon: "credit-card", color: "amber", trusted: true },
  { name: "Website", root: root("web"), icon: "folder", color: "blue" },
  { name: "Docs", root: root("docs"), icon: "folder", color: "magenta" },
  { name: "Dotfiles", root: root("dots"), icon: "folder", color: "gray" },
];
export const ROOTS = SPACES.map((it) => it.root);

export const row = (
  id: string, space: string, title: string, minutes: number, branch: string | null = null,
  running: Partial<Servo.Now> | null = null,
): Servo.SessionRow => ({
  api: "messages", branch, created_at: ago(30 * DAY), cwd: root(space), id, model: "claude-opus-5-6",
  provider: "anthropic", root: root(space), servo_version: "0.0.0", status: "idle", title, updated_at: ago(minutes),
  worked: branch && branch !== "main" ? [branch] : [],
  running: running && { agents: 0, attended: false, since: ago(minutes), state: "idle", surfaces: 0, ...running },
});
/** One without a project, in a folder of its own. */
const chat = (id: string, title: string, minutes: number): Servo.SessionRow =>
  ({ ...row(id, "", title, minutes), cwd: `/Users/sam/.servo/app/chats/${id}`, root: null, chat: true });
const event = (kind: Servo.LastEventKind) => ({ event: { at: ago(1), kind, line: "" } });

export const ROWS: Servo.SessionRow[] = [
  chat("bucket", "Token bucket or window?", 0),
  chat("flags", "A shorter name for the include-archived flag", 4 * DAY),
  row("hooks", "api", "Say when a webhook delivery is given up", 0.2, "given-up", {}),
  row("rate", "api", "Rate limiter", 1, "rate-limit", { state: "working" }),
  row("night", "api", "Nightly import", 6 * 60, "main", event("error")),
  row("login", "api", "Fix flaky login test", 5 * DAY, "main"),
  row("bill", "billing", "Export invoices as CSV", 4, "csv-export", { state: "needs_you", line: "Push the export to main?" }),
  row("deps", "web", "Dependency update", 5, "deps", { state: "working" }),
  row("docs", "docs", "Docs cleanup", 3 * 60, "main", event("finished")),
];

let last = 0;
type Said<Kind extends Servo.Block["kind"]> = Omit<Extract<Servo.Block, { kind: Kind }>, keyof Servo.BlockCommon | "kind">;
export const block = <Kind extends Servo.Block["kind"]>(
  kind: Kind, it: Said<Kind>, common: Partial<Servo.BlockCommon> = {},
): Servo.Block => {
  last += 1;
  return { id: `${last}.0`, order: last * 4096, state: "done", text: "", kind, ...it, ...common } as unknown as Servo.Block;
};
const PULL = "https://github.com/acme/api/pull/";
export const user = (message: string, more: Partial<Said<"user">> = {}) => block("user", { message, ...more });
export const reply = (markdown: string) => block("reply", { markdown });
const thought = (ms: number, markdown: string) =>
  block("thought", { markdown, took_ms: ms }, { folds: true, counts: { thought_ms: ms }, text: "Thought" });
export const command = (description: string, line: string, more: Partial<Servo.CommandBlock> = {}, common: Partial<Servo.BlockCommon> = {}) =>
  block(
    "command", { command: line, description, ran: "ok", ...more },
    { folds: true, counts: { commands: 1 }, text: description, ...common },
  );
const picture = (blob: string): Servo.AttachedFile => ({ blob, media_type: "image/svg+xml", name: `${blob}.png` });
const shown = (name: string, width: number, height: number, caption?: string): Servo.UserPicture =>
  ({ blob: `shown-${name}`, media_type: "image/svg+xml", name: `${name}.png`, width, height, ...(caption ? { caption } : {}) });
const end = (ms: number, at?: string) => block("turn_end", { reason: "completed", took_ms: ms }, { at: at ?? null });

const SLOW = `One slow address could hold up the others if they all wait in the same line, so first I need to know how the queue hands them out.

There is one task for each delivery, and a semaphore lets 32 of them run. A slow address keeps its place until the request ends or the timeout is reached, which is 30 seconds.

So 32 deliveries to one slow address fill every place, and nothing else goes out for half a minute. With five attempts that happens five times. That is the case the question is about, and it can really happen: an owner with many events and a server that hangs is enough.

What would help? A shorter timeout makes it rarer, but a busy hour would still do it. More places only move the point where it breaks.

A limit for each address solves it at the root. If one address may use four places, the other 28 stay free, however slow it is.

Where does that limit live? The queue already groups deliveries by address to keep them in order, so the group can count what it has running. I don’t need a new table.

Order matters here. Two events of the same invoice must arrive one after the other. With four places for an address they could overtake each other, so the limit has to be per address, and the order per invoice. The key for the order is there already.

What about addresses that differ only in their path? Those are the same server, and that is what is slow. So I should count by host and port, not by the whole address.

Then the test: one server that never answers and one that answers at once. With the limit, the second one gets its events in under a second. Without it, the test has to fail, so I run it both ways.

I should also say what I did not change. The timeout stays at 30 seconds, because some owners do real work before they answer.`;

const RATE = [
  user("Where do we check API keys today? I want to add a limit per key.", { at: ago(DAY) } as object),
  thought(2800, "They want a limit for each key, so I need the place where a key is read, and whether there is more than one."),
  command("Find where keys are checked", "rg -n api_key src"),
  command("Read auth.rs", "sed -n 1,120p src/auth.rs", {
    output: { bytes: 60, end: "pub fn key(request: &Request) -> Option<Key> {\n    request.header(\"x-api-key\")\n}\n" },
  }),
  command("Look for another way in", "rg -n 'fn router' src"),
  command("Count the workers", "rg -n workers config.toml"),
  block("skill", { name: "api-style" }, { folds: true, counts: { skills: 1 }, text: "Loaded the skill api-style" }),
  reply("In one place: `auth.rs` reads the key from the request before the router runs. Nothing limits it yet, so one client can take all the workers."),
  end(21_000, ago(DAY)),
  user("Limit each key to 100 requests a minute, and tell the caller when to try again.", { at: ago(0.5) } as object),
  thought(4200, "The limiter has to know whose key it is, so it can only come after the check of the key."),
  command("Read the router", "sed -n 1,80p src/router.rs"),
  command("Look for an existing limiter", "rg -n -i limit src"),
  command("See which crates are there", "rg -n '' Cargo.toml"),
  reply("The limiter goes right after `auth.rs`. Each key gets its own bucket that refills steadily, so a burst can’t also use up the next minute.\n\nA caller over the limit gets a `429` with a `Retry-After` header."),
  command("Write src/limit.rs", "tee src/limit.rs"),
  command("Put the limiter into the router", "servo edit src/router.rs"),
  command("Write the tests", "tee tests/limits.rs"),
];

const MOVE = `python3 - <<'END'
import csv, pathlib, shutil

root = pathlib.Path("invoices")
moved = []

for file in sorted(root.glob("*.pdf")):
    # 2024-03-18-acme-1042.pdf
    year = file.name[:4]
    if not year.isdigit() or int(year) >= 2026:
        continue
    folder = root / year
    folder.mkdir(exist_ok=True)
    new = folder / file.name
    if new.exists():
        print("already there:", new)
        continue
    shutil.move(file, new)
    moved.append((file, new))

with open("moved.csv", "w", newline="") as out:
    csv.writer(out).writerows(moved)

print(len(moved), "invoices moved")
END`;

/** A command that waits for the owner, and its question. */
const asks = (call: string, description: string, line: string, dir: string, suggested: string, reason: string) => [
  command(description, line, { call_id: call, dir: root(dir), ran: "waiting" }, { state: "live", folds: false }),
  block("permission", {
    line, permission_id: `p-${call}`, call_id: call,
    items: [{ kind: "command", verdict: "ask", suggested, cause: { type: "reviewer", reason, flagged: 1 } as never }],
  }, { state: "live" }),
];

/** What else GitHub's Markdown has, with HTML that must stay text or do nothing. */
const GFM = `<details>
<summary>Toggle section</summary>

Hidden until **expanded**.[^1]

- with a list

</details>

<details open><summary>Open <code>one</code></summary>Said on one line.</details>

Press <kbd>⌘</kbd> <kbd>K</kbd>, H<sub>2</sub>O, x<sup>2</sup>, <ins>new</ins> and <mark>marked</mark>.<br>After a break &amp; a footnote[^named], and [a named link][guide].

> [!TIP]
> An alert with \`code\`.

> [!CAUTION]
> Another one.

- [x] Done
- [ ] Not done

| Left | Middle | Right |
|:---|:---:|---:|
| a<br>b | ~~c~~ | 1 |

<table><tr><th>HTML</th><th>table</th></tr><tr><td>one</td><td><b>two</b></td></tr></table>

<p align="center">In the middle</p>

![A picture](https://example.com/a.png) and https://example.com

<script>alert(1)</script>

<img src="https://example.com/b.png" onerror="alert(1)" alt="b"> <a href="javascript:alert(1)">not a link</a> and Vec<String> <!-- hidden -->

[^1]: The first note.
[^named]: Another, with \`code\` and [a link](https://example.com).

[guide]: https://example.com/guide`;

const MARKDOWN = `## Run it

The service answers on port \`8080\`. **Start it once** and it *stays* there, or ~~don't~~ see [the guide](https://example.com/guide).

- One item
- Another one
  - deeper
- [x] Done
- [ ] Not done

1. First
2. Second

\`\`\`rust
fn main() {
    // Say hello
    println!("Hello, {}", 42);
}
\`\`\`

| Plan | Requests a minute |
|---|---:|
| Free | 100 |
| Team | 1,000 |

> [!NOTE]
> A caller over the limit gets a \`429\`.

<script>alert("no")</script>`;

/** One diagram of most kinds that mermaid draws. */
const DIAGRAMS: [string, string][] = [
  ["Flowchart", "flowchart LR\n  A[Test signs in] --> B[Server signs<br/>the token]\n  B --> C{Same clock?}\n  C -->|Yes| D[Passes]\n  C -->|No| E[Fails]"],
  ["Sequence", "sequenceDiagram\n  Client->>Router: GET /\n  Router->>Limits: take(key)\n  Limits-->>Router: wait 12s\n  Note over Router,Limits: One bucket for all workers\n  Router-->>Client: 429"],
  ["Wide", "flowchart LR\n  A[Request] --> B[Read the key] --> C[Find its bucket] --> D[Take a token] --> E[Check the limit] --> F[Ask the worker] --> G[Write the answer] --> H[Count the cost] --> I[Close]"],
  ["Groups", "flowchart TD\n  subgraph Gateway\n    A(Router) --> B[(Redis)]\n  end\n  subgraph Workers\n    C([First]) --> D((Done))\n  end\n  B -.-> C\n  A ==> C"],
  ["Class", "classDiagram\n  class Bucket {\n    +int tokens\n    +take(key) bool\n  }\n  Limits <|-- Bucket\n  Bucket --> Clock : reads"],
  ["State", "stateDiagram-v2\n  [*] --> Open\n  Open --> Empty: last token\n  Empty --> Open: refill\n  Empty --> [*]"],
  ["Entities", "erDiagram\n  KEY ||--o{ REQUEST : makes\n  KEY {\n    string id\n    int rate\n  }"],
  ["Gantt", "gantt\n  title Release\n  dateFormat YYYY-MM-DD\n  section Limits\n  Bucket :done, a, 2026-01-01, 3d\n  Headers :active, b, after a, 2d\n  section Docs\n  Guide :c, after b, 2d"],
  ["Pie", "pie title Requests\n  \"Passed\" : 70\n  \"Limited\" : 20\n  \"Failed\" : 10"],
  ["Git", "gitGraph\n  commit\n  branch limits\n  commit\n  commit\n  checkout main\n  merge limits"],
  ["Mind map", "mindmap\n  root((Limits))\n    Bucket\n      Tokens\n      Refill\n    Window\n    Headers"],
  ["Timeline", "timeline\n  title Limits\n  2024 : Window\n  2025 : Bucket : Headers"],
  ["Journey", "journey\n  title A caller\n  section Ask\n    Send: 5: Client\n    Wait: 2: Client, Router"],
  ["Chart", "xychart-beta\n  title \"Requests\"\n  x-axis [Mon, Tue, Wed]\n  y-axis \"Count\" 0 --> 100\n  bar [40, 70, 90]\n  line [30, 60, 80]"],
  ["Quadrants", "quadrantChart\n  title Reach and effort\n  x-axis Low --> High\n  y-axis Small --> Large\n  Bucket: [0.3, 0.6]\n  Window: [0.7, 0.2]"],
  ["Sankey", "sankey-beta\n\nFarm,Shop,10\nFarm,Home,5\nShop,People,8"],
  ["Requirement", "requirementDiagram\n  requirement test_req {\n    id: 1\n    text: the test text.\n    risk: high\n    verifymethod: test\n  }\n  element test_entity {\n    type: simulation\n  }\n  test_entity - satisfies -> test_req"],
  ["Not a diagram", "flowchart LR\n  A[Never closed"],
];

/** What a long run of tests printed, one of which failed. */
const CASES = ["accepts", "counts", "refuses", "resets", "shares", "keeps"].flatMap((verb) =>
  ["a_key", "two_keys", "an_expired_key", "a_burst", "a_slow_client", "a_full_bucket", "no_header", "an_admin"].flatMap((what) =>
    ["memory", "redis", "worker", "gateway", "import", "webhook"].map((place) => `test ${place}::limits::${verb}_${what} ... ok`)));
const FAILED = "test gateway::limits::shares_a_full_bucket ... ok";
export const TESTED = [
  "   Compiling api v0.8.2 (/Users/sam/api)", "    Finished `test` profile [unoptimized + debuginfo] target(s) in 31.24s", "     Running tests/limits.rs (target/debug/deps/limits-4c1f0a9d2be7)", "",
  `running ${CASES.length} tests`, ...CASES.map((it) => (it === FAILED ? it.replace(/ok$/, "FAILED") : it)), "", "failures:", "",
  "---- gateway::limits::shares_a_full_bucket stdout ----", "thread 'gateway::limits::shares_a_full_bucket' panicked at tests/limits.rs:212:9:",
  "assertion `left == right` failed: both workers took the last token", "  left: 101", " right: 100", "", "failures:", "    gateway::limits::shares_a_full_bucket", "",
  `test result: FAILED. ${CASES.length - 1} passed; 1 failed; 0 ignored; finished in 42.18s`,
].join("\n") + "\n";
const tested = TESTED.split("\n");

/** One of each command that began something, and of each kind that a message begins with. */
const BEGAN: Servo.Block[] = [
  user("/widgets new a line with the version that staging runs, and how old it is"),
  block("question", { title: "Turn on staging?", question: "Turn on staging?", question_id: "q", call_id: "c", outcome: "answered", choices: [] }, { folds: true, counts: { questions: 1 }, text: "Turn on staging?" }),
  reply("The line stands above the message field now. It asks staging once a minute."),
  user("/critic", { command: { kind: "critic", agent: "critic", model: "anthropic/claude-sonnet-5-6", answer: true, files: 4, added: 212, removed: 18 } }),
  user("/critic whether two refunds at the same time can go over the amount that is left", { command: { kind: "critic", agent: "critic", model: "openai/gpt-6.2-sol" } }),
  user("/auto-merge", { command: { kind: "auto_merge", pulls: [89], ci: true, comments: true, conflicts: true, merges: "asks" } }),
  user("/experiment-loop from=callbacks to=async folder=src/jobs", {
    command: { kind: "workflow", workflow: "experiment-loop", steps: 4, inputs: [{ name: "from", value: "Callbacks" }, { name: "to", value: "Async" }, { name: "folder", value: "src/jobs" }] },
  }),
  user("/goal every refund test passes, with a real database", {
    command: { kind: "goal", goal: "Every refund test passes, with a real database", check: "cargo test --test refunds", checked: true, state: "met", turns: 7, most_turns: 25, cost_micros: 1_180_000, most_cost_micros: 10_000_000 },
  }),
  user("/release-notes for everything since 2.40, in the tone of the last ones"),
  user("/create-pr"),
  user("/linear:triage the new bugs of the web team"),
  user("/deploy-docs for the next version"),
  user("/agents start @tester a test for two refunds at the same time", { agents: ["tester"], at: ago(5) } as object),
  user("/goal every refund test passes, with a real database", {
    command: { kind: "goal", goal: "Every refund test passes, with a real database", check: "cargo test --test refunds", state: "working", turns: 3, most_turns: 25, cost_micros: 420_000, most_cost_micros: 10_000_000 },
  }),
];

const SAID = `## Limit each key

Every key gets **its own bucket**. Keep \`RATE\` *as it is*, and follow [the RFC](https://www.rfc-editor.org/rfc/rfc6585).

- Refill on read, with no timer
- Answer \`429\` with \`Retry-After\`
  - in whole seconds
1. Write it
- [x] Write the failing test
- [ ] Make it pass
> Two processes share one Redis.
\`\`\`rust
let left = self.left - 1.0; // take one

return Ok(left);
\`\`\`
---
Then ~~ship it~~ show me.`;

/** What `servo doctor` printed for the owner, after the sandbox had refused some of it. */
const DOCTOR = `[sandbox denied: ${["7XC8ZT0H78D7S1BY57Y82T", "74AW74QS5R2QB6KQ4MYG84", "74PQYT9BP600DTM8NE6DYD"].map((it) => `file-read-metadata /Users/sam/.servo/sessions/01MB${it}/turn.lock`).join(", ")}, and 60 more. This is the result of running the whole command a second time with no sandbox.]
Servo doctor: fail
version: 0.34.0 (aarch64-apple-darwin)

install      PASS  servo 0.34.0 is readable at ~/.local/bin/servo
config       PASS  ~/.servo/config.toml has no problems
sessions     PASS  65 sessions, 212 MB
git          PASS  git 2.50.1
sandbox      PASS  commands run in the sandbox
providers    PASS  anthropic, openai
mcp          FAIL  linear does not answer
    fix: sign in again with servo mcp login linear
skills       PASS  14 skills
updates      PASS  the newest release is 0.34.0

1 of 9 checks failed`;
const ran = (command: string, end: string, more: Partial<Servo.CommandBlock> = {}) =>
  block("shell", { command, ran: more.exit_code ? "failed" : "ok", output: { end } as Servo.CommandOutput, ...more }, { text: command });

export const SCENES: Record<string, Scene> = {
  /** Commands that the owner ran with `!`. */
  ran: {
    session: "hooks", blocks: [
      user("The Linear server stopped answering. Can you see why?"),
      reply("I can't tell from here. `servo doctor` checks each server and says what to do."),
      end(6_000),
      ran("git switch -q main", "", { took_ms: 38 }),
      ran("servo docto", "Error: docto is not a command\nHint: run servo --help to see the commands", { exit_code: 2, took_ms: 51 }),
      ran("servo doctor", DOCTOR, { exit_code: 1, took_ms: 145 }),
    ],
  },
  /** Messages that name several skills or agents. */
  several: {
    session: "hooks", blocks: [
      user("/release-notes for everything since 2.40, in the tone of the last ones", { skills: ["release-notes"] } as object),
      user("/create-pr /deploy-docs for the next version", { skills: ["create-pr", "deploy-docs"] } as object),
      user("/create-pr and once it has merged, /deploy-docs for the next version", { skills: ["create-pr", "deploy-docs"] } as object),
      user("@reviewer look for races in the refund code, and @tester write a test for each one", { agents: ["reviewer", "tester"] } as object),
    ],
  },
  began: {
    session: "hooks", blocks: BEGAN, isWorking: true, queue: [{ id: "q1", text: "/critic the refund page, once it works", turn_id: "t" }],
    handed: { ...row("support", "api", "Refund page for support", 0.1), created_at: ago(3), handed_off_from: "hooks" }, handedFor: "the refund page for support",
  },
  /** A pull request that the model opened in its own way, which auto-merge could look after. */
  offered: {
    session: "rate", cost: 0.01e12, full: 9,
    blocks: [
      user("Open a pull request for the limiter"), reply("The pull request is open. It adds a limit of 100 requests a minute for each API key."),
      end(140_000), block("note", { about: "other", pull: { number: 412 } }, { text: "Opened #412. To have Servo take it to the merge, run /auto-merge 412" }),
    ],
  },
  first: { session: "none", blocks: [], isFirst: true },
  nomodel: { session: "none", blocks: [], hasNoModel: true },
  /** One without a project. */
  chat: {
    session: "bucket", cost: 0.03e12, full: 3,
    blocks: [
      user("Token bucket or fixed window for a public API?"),
      reply("A token bucket. It lets a short burst through and still holds the rate over a minute.\n\nWith a fixed window, a caller can send twice the limit around the edge of a minute."),
      end(6_000),
    ],
  },
  refused: {
    session: "hooks",
    blocks: [
      user("Tell the owner of a webhook when we stop trying to deliver it."),
      block("failure", { cause: "invalid_key", provider: "anthropic", model: "claude-opus-5-6", hint: "Check the key, or set another one" }, { text: "Anthropic refused the key" }),
      block("turn_end", { reason: "error" }, {}),
    ],
  },
  diagrams: {
    session: "rate", cost: 2.1e11, full: 12,
    blocks: [user("How does a request go through the limiter? Draw it."), ...DIAGRAMS.map(([title, text]) => reply(`### ${title}\n\n\`\`\`mermaid\n${text}\n\`\`\``)), end(9_000)],
  },
  /** Finding text, and all of a long output. */
  reading: {
    session: "rate", cost: 1.84e12, full: 38,
    blocks: [
      ...RATE,
      thought(6200, "Two workers can read the same token before either of them takes it."),
      command("Run every test of the limits", "cargo test -p api --test limits", {
        ran: "failed", exit_code: 101, took_ms: 74_000,
        output: { bytes: TESTED.length, lines: tested.length - 1, more: true, saved: 7, start: `${tested.slice(0, 9).join("\n")}\n`, end: tested.slice(-15).join("\n") },
      }, { folds: false }),
      reply("One test fails, and it is right to. Two workers can take the last token of a bucket at the same moment, so a key gets 101 requests. I'll take the token and check the limit in one step."),
      command("Take a token in one step", "git diff src/ratelimit.rs", { took_ms: 200 }),
      command("Run every test of the limits again", "cargo test -p api --test limits", { took_ms: 71_000 }),
      reply("All of them pass now. Both workers go through the same bucket, and the one that comes second waits for the next token."),
      end(214_000, ago(0.1)),
    ],
  },
  thought: {
    session: "hooks", cost: 0.46e12, full: 12,
    blocks: [
      user("Tell the owner of a webhook when we stop trying to deliver it."),
      thought(12_400, "Where does the last attempt end?"),
      block("agent", { agent: "review", markdown: "" }, {
        folds: true, text: "Started the agent review",
        counts: {
          commands: 14, jobs: 1, questions: 1, skills: 1, memories: { loaded: 2 }, mcp_calls: 2, agents_started: 1,
        },
      }),
      reply("The last attempt now marks the delivery as given up and sends its owner a mail. It names the address, the five times we tried and the last answer we got."),
      end(91_000),
      user("Could one slow address hold up the others?"),
    ],
    later: [
      thought(21_700, SLOW),
      command("Read how the queue hands out deliveries", "sed -n 1,200p src/queue.rs", { took_ms: 300 }),
      command("Test it with a server that never answers", "cargo test slow_address", { took_ms: 12_000 }),
      reply("Yes, until now. 32 deliveries to an address that hangs filled every place for 30 seconds. Each server now gets at most four, so the others go out at once. I left the timeout as it was."),
      end(41_000),
    ],
  },
  working: {
    session: "rate", cost: 1.84e12, full: 38, isWorking: true,
    blocks: [
      ...RATE,
      command("Running the integration tests", "cargo test -p api --test limits", { ran: "running" }, { state: "live", folds: false, at: ago(0.7) }),
    ],
    queue: [{ id: "q1", text: "Then add it to the changelog", turn_id: "t" }],
  },
  files: {
    session: "hooks", cost: 0.12e12, full: 9,
    blocks: [
      user("Limit each key to 100 requests a minute, as in @requests.png, and tell the caller when to try again. See @src/ratelimit.rs and #398.", {
        attachments: [{ blob: "sha256:chart", media_type: "image/svg+xml", name: "requests.png" }],
        files: [{ path: "src/ratelimit.rs", lines: 19 }, { path: "#398", kind: "issue", state: "open", title: "One client can take all the workers" }],
      }),
      reply("Each key now gets 100 requests a minute. A call over the limit is answered with `429` and says in `Retry-After` how long to wait."),
      end(64_000),
    ],
  },
  named: {
    session: "hooks", cost: 0.12e12, full: 9,
    blocks: [
      user("Do it as &\"Rate limiter\" does, for #214 and #398, and <u>keep the header</u>.\n\n| Option | Good | Bad |\n|---|---|---|\n| Bucket | **Smooth**, as in @src/ratelimit.rs | One more map |\n| Window | Simple | Bursts at the edge |\n\nThen tell &\"Export invoices as CSV\". Begin with /add-endpoint, and let @test-writer look at @requests.png.", {
        skills: ["add-endpoint"], agents: ["test-writer"],
        files: [
          { path: "#214", kind: "pull_request", state: "open", title: "Limit requests for each API key" }, { path: "#398", kind: "issue", state: "open", title: "One client can take all the workers" },
          { path: "src/ratelimit.rs", lines: 19 }, { path: "requests.png" },
        ],
      }),
      reply("The bucket it is. I asked the other session what it does with the header."),
      end(64_000),
    ],
  },
  agents: {
    session: "rate", cost: 1.84e12, full: 38, isWorking: true, hasOthers: true,
    blocks: [...RATE, command("Running the integration tests", "cargo test -p api --test limits", { ran: "running" }, { state: "live", folds: false, at: ago(0.7) })],
  },
  "agent-asks": {
    session: "rate", cost: 1.84e12, full: 38, isWorking: true, hasOthers: true,
    blocks: [...RATE, block("permission", {
      line: "cargo add governor", permission_id: "p-g", call_id: "g1", agent: { id: "1", label: "Tests", dir: root("api") },
      items: [{ kind: "command", verdict: "ask", suggested: "cargo add *", cause: { type: "reviewer", reason: "this adds a dependency", flagged: 1 } as never }],
    }, { state: "live" })],
  },
  /** Several questions of the model, one with what its choices would look like. */
  questions: {
    session: "deps", cost: 0.42e12, full: 21, isWorking: true,
    blocks: [
      user("Store the orders somewhere that survives a restart."), command("Look at how they are kept", "rg orders src"),
      block("question", {
        question_id: "q_1", call_id: "c", question: "Which database?", title: "Database", steps: [
          { title: "Database", question: "Which database should the orders go to?", choices: ["SQLite", "PostgreSQL"], own_words: true, recommended: 0, details: ["One file beside the app, nothing to run.", "Needs a server, and takes writes from several machines."] },
          {
            title: "Table", question: "How should an order be stored?", choices: ["One row for each order", "One row for each item"], own_words: true, recommended: 1, first: 1,
            details: ["The items are JSON in it.", "Items can be counted and searched."],
            previews: ["```sql\ncreate table orders (\n  id integer primary key,\n  placed_at text not null,\n  items json not null\n);\n```", "```sql\ncreate table orders (\n  id integer primary key,\n  placed_at text not null\n);\n\ncreate table items (\n  order_id integer references orders (id),\n  sku text not null,\n  count integer not null\n);\n```"],
          },
          { title: "Naming", question: "What should the file be called?" },
        ],
      }, { state: "live" }),
    ],
  },
  /** A question in Markdown that is more than a line, with a diagram in it and in what its choices would look like. */
  written: {
    session: "deps", cost: 0.42e12, full: 21, isWorking: true,
    blocks: [
      user("Let people upload large files."), command("Look at how uploads work", "rg upload src"),
      block("question", {
        question_id: "q_1", call_id: "c", title: "Uploads", markdown: true, own_words: true, recommended: 1, first: 1,
        question: "Uploads go through the API today, and two things break with **large files**:\n\n- `POST /files` times out after 30 seconds\n- The API holds the whole file in memory\n\n```mermaid\nflowchart LR\n  Browser -->|file| API -->|file| Storage\n  API -->|row| Database\n```\n\nWhich way should an upload take?",
        choices: ["Through the API, in parts", "Straight to storage"],
        details: ["Keeps one way in, and `POST /files` checks each part.", "The API only signs a link, so **no file** passes through it."],
      }, { state: "live", text: "Which way should an upload take?" }),
    ],
  },
  /** Choices that are drawn, and a question of one line with marks in it. */
  drawn: {
    session: "deps", cost: 0.42e12, full: 21, isWorking: true,
    blocks: [
      user("Let people upload large files."),
      block("question", {
        question_id: "q_1", call_id: "c", title: "Retries", markdown: true, own_words: true, recommended: 0,
        question: "What should `upload()` do when a part fails?",
        choices: ["Try that part again", "Begin again"],
        details: ["At most three times.", "Simple, and slow for large files."],
        previews: ["```mermaid\nflowchart LR\n  Send --> Failed{Failed?}\n  Failed -->|yes| Send\n  Failed -->|no| Next\n```", "| Part | Sent |\n|---|---|\n| 1 | twice |\n| 2 | twice |\n\nAll parts are sent **again**."],
      }, { state: "live", text: "What should upload() do when a part fails?" }),
    ],
  },
  /** A question that the model goes on without. */
  later: {
    session: "deps", cost: 0.42e12, full: 21, isWorking: true,
    blocks: [
      user("Store the orders in SQLite."),
      block("question", { question_id: "q_2", call_id: "c", question: "What should the table be called?", title: "Naming", later: true }, { state: "live" }),
      reply("While you think about the name, I write the queries and the tests."),
    ],
  },
  /** For the browser, with a page that whoever draws it serves. */
  page: {
    session: "deps", cost: 0.62e12, full: 18,
    ports: [{ port: 5173, job: "npm run dev", pid: 7 }],
    sites: { project: ["staging.northwind.example", "docs.northwind.example"] },
    blocks: [
      user("Make the billing page easier to read, and open it so I can look."),
      thought(5200, "What is due comes first."),
      block("agent", { agent: "x", markdown: "" }, { folds: true, counts: { commands: 6, jobs: 1 }, text: "Ran 6 commands" }),
      reply("It’s open beside us. What is due comes first now, then every invoice in one table. I clicked through it and found no errors."),
      end(101_000),
    ],
  },
  /** Pictures that Servo shows: one alone, a before and an after, and two of different proportions. */
  shown: {
    session: "deps", cost: 0.31e12, full: 12,
    blocks: [
      user("How busy was the API yesterday? Show me a chart."),
      thought(1900, "The access log has it."),
      command("Count the requests of each hour", "python3 count.py logs/access.log"),
      command("Draw the chart", "python3 plot.py > chart.png"),
      block("pictures", { pictures: [shown("chart", 960, 528, "Requests each hour, from the access log")] }),
      reply("It was busiest at 16:00, with **970 requests**. Nights stay under 250, so that is the time for the import."),
      end(24_000),
      user("The pricing page looks broken. Fix it and show me before and after."),
      command("Let the cards share the width", "servo edit src/pricing.css"),
      block("pictures", { compare: true, pictures: [shown("before", 960, 528, "Before: the third plan is cut off"), shown("after", 960, 528, "After: all three share the width")] }),
      reply("The cards had a fixed width, so the third one left the page. They share the width now."),
      end(58_000),
      user("And on a phone?"),
      command("Take pictures on a phone and a laptop", "npx playwright screenshot localhost:5173/pricing"),
      block("pictures", { pictures: [shown("phone", 480, 960), shown("laptop", 960, 528, "On a laptop")] }),
      reply("The cards stand one under the other on a phone."),
      end(12_000),
    ],
  },
  /** Commands of the browser that gave pictures and a file. */
  pictures: {
    session: "deps", cost: 0.62e12, full: 18,
    blocks: [
      user("Look at the billing page in both themes, and get the invoices of 2026."),
      command("Look at the billing page", "browser picture", { pictures: [picture("a"), picture("b")] }, { counts: { commands: 1, pictures: 2 } }),
      command("Download the invoices", "browser click e31", {}, { counts: { commands: 1, downloads: 1 } }),
      reply("Both themes are readable. The invoices are in the session’s folder."),
      end(31_000),
    ],
  },
  /** A page wants to give a file. */
  gives: {
    session: "deps", cost: 0.62e12, full: 18, isWorking: true,
    ports: [{ port: 5173, job: "npm run dev", pid: 7 }],
    blocks: [
      user("Get the invoices of 2026 from staging and add them up."),
      block("grant", {
        grant_id: "g1",
        request: { type: "download", name: "invoices-2026.zip", size: 48e6, site: "staging.northwind.example", address: "https://staging.northwind.example/exports/invoices-2026.zip" },
      }, { state: "live" }),
    ],
  },
  /** One at work, to which a test tells what comes. */
  live: { session: "night", cost: 0.21e12, full: 9, isWorking: true, blocks: [] },
  thinking: {
    session: "rate", cost: 1.84e12, full: 38, isWorking: true,
    blocks: [...RATE, block("thought", { markdown: "**The tests**\n\nThe bucket has to be shared by all workers" }, { state: "live", at: ago(0.1) })],
  },
  question: {
    session: "rate", cost: 1.84e12, full: 38, isWorking: true,
    blocks: [
      ...RATE,
      block("question", {
        call_id: "c1", question_id: "q1", question: "Which limit should admins get?",
        title: "Their keys go through the same limiter.", own_words: true,
        choices: ["The same as everyone", "Ten times more", "No limit"],
      }, { state: "live" }),
    ],
  },
  asking: {
    session: "bill", cost: 3.12e12, full: 52, isWorking: true,
    blocks: [
      user("Export invoices as CSV from the billing page. Push it when the tests pass."),
      thought(6100, "Streaming keeps the memory flat."),
      block("agent", { agent: "x", markdown: "" }, { folds: true, counts: { commands: 11 }, text: "Ran 11 commands" }),
      reply("The export is finished and all 41 tests pass. It streams rows as they’re read, so a large account doesn’t have to fit in memory. The branch is ready to push."),
      ...asks("c1", "Push the export to main?", "git push origin csv-export:main", "billing", "git push *", "this changes main"),
    ],
  },
  long: {
    session: "bill", cost: 0.24e12, full: 9, isWorking: true,
    blocks: [
      user("Put the invoices from before 2026 into a folder for each year."),
      thought(4400, "A script that keeps a list can be taken back."),
      block("agent", { agent: "x", markdown: "" }, { folds: true, counts: { commands: 3 }, text: "Ran 3 commands" }),
      reply("There are 1,204 of them. I wrote a small script that moves each one and keeps a list, so it can be taken back."),
      ...asks("c1", "Move 1,204 invoices?", MOVE, "billing", "python3", "these files are not in Git"),
    ],
  },
  failed: {
    session: "night", cost: 0e12, full: 4,
    blocks: [
      user("Run the import and tell me if anything looks off."),
      block("warning", { hint: "Ask it to read the file in parts, or raise `limits.output` in the config of this project to keep more of it." }, {
        text: "The output of the command was cut",
      }),
      block("failure", { hint: "Nothing was sent. Your message is still here.", retryable: true }, { text: "OpenRouter refused the key" }),
    ],
  },
  markdown: {
    session: "hooks", cost: 0.46e12, full: 12,
    blocks: [user("Show me everything."), reply(MARKDOWN), end(3000)],
  },
  gfm: {
    session: "hooks", cost: 0.46e12, full: 12,
    blocks: [user("Show me everything."), reply(GFM), end(3000)],
  },
  /** What a reply can name, and long code, tables, and colors. */
  data: {
    session: "hooks", cost: 0.34e12, full: 11,
    blocks: [user("What does the gateway answer, and how is it deployed?"), reply(DATA), end(21_000), user("And how does the limiter decide?"), reply(MATH), end(12_000), user("Show me the change, and how to try it."), reply(PATCH), end(9_000), user("What went wrong last night?"), reply(TROUBLE), end(9_000), user("Draw the numbers."), reply(PAGES), end(9_000), user("And the calls?"), reply(CALLS), end(9_000)],
  },
  formats: {
    session: "hooks", cost: 0.34e12, full: 11,
    blocks: [user("How does a call get to an invoice?"), reply(GRAPHS), end(21_000), user("What does the gateway need to start?"), reply(KEYS), end(12_000), user("Show me the files."), reply(FORMATS), end(9_000), user("And the paper?"), reply(PAPERS), end(9_000), user("And other languages?"), reply(LANGUAGES), end(9_000)],
  },
  names: {
    session: "hooks", cost: 0.34e12, full: 11,
    blocks: [
      user("Where is the limit now, and what did you change for it?"),
      reply(`The limiter is in \`src/limit.rs:12-28\`, and the router calls it in \`src/router.rs:20\`. A caller over the limit gets its answer from \`Reject::too_many\`, which [the guide on limits](docs/guides/limits.md) explains.

I committed it as \`e07b31d\` on \`given-up\`, right after 1c9c4a4. \`webhook-retries\` and \`csv-export\` don’t touch these files. The tests are in tests/limits.rs, and \`src/queue.rs\` is not there any more.

\`\`\`rust src/limit.rs
${LIMIT.trimEnd()}
\`\`\``), end(21_000),
      user("How do the routes compare, and which colors does the new page use?"),
      reply(`\`/invoices\` is the busiest by far:

| Route | Requests | Slowest | Who calls it |
| --- | ---: | ---: | --- |
| \`/customers\` | 9,310 | 1.2 s | The website |
| \`/invoices\` | 41,200 | 840 ms | Billing |
| \`/webhooks\` | 870 | 96 ms | The worker |
| \`/keys\` | 12,045 | 110 ms | The website |

The page has three colors: \`#46a3e3\` for links, \`#e5484d\` for errors, and \`rgba(70, 163, 227, 0.35)\` behind what is selected.

\`\`\`toml title="Cargo.toml"
[package]
name = "api"
version = "1.4.0"
\`\`\``), end(9000),
    ],
  },
  /** A message of the owner with every style of the message field. */
  said: {
    session: "hooks", cost: 0.46e12, full: 12,
    blocks: [user(SAID), reply("Each key now has its own bucket."), end(3000)],
  },
  /** Links to pull requests, in sentences and alone. */
  links: {
    session: "hooks", cost: 0.21e12, full: 9,
    blocks: [
      user(`Does this one have to go in before mine? ${PULL}409`),
      reply(`No, the two don’t touch the same files. ${PULL}409 only waits for your review.\n\nYours is up as a draft:\n${PULL}412`), end(14_000),
      user("What else is open, and what went in this week?"),
      reply(`Two more are open, and one went in:\n\n- ${PULL}405\n- https://github.com/acme/website/pull/88\n- ${PULL}401\n\nOne is of a project that isn’t here, https://github.com/acme/tools/pull/12, and [this one](${PULL}407) reads the settings. Opened #407: ${PULL}407`), end(8000),
    ],
  },
  /** Each kind of line that Servo says of the session. */
  /** Code in several languages, in the colors of the terminal. */
  code: {
    session: "hooks", cost: 0.46e12, full: 12,
    blocks: [
      user("The same small job in four languages, please"), reply("### Python\n\n```python\nnums = [1, 2, 3, 4, 5, 6]\ntotal = sum(n for n in nums if n % 2 == 0)\nprint(f\"Sum of evens: {total}\")\n```\n\n### JavaScript\n\n```javascript\nconst nums = [1, 2, 3, 4, 5, 6];\nconst total = nums.filter(n => n % 2 === 0).reduce((a, b) => a + b, 0);\nconsole.log(`Sum of evens: ${total}`);\n```\n\n### Java\n\n```java\npublic class Main {\n    public static void main(String[] args) {\n        for (int i = 0; i < 3; i++) {\n            System.out.println(\"Hello, world!\");\n        }\n    }\n}\n```\n\n### Rust\n\n```rust\nfn main() {\n    println!(\"Hello, world!\");\n    for i in 0..3 {\n        println!(\"{}\", i);\n    }\n}\n```"), end(3000),
    ],
  },
  notes: {
    session: "hooks", cost: 0.46e12, full: 12,
    blocks: [
      user("Which of these does the queue need?"), reply("Both. The table comes first:\n\n```sql\ncreate table orders (\n  id integer primary key,\n  placed_at text not null\n);\n```\n\nThen start it with `make queue`."), end(3000),
      ...([
        ["name", "Renamed to Workflow Testing"], ["model", "Model: anthropic/claude-opus-5"], ["effort", "Effort: high"], ["mode", "Permission mode: auto"],
        ["budget", "Budget: $5.00"], ["compaction", "Compacted 42 messages into a summary"], ["permission", "Allowed for this session: cargo test"],
        ["goal", "The goal is reached"], ["job", "1 background job completed"], ["session", "Started session 01k2"], ["other", "Nothing to undo"],
      ] as const).map(([about, text]) => block("note", { about }, { text })),
    ],
  },
  trust: {
    session: "login", blocks: [],
    needs: { kind: "trust", root: root("api"), digest: "d", files: [".servo/config.json"], keys: ["hooks"] } as unknown as Servo.Need,
  },
  loading: { session: "hooks", blocks: [], isSilent: true },
  /** As many turns as a session of a day has, for scrolling. */
  huge: {
    session: "hooks", cost: 0.46e12, full: 12,
    blocks: Array.from({ length: 150 }, (_, n) => [
      user(`Question ${n + 1}: could one slow address hold up the others?`),
      thought(2000 + n, SLOW), command("Read the queue", "sed -n 1,200p src/queue.rs"),
      reply(n % 3 ? SLOW : MARKDOWN), end(41_000),
    ]).flat(),
  },
};

const EFFORTS = ["low", "medium", "high", "xhigh", "max"];
const claude = (id: string, name: string, input: number, output: number): Servo.OfferedModel => ({
  id, display_name: name, context_window: 1e6, efforts: EFFORTS, effort: "high", featured: true,
  inputs: ["text", "image", "pdf"],
  price: { input_micros: input * 1e6, output_micros: output * 1e6, conversation_micros: input * 1.25 * 120_000 },
});
export const MODELS: Servo.ModelOffers = {
  conversation_tokens: 120_000, current: "anthropic/claude-opus-5-6", default: "anthropic/claude-opus-5-6",
  providers: [
    {
      name: "anthropic", display_name: "Anthropic", state: { is: "listed" },
      models: [
        claude("claude-opus-5-6", "Opus 5.6", 4, 20), claude("claude-sonnet-5-6", "Sonnet 5.6", 2, 10),
        claude("claude-haiku-5-5", "Haiku 5.5", 0.1, 0.5),
      ],
    },
    {
      name: "ollama", display_name: "Ollama", state: { is: "listed" },
      models: [{
        id: "qwen3-coder", display_name: "Qwen3 Coder", context_window: 262_144, efforts: [], featured: true,
        inputs: ["text"], price: { input_micros: 0, output_micros: 0, conversation_micros: 0 },
      }],
    },
  ],
};

// The first start

const provider = (name: string, title: string, more: Partial<Servo.ProviderChoice> = {}): Servo.ProviderChoice => ({
  name, title, preset: name, base_url: `https://api.${name}.com/v1`, key_env: [`${name.toUpperCase()}_API_KEY`], ...more,
});
export const CHOICES: Servo.ProviderChoices = {
  keeps_keys: true,
  providers: [
    provider("anthropic", "Anthropic", { key_env_set: ["ANTHROPIC_API_KEY"] }),
    provider("openai", "OpenAI"), provider("google", "Google"), provider("openrouter", "OpenRouter"),
    provider("ollama", "Ollama", { local: true, running: true, key_env: [], base_url: "http://localhost:11434/v1" }),
    provider("xai", "xAI"), provider("mistral", "Mistral"), provider("deepseek", "DeepSeek"),
    provider("moonshot", "Moonshot AI"), provider("zai", "Z.ai"), provider("zai-coding", "Z.ai Coding Plan"),
    provider("groq", "Groq"), provider("typesafe", "TypeSafe"),
    provider("acme", "Acme AI", { preset: null, untested: true, api: "chat_completions", base_url: "https://${ACME_REGION}.acme.example/v1", key_env: ["ACME_REGION", "ACME_KEY"] }),
  ],
};
export const CONFIGURED: Servo.ProviderList = {
  needs_setup: false,
  providers: [{ name: "anthropic", title: "Anthropic", preset: "anthropic", api: "messages", key: "from ANTHROPIC_API_KEY, set" }],
};
export const TRUST: Servo.TrustNeed = {
  root: root("api"), digest: "d", opens_without: false, keys: ["model", "hooks.handlers"],
  files: [".servo.json", ".mcp.json", ".servo/skills/release-notes/SKILL.md", ".servo/skills/review/SKILL.md", ".servo/agents/reviewer.md"],
};
const price = (input: number, output: number) => ({ input_micros: input * 1e6, output_micros: output * 1e6, conversation_micros: 0 });
export const REVIEWERS: Servo.ReviewerChoices = {
  keeps_keys: true, sandboxed: true,
  choices: [
    { model: "anthropic/claude-haiku-5-5", title: "Haiku 5.5", provider: "Anthropic", fallback: true, price: price(0.1, 0.5), receives: ["Anthropic"] },
    { model: "anthropic/claude-opus-5-6", title: "Opus 5.6", provider: "Anthropic", price: price(4, 20), receives: ["Anthropic"] },
    {
      model: "typesafe/jev-1.16", title: "Jev 1.16", provider: "TypeSafe", decides: true, price: price(0.04, 0.1), receives: ["TypeSafe"],
      new_to: ["TypeSafe"], setup: provider("typesafe", "TypeSafe"),
    },
  ],
};

const slash = (name: string, kind?: string, summary = ""): Servo.SlashState => ({
  name, summary, usage: "", cancellable: false, echoed: true, ...(kind ? { kind } : {}),
});
export const COMMANDS: Servo.SlashState[] = [
  ...(
    "agents auto-merge automation branch btw changelog compact config copy cost diff effort fork github goal handoff inspect jobs "
    + "mcp memory model new permissions plan plugin provider reload rename sandbox storage undo usage widgets workflows worktree"
  ).split(" ").map((it) => slash(it)),
  slash("create-pr", "Skill", "Open a pull request with a short summary"),
  slash("deploy-docs", "Skill", "Put the docs of a version online"),
  slash("release-notes", "Skill", "Write the notes from what was merged"),
  slash("experiment-loop", "Workflow", "Try changes one by one and keep what helps"),
  slash("improve", "Workflow", "Improve a file until its score is high enough"),
  slash("linear:triage", "MCP prompt", "Sort new issues and find duplicates"),
];
