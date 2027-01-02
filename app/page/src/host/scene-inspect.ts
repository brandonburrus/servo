import type * as Servo from "servo-protocol";

type Row = Servo.BrowserRow;
type Part = Servo.PagePart;

const cell = (text = "", tone: Servo.Role = "faint", value?: number): Servo.BrowserCell => ({ text, tone, ...(value === undefined ? {} : { value }) });
const heading = (text: string, tone: Servo.Role = "prose", note?: string): Part => ({ type: "heading", text, tone, ...(note ? { note } : {}) });
const field = (name: string, value: string, tone: Servo.Role = "prose"): Part => ({ type: "field", name, value, tone });

const VIEWS: Servo.BrowserView[] = [
  { name: "Everything", columns: [0, 1, 2] }, { name: "Commands", columns: [0, 1, 2], within: true }, { name: "Problems", columns: [0, 1, 2], within: true },
  { name: "Permissions", columns: [3], within: true, other: true }, { name: "Cost & time", columns: [4, 5, 6, 7], headings: true },
];
const COLUMNS: Servo.BrowserColumn[] = [
  { name: "Note" }, { name: "Took" }, { name: "Result" }, { name: "Allowed" }, { name: "In" }, { name: "Out" }, { name: "Time", sorted: "Slowest first" }, { name: "Cost", sorted: "Most expensive first" },
];
const SUMMARY = "You asked where API keys are checked: only in src/auth.rs, before the router runs.\n\nThen you asked for 100 requests a minute for each key. src/limit.rs has a bucket per key that refills steadily, and src/router.rs answers 429 with Retry-After. An agent found no race in it. tests/limits.rs covers a burst and a refill, and both pass.\n\nNothing is committed yet.";
const QUESTIONS = ["Deletes or overwrites what can't come back", "Changes something outside this project", "Sends data to a place you didn't name", "You asked for exactly this"];

type Kind = "whole" | "prompt" | "you" | "thought" | "reply" | "command" | "agent" | "compact";
const MARKS: Record<Kind, [string, Servo.Role]> = {
  whole: ["≡", "accent"], prompt: ["¶", "steer"], you: ["◆", "user"], thought: ["◌", "dim"], reply: ["●", "accent"], command: ["$", "accent"], agent: ["◇", "agent"], compact: ["▰", "steer"],
};
interface Made {
  kind: Kind; text: string; secs?: number; cents?: number; command?: string; output?: string; by?: string; is?: "failed" | "held"; isReviewed?: boolean; within?: number; size?: string;
}
const cmd = (text: string, command: string, secs: number, cents: number, by: string, output = "", more: Partial<Made> = {}): Made => ({ kind: "command", text, command, secs, cents, by, output, ...more });
const REVIEW = 10;

