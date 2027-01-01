import type * as Servo from "servo-protocol";
import { type Scene, block, command, reply, user } from "./scene-data";

/** The plan of the scenes, as it waits, as it is worked on, and as it changes. */

const TITLE = "Keep sessions in SQLite";
const task = (number: string, words: string, more: Partial<Servo.PlanTask> = {}): Servo.PlanItem & { type: "task" } => ({ type: "task", number, words, ...more });
const tasks = (states: Servo.TaskState[]): Servo.PlanItem[] => {
  const is = (n: number) => ({ state: states[n] ?? "open" });
  return [
    task("1", "Add the store", {
      ...(states.length > 2 ? { state: "done" } : {}),
      below: [
        { type: "any_order", tasks: [task("1.1", "Write the schema in `src/store/schema.sql`", is(0)), task("1.2", "Create 2,000 sample sessions", is(1))] },
        task("1.3", "Add a migration that can run twice", is(2)),
      ],
    }),
    task("2", "Write sessions to **both** stores", {
      below: [task("2.1", "Write to SQLite after the JSON file", is(3)), task("2.2", "Report when the two differ", { ...is(4), ...(states[4] === "failed" ? { why: "12 of 2,000 sessions differ" } : {}) })],
    }),
    task("3", "Read from SQLite", is(5)),
    task("4", "Remove the old files", is(6)),
  ];
};
const facts = (state: Servo.PlanState, states: Servo.TaskState[] = [], more: Partial<Servo.PlanFacts> = {}): Servo.PlanFacts => {
  const count = (is: Servo.TaskState) => states.filter((it) => it === is).length;
  return { id: 1, state, title: TITLE, enforced: true, tasks: tasks(states), total: 7, done: count("done"), failed: count("failed"), files: ["startup.png", "timings.md"], ...more };
};

const START = `Sessions are one JSON file each. Listing 2,000 of them opens every file and takes **1.4 seconds**, and \`shop ls\` does that on each start.

## What changes

Sessions go into one database, \`~/.shop/sessions.db\`, with two tables:

\`\`\`mermaid
erDiagram
  sessions ||--o{ messages : has
  sessions {
    text id PK
    integer updated_at
  }
  messages {
    text session_id FK
    integer position
  }
\`\`\`

- A list reads one row for each session and opens no file.
- Messages keep their order in \`position\`, so nothing sorts by time.

## Why not an index beside the files

It would be as fast. But it goes stale when another program writes a file directly. The [measurements](timings.md) have both.

![How long it takes to start](startup.png)`;
const ROLLED = `## How it is rolled out

| Release | Writes to | Reads from |
|---|---|---|
| 1.8 | Both | JSON files |
| 1.9 | Both | SQLite |
| 1.10 | SQLite | SQLite |

\`\`\`rust
fn save(session: &Session) -> Result<()> {
    files::write(session)?;
    db::upsert(session)
}
\`\`\``;
const TIMES = `# Measurements

2,000 sessions with 40 messages each, on an M2 Air.

| Store | First run | Later runs |
|---|---|---|
| JSON files, today | 1.4 s | 1.1 s |
| SQLite | 14 ms | 9 ms |`;

const tabs = (list: Servo.PlanItem[], note: string, warns: string, before: Servo.ReviewPart[] = [], after: Servo.ReviewPart[] = []): Servo.ReviewTab[] => [
  {
    name: "Plan", parts: [
      { type: "markdown", text: `# ${TITLE}` }, ...before, { type: "label", text: "Tasks", note, warns }, { type: "tasks", tasks: list }, { type: "rule" },
      { type: "markdown", text: START }, ...after, { type: "markdown", text: ROLLED },
    ],
  },
  { name: "Tasks", note, warns, parts: [{ type: "tasks", tasks: list }] },
  { name: "startup.png", parts: [{ type: "picture", name: "startup.png", path: "/Users/sam/.servo/sessions/deps/plan/1/startup.png", width: 640, height: 352, bytes: 48_213 }] },
  { name: "timings.md", parts: [{ type: "markdown", text: TIMES }] },
];

const APPROVE: Servo.ReviewChoice = {
  id: "approve", label: "Approve", says: "Servo starts with the first task.",
  with_notes: { label: "Approve with notes", says: "Servo reads your notes, then starts with the first task." },
};
const BACK: Servo.ReviewChoice = { id: "send_back", label: "Send back with notes", says: "Write in the notes what to change.", needs_notes: true };
const review: Servo.QuestionReview = {
  hint: "Type while you read. Servo gets this with your answer.", wanted: "What should Servo change?", tabs: tabs(tasks([]), "7", ""),
  answers: [
    APPROVE,
    {
      id: "hand_off", label: "Approve and hand off", says: "A new session starts with the plan, its files, and nothing else. It runs on {model}.", then: "/plan hand-off",
      more: { label: "Model", title: "Hand off to a new session", asks: "Which model works on it?", fields: [{ id: "model", label: "Model", value: "claude-opus-5-6  high", choices: ["claude-opus-5-6  high", "claude-sonnet-5-6  medium"] }] },
    },
    {
      id: "goal", label: "Approve and run as a goal", says: "Servo goes on until every task is done, for at most ${cost} and {turns} turns{check}.",
      more: {
        label: "Check and limits", title: "Run as a goal",
        fields: [{ id: "check", label: "Check", value: "", hint: "A command that has to pass, such as cargo test", said: ", and until your check passes" }, { id: "cost", label: "Cost in $", value: "10" }, { id: "turns", label: "Turns", value: "50" }],
      },
    },
    BACK, { id: "cancel", label: "Cancel the plan", says: "Servo stops here and waits for you." },
  ],
};

const changed = tasks(["done", "done", "done", "done", "failed"]);
const added = task("5", "Convert the old times to UTC", { change: "new", below: [task("5.1", "Take the zone from the first message of each session"), task("5.2", "List the files that have none")] });
changed.splice(2, 0, added);
(changed[4] as Servo.PlanTask).change = "removed";
const change: Servo.QuestionReview = {
  hint: review.hint!, wanted: review.wanted!,
  tabs: tabs(changed, "4 of 8,", "1 failed", [{ type: "said", title: "Why it changed", text: "The old files have times without a zone. They have to be converted before anything reads from SQLite." }], [
    { type: "markdown", change: "new", text: "## Old times\n\nFiles from before 1.4 have no time zone, so it is taken from the first message." },
    { type: "markdown", change: "removed", text: "The old files are removed in 1.10." },
  ]),
  answers: [APPROVE, BACK, { id: "keep", label: "Keep the old plan", says: "Servo goes on with the tasks that were left." }],
};

/** What `/plan` shows while the plan is worked on. */
const WORKED: Servo.TaskState[] = ["done", "done", "done", "done", "failed"];
export const planPage: Servo.ShowPage = {
  page_id: 90, title: `Plan › ${TITLE}`, open: true,
  content: { type: "review", review: { hint: "Type what to change. Servo goes on working.", tabs: tabs(tasks(WORKED), "4 of 7,", "1 failed") } },
};

const note = (plan: Servo.PlanNote, text: string) => block("note", { about: "plan", plan }, { text });
const BEGAN = [
  user("Listing sessions is slow. Can we fix that?"),
  note("mode", "Plan mode: Creating a plan with tasks for you to review before making any changes"),
  command("Look at how sessions are stored", "rg -n 'read_dir' src/store"),
  note("proposed", `Plan ${TITLE}  7 tasks, 2 files`),
];
const asks = (of: Servo.QuestionReview, about: string) =>
  block("question", { question_id: "q_plan", call_id: "", question: "What should Servo do with the plan?", choices: [], page: { about, path: ["Plan"], sections: [], review: of } }, { state: "live" });

const at = { session: "deps", cost: 0.84e12, full: 31 };
export const PLANS = {
  /** A plan that waits for an answer. */
  plan: { ...at, plan: facts("waiting"), blocks: [...BEGAN, asks(review, TITLE)] },
  /** The same, once the owner put it aside. */
  "plan-later": { ...at, plan: facts("waiting"), blocks: BEGAN },
  "plan-works": {
    ...at, isWorking: true, plan: facts("working", WORKED),
    blocks: [
      ...BEGAN, note("approved", "Plan approved with notes\nKeep the old files for a month."), command("Write the schema", "cargo test store"), note("task_done", "Task: Write the schema in `src/store/schema.sql`  1 of 7"),
      note("task_failed", "Task: Report when the two differ  12 of 2,000 sessions differ"), reply("Some old files have no time zone. I look at them before anything reads from the database."),
    ],
  },
  "plan-changes": { ...at, plan: facts("waiting", WORKED, { changed: true }), blocks: [...BEGAN, note("approved", "Plan approved"), note("proposed", `Changed plan ${TITLE}  1 new, 1 removed`), asks(change, TITLE)] },
  "plan-over": { ...at, blocks: [...BEGAN, note("approved", "Plan approved"), reply("Listing 2,000 sessions takes 9 ms now."), note("completed", "Plan completed  7 tasks")] },
} satisfies Record<string, Scene>;