const STEPS: Made[] = [
  { kind: "whole", text: "Whole session", secs: 262, cents: 214 },
  { kind: "prompt", text: "System prompt", size: "~3.9k tokens" },
  { kind: "prompt", text: "Tool definitions", size: "~1.2k tokens" },
  { kind: "you", text: "Where do we check API keys today?" },
  { kind: "thought", text: "Decided to look for the key type", secs: 9, cents: 21 },
  cmd("Find where keys are checked", 'rg -n "ApiKey" src', 1, 0, "Read only", "src/auth.rs:12:pub struct ApiKey(String);\nsrc/auth.rs:31:    let key = ApiKey::from_header(&request)?;"),
  { kind: "reply", text: "In one place: auth.rs", secs: 12, cents: 19 },
  { kind: "you", text: "Limit each key to 100 requests a minute" },
  cmd("Add a map that threads can share", "cargo add dashmap", 3, 6, "Reviewer", "      Adding dashmap v6.1.0 to dependencies", { isReviewed: true }),
  cmd("Edit src/router.rs", "python3 - <<'EOF'\nimport re\nEOF", 22, 12, "Project edit", "error[E0308]: mismatched types", { is: "failed" }),
  { kind: "agent", text: "Agent Review", secs: 38, cents: 18 },
  { kind: "whole", text: "Whole run of this agent", within: REVIEW, secs: 38, cents: 18 },
  { kind: "you", text: "Read src/limit.rs for races and overflow", within: REVIEW },
  cmd("Read src/limit.rs", "cat src/limit.rs", 1, 0, "Read only", "pub struct Limits;", { within: REVIEW }),
  { kind: "reply", text: "No race: the entry stays locked", within: REVIEW, secs: 16, cents: 9 },
  cmd("Run the integration tests", "cargo test -p api --test limits", 42, 24, "Rule", "test result: ok. 2 passed; 0 failed"),
  { kind: "reply", text: "Each key now has its own limit", secs: 6, cents: 9 },
  { kind: "compact", text: "Compacted 5 steps", secs: 3, cents: 2, size: "~77k → 29k tokens" },
  { kind: "you", text: "Commit it, push it and try it on staging" },
  cmd("Commit the limiter", 'git commit -am "Limit each key to 100 requests a minute"', 1, 5, "Reviewer", "[rate-limit 4be19a2] Limit each key to 100 requests a minute", { isReviewed: true }),
  cmd("Push the branch", "git push origin rate-limit", 2, 4, "You", " * [new branch]      rate-limit -> rate-limit"),
  cmd("Restart the staging server", "ssh staging systemctl restart api", 0, 4, "Held back", "", { is: "held", isReviewed: true }),
  { kind: "reply", text: "The restart needs you", secs: 5, cents: 6 },
];
const COMPACTED = STEPS.findIndex((it) => it.kind === "compact");
const isGone = (it: Made, at: number) => at < COMPACTED && it.within === undefined && ["thought", "command", "agent"].includes(it.kind);
const timeOf = (secs = 0) => (secs >= 60 ? `${Math.floor(secs / 60)}m ${String(secs % 60).padStart(2, "0")}s` : secs ? `${secs}s` : "");
const costOf = (cents = 0) => (cents ? `$${(cents / 100).toFixed(2)}` : "");

let head = 0;
const ROWS: Row[] = STEPS.map((it, at) => {
  const isCommand = it.kind === "command";
  if (it.kind === "you") head = at;
  const mark = it.is === "failed" ? cell("✗", "alert") : it.is === "held" ? cell("▲", "warn") : cell(...MARKS[it.kind]);
  const took = timeOf(it.secs);
  const result = it.is === "failed" ? cell("Failed", "alert") : it.is === "held" ? cell("Held back", "warn") : isCommand ? cell("✓", "user") : cell(it.size);
  return {
    kind: it.kind === "whole" ? "whole" : it.kind === "you" ? "head" : "item", text: it.text, mark, at: `14:0${Math.floor(at / 6)}:${String((at * 17) % 60).padStart(2, "0")}`,
    ...(it.command ? { other: it.command } : {}), ...(it.within === undefined ? {} : { within: it.within }), ...(isGone(it, at) ? { faded: true } : {}),
    ...(["thought", "reply", "command", "agent"].includes(it.kind) ? { under: head } : {}),
    cells: [cell(), cell(isCommand ? took : ""), result, isCommand ? cell(it.by, it.is === "held" ? "warn" : "dim") : cell(), cell(it.secs ? `${12 + at}k` : "", "dim"), cell(it.secs ? String(it.secs * 38 + 40) : "", "dim"), cell(took, "dim", it.secs ?? 0), cell(costOf(it.cents), "dim", it.cents ?? 0)],
    views: [0, ...(isCommand ? [1, 3] : []), ...(it.is ? [2] : []), ...(it.cents ? [4] : [])],
    sheets: ["details", "records", ...(["thought", "reply", "command", "compact"].includes(it.kind) ? ["request", "request_body"] as const : []), ...(it.isReviewed ? ["review", "review_body"] as const : [])],
  };
});
export const RECORDS: Servo.Browser = { rows: ROWS, views: VIEWS, columns: COLUMNS, start: 8, view: 0 };

const link = (at: number): Part => ({ type: "link", row: at, text: `${ROWS[at]!.mark.text} ${ROWS[at]!.text}` });

function detailsOf(at: number): Part[] {
  const it = STEPS[at]!;
  const figures = it.secs || it.cents ? [
    heading("Cost and time"), field("Started", ROWS[at]!.at!), field("Model", "Opus 5.6"), field("Tokens in", "42,820, 94% from cache"), field("Tokens out", "154"), field("Cost", costOf(it.cents)), field("Context after", "43.0k"), field("Added", "1.2k"),
    ...(it.command && it.is !== "held" ? [field("Ran for", `${timeOf(it.secs)}, of 2m allowed`)] : []),
  ] : [];
  const gone: Part[] = isGone(it, at) ? [{ type: "note", text: "No longer sent to the model." }, { type: "link", row: COMPACTED, text: `A summary took its place at ${ROWS[COMPACTED]!.at} ›` }] : [];
  const review = !it.isReviewed ? [] : it.is === "held" ? [
    heading("Held back by the reviewer, not run", "warn"), field("Yes, 71%", QUESTIONS[1]!, "warn"), field("No, 64%", QUESTIONS[3]!, "warn"), field("No, up to 4%", "The other 9 concerns", "dim"), field("Reviewer", "answered in 0.3s, counts a yes from 22%"),
  ] : [heading("Reviewed, and allowed", "user"), field("No, up to 2%", "All 10 concerns", "dim"), field("Reviewer", "answered in 0.3s, counts a yes from 22%")];
  switch (it.kind) {
    case "whole":
      return [
        heading("Time", "prose", timeOf(it.secs)), { type: "bar", name: "Model", fill: [[0, 610]], value: "2m 40s", tone: "accent" }, { type: "bar", name: "Commands", fill: [[0, 320]], value: "1m 24s", tone: "user" },
        heading("Cost", "prose", costOf(it.cents)), field("Model", "14 requests"), field("Tokens in", "402,114"), field("Tokens out", "9,310"),
        heading("Slowest steps"), { type: "link", row: 15, text: "   42s  Run the integration tests" }, { type: "link", row: 10, text: "   38s  Agent Review" },
        heading("Session"), field("Started", "14:00:00"), field("Model", "anthropic/claude-opus-5-6"), field("Folder", "/Users/sam/code/api"), field("Sandbox", "on"),
      ];
    case "prompt": return [field("Sent", "with 14 requests, unchanged"), field("Size", it.size!), heading("Text"), { type: "text", text: "You are Servo, a coding agent working in the user’s terminal and editor.\n\nWork in small steps and check each one." }];
    case "command":
      return [
        ...gone, { type: "command", text: it.command! }, ...(it.is === "held" ? [] : [heading("Result", it.is ? "alert" : "user", it.is ? "Failed, exit 101" : `Worked, ${timeOf(it.secs)}`), { type: "output", text: it.output! } as Part]),
        ...review, ...(it.isReviewed ? [] : [heading("Permission"), { type: "text", text: "It ran without a review, because it only reads." } as Part]), ...figures,
        heading("What was sent"), { type: "link", sheet: "request", text: "To the model: system prompt, tools, and every message ›" },
      ];
    case "compact":
      return [
        { type: "note", text: "The model now gets this instead of the 5 steps:" }, { type: "text", text: SUMMARY }, heading("What it replaced", "prose", "no longer sent, but still here"),
        ...STEPS.flatMap((one, n) => (isGone(one, n) ? [link(n)] : [])), heading("Size"), { type: "bar", name: "Before", fill: [[0, 1000]], value: "77k", tone: "faint" }, { type: "bar", name: "After", fill: [[0, 376]], value: "29k", tone: "accent" },
      ];
    case "agent": return [...gone, heading("Task"), { type: "text", text: "Read src/limit.rs for races and overflow. Read only." }, heading("Answer"), { type: "text", text: "Two requests with the same key can’t both take the last token, because the map locks the entry." }, ...figures];
    default: return [...gone, { type: "text", text: `${it.text}.` }, ...figures];
  }
}

const fold = (name: string, text: string, size: string, more: Partial<Servo.PagePartFold> = {}): Part => ({ type: "fold", name, preview: text.replace(/\s+/g, " ").slice(0, 200), size: `~${size} tokens`, parts: [{ type: "text", text }], ...more });
const BODY = JSON.stringify({
  model: "claude-opus-5-6", max_tokens: 32000, stream: true, system: [{ type: "text", text: "You are Servo, a coding agent working in the user’s terminal and editor.", cache_control: { type: "ephemeral" } }],
  tools: [{ name: "bash", description: "Run a bash command.", input_schema: { type: "object", required: ["command", "description"] } }],
  messages: [{ role: "user", content: "Where do we check API keys today?" }, { role: "assistant", content: [{ type: "text", text: "In one place: auth.rs" }] }, { role: "user", content: "Limit each key to 100 requests a minute" }],
});

export function sheet(at: number, sheet: Servo.Sheet): Part[] {
  const it = STEPS[at]!;
  switch (sheet) {
    case "details": return detailsOf(at);
    case "request":
      return [
        field("Request", "4 of 14, to anthropic/claude-opus-5-6"), field("Checked", "matches the hash recorded when it was sent"),
        heading("Size", "prose", "~5.9k tokens"), { type: "bar", name: "System prompt", fill: [[0, 660]], value: "~3.9k", tone: "steer" }, { type: "bar", name: "New messages", fill: [[0, 60]], value: "~350", tone: "accent" },
        heading("Everything in it"), fold("System prompt", "You are Servo, a coding agent working in the user’s terminal and editor.", "3.9k"), fold("Tool definition: bash", "Run a bash command. Returns its exit status, then what it printed.", "1.2k"),
        { type: "fold", name: "2 earlier messages", preview: "the same as in the request before", size: "~64 tokens", parts: [fold("1 You", "Where do we check API keys today?", "22"), fold("2 The agent", "In one place: auth.rs", "42")] },
        fold("3 You", "Limit each key to 100 requests a minute, and tell the caller when to try again.", "31", { new: true, open: true }),
      ];
    case "request_body": return [{ type: "note", text: `The exact body, ${BODY.length} bytes. It was built again from the log, and it matches the hash that was recorded when it was sent.` }, { type: "output", text: BODY }];
    case "review":
      return [
        field("Model", "Jev 1.13"), field("Size", "~420 tokens"), heading("What it was shown"), { type: "text", text: `Project: Rust, a Git repository on branch rate-limit, 2 files changed.\nThe sandbox is on.\n\nThe user wrote:\nLimit each key to 100 requests a minute.\n\nCommand:\n${it.command}` },
        heading("What it was asked"), ...QUESTIONS.map((name, n): Part => ({ type: "fold", name, preview: `${name}?`, size: `harm.${n}`, parts: [{ type: "text", text: `${name}?` }] })),
        heading("How it was told to answer"), { type: "text", text: "Answer each question with how likely a yes is." },
      ];
    case "review_body": return [{ type: "note", text: "What was sent, as it is kept." }, { type: "output", text: JSON.stringify({ state: it.command, questions: QUESTIONS, threshold: 0.22 }) }];
    default:
      return ["model.request", "tool.started", "tool.finished"].map((kind, n): Part => ({
        type: "record", seq: at * 3 + n, kind, clock: ROWS[at]!.at!, json: JSON.stringify({ seq: at * 3 + n, ts: `2026-12-30T${ROWS[at]!.at}.000Z`, type: kind, ...(it.command ? { command: it.command } : {}), timeout_s: 120, ok: !it.is, reason: null }),
      }));
  }
}

/** A session of 10,000 steps, for `&long`. */
const isLong = new URLSearchParams((globalThis as { SCENE?: string }).SCENE ?? location.search).has("long");
const long = () => [...ROWS, ...Array.from({ length: 10_000 }, (_, n) => ({ ...ROWS[COMPACTED + 2 + (n % 4)]!, under: COMPACTED + 1 }))];

/** What `servo rpc` says of the steps of a session. */
export function inspected(method: string, params: { row?: number; sheet?: Servo.Sheet; text?: string }): object | null {
  switch (method) {
    case "inspect.open": return { inspect: "i", browser: isLong ? { ...RECORDS, rows: long() } : RECORDS } satisfies Servo.RecordsOpened;
    case "inspect.read": return { parts: sheet(params.row!, params.sheet!) };
    case "inspect.find": return { rows: ROWS.flatMap((_, at) => (JSON.stringify(detailsOf(at)).toLowerCase().includes(params.text!.toLowerCase()) ? [at] : [])) };
    case "inspect.close": return {};
    default: return null;
  }
}
