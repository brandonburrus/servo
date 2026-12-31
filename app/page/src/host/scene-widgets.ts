import type * as Servo from "servo-protocol";

/** The widgets of the design, for the scenes. `?widgets=` names what is shown: `line`, `places`, `many`, `ask`, `program`, or `again`. */

const text = (text: string, color?: Servo.WidgetColor): Servo.WidgetPiece => ({ kind: "text", text, ...(color ? { color } : {}) });
const fill = (label: string, text: string): Servo.WidgetPiece => ({ kind: "button", label, does: { kind: "fill", text } });
const bar = (width: number, color: Servo.WidgetColor): Servo.WidgetPiece => ({ kind: "bar", width, color, permille: 1000 });

const CHECKS: Servo.ShownWidget = {
  name: "pr-checks", place: "above_field", line: [[
    text("#89  "), text("✓ 11 passed", "green"), text("  "), text("✗ 1 failed", "red"), text("  "), { kind: "spinner" }, text("Browser tests 3m  "),
    fill("Fix Lint", "Look at the failed check Lint of pull request #89 and fix it"),
  ]],
};
const UP = [text("✓ Up", "green"), text("  v2.31.0  "), text("Deployed 14m ago", "dim")];
const STAGING: Servo.ShownWidget = { name: "staging", place: "above_field", line: [UP] };
const COST: Servo.ShownWidget = { name: "week-cost", place: "above_field", entry: [text("$38.20 this week")] };
const TURN: Servo.ShownWidget = { name: "last-turn", place: "above_field", page: { title: "Last turn", command: "last-turn", version: 1 } };
const RELEASE: Servo.ShownWidget = { name: "release", place: "top", line: [[text("Version 2.32.0 goes out on Friday")]] };
const BEHIND: Servo.ShownWidget = { name: "behind", place: "below_title", line: [[text("3 commits behind main")]] };
const DISK: Servo.ShownWidget = { name: "disk-space", place: "bottom", line: [[text("212 GB free")]] };
const SHOWN: Record<string, Servo.ShownWidget[]> = {
  line: [COST, CHECKS, TURN, STAGING],
  places: [COST, CHECKS, TURN, { ...STAGING, place: "below_field" }, RELEASE, BEHIND, DISK],
  many: [
    { name: "machine", place: "above_field", line: [
      [text("CPU     "), { kind: "bar", width: 24, color: "green", permille: 420 }, text("  42%")],
      [text("Memory  "), { kind: "bar", width: 24, color: "amber", permille: 810 }, text("  13 of 16 GB"), { kind: "button", label: "Free some", does: { kind: "press", id: "free" } }],
      [text("Disk    "), { kind: "bar", width: 24, permille: 580 }, text("  "), text("212 GB free", "dim")],
    ] },
    { ...COST, entry: [text("$38.20 this week  "), text("✗ 2", "red")] },
  ],
};

const CHANGED: [name: string, added: number, removed: number, about: string, by: number][] = [
  ["web/refunds/page.tsx", 96, 12, "The form for a part of an order", 2], ["src/refunds.rs", 61, 4, "The amount that is left, under one lock", 3],
  ["src/refunds/tests.rs", 48, 0, "4 new tests", 1], ["web/refunds/page.css", 7, 2, "Spacing of the new form", 1],
];
const PAGE: Servo.WidgetPage = {
  summary: "4 files, +212 −18, 1m 41s",
  rows: CHANGED.map(([name, added, removed, about, by]) => ({
    id: name,
    row: [
      text(`${name}  `), bar(Math.max(1, Math.round(added / 3)), "green"), ...(removed ? [bar(Math.max(1, Math.round(removed / 3)), "red")] : []),
      text("  "), text(`+${added}`, "green"), ...(removed ? [text(` −${removed}`, "red")] : []),
    ],
    detail: [[text(about)], [text(`Changed by ${by} ${by === 1 ? "command" : "commands"}`, "dim")]],
    button: fill("Ask about this file", `Explain the change in ${name}`),
  })),
};

const field = (name: string, value: string, warns = false): Servo.QuestionLine => ({ type: "field", name, value, warns });
const facts = (shows: string, reads: string, reaches: string | null, runs = "python3 main.py, in the sandbox") => [
  field("Shows", shows), field("Reads", reads), field("Reaches", reaches ?? "Nothing", !!reaches), field("Runs", runs),
];
const SAFE: Servo.QuestionLine = { type: "note", text: "It can't answer permission questions, read keys, or send a message for you." };
const GAP: Servo.QuestionLine = { type: "text", text: "" };
const LINES: Servo.QuestionLine[] = [
  { type: "row", widget: "staging", row: UP }, GAP, ...facts("A line above the message field", "This project", "status.northwind.dev"), GAP,
  { type: "note", text: "It reads this project and reaches a site, so it could send what it reads there." }, SAFE,
];
const SOURCE = `import json, sys, time, urllib.request

URL = "https://status.northwind.dev/version"

for line in sys.stdin:
    event = json.loads(line)
    if event["method"] == "tick":
        up = json.load(urllib.request.urlopen(URL, timeout=2))
        show([text("Up", "green"), text(up["version"]),
              text(ago(up["since"]), "dim")])`;
const SECTIONS: Servo.QuestionSection[] = [{ title: "main.py", lines: [{ type: "text", language: "python", text: SOURCE }] }];
const AGAIN: Servo.QuestionLine[] = [
  { type: "row", widget: "pomodoro", row: [text("18:20 until a break")] }, GAP, { type: "text", text: "Its files changed since you turned it on:" }, GAP,
  { type: "row", row: [text("  main.py"), text("  +3", "green"), text("  -1", "red")] }, GAP,
  { type: "row", row: [text("New:", "amber"), text(" it now wants to reach "), text("calendar.northwind.dev", "amber")] }, GAP, SAFE,
];
const DIFFERENT: Servo.QuestionSection[] = [{
  title: "main.py", lines: [{ type: "text", text: "LENGTH = 25" }, { type: "removed", text: "show([text(left)])" }, { type: "added", text: "meeting = json.load(urllib.request.urlopen(URL))" }, { type: "added", text: "show([text(left), text(meeting[\"title\"], \"dim\")])" }],
}];

const asks = (order: number, question: string, choices: string[], more: Partial<Servo.QuestionBlock>): Servo.Block => ({
  id: `${order / 4096}.0`, order, kind: "question", state: "live", text: question, call_id: "c", question_id: `q${order}`, question, title: question, choices, only_choices: true, ...more,
});

export function widgets(at: URLSearchParams) {
  const which = at.get("widgets") ?? "";
  return {
    shown: SHOWN[which] ?? (["ask", "program", "again"].includes(which) ? [COST] : null),
    /** The question that waits, when the scene is about one. */
    asks: (order: number): Servo.Block[] =>
      which === "ask" ? [asks(order, "Turn on staging?", ["Turn it on", "Look at the program", "No"], { lines: LINES })]
      : which === "program" ? [asks(order, "Turn on staging?", ["Turn it on", "No"], { page: { path: ["staging"], about: "Which version staging runs", sections: SECTIONS } })]
      : which === "again" ? [asks(order, "Turn on pomodoro again?", ["Turn it on", "Turn it on without your messages", "Look at the changes", "No"], { lines: AGAIN })]
      : [],
    answer(method: string, params: { name?: string }): unknown {
      switch (method) {
        case "widgets.list": return at.has("nowidgets") ? { widgets: [], unavailable: "bubblewrap is not installed" } satisfies Servo.OwnWidgets : { widgets: at.has("settings") ? OWN : [] };
        case "widgets.look":
          return (params.name === "pomodoro"
            ? { digest: "d", title: "Turn on pomodoro again?", lines: AGAIN, sections: DIFFERENT, is_changed: true, is_private: true }
            : { digest: "d", title: `Turn on ${params.name}?`, lines: LINES, sections: SECTIONS }) satisfies Servo.WidgetOffer;
        case "widgets.set": case "widgets.turn_on": case "widgets.remove": return {};
        case "session.widget.page": return PAGE;
        case "session.widget.press": return { text: "Freed 2.1 GB" } satisfies Servo.WidgetAnswer;
        default: return null;
      }
    },
  };
}

const OWN: Servo.OwnWidget[] = [
  { name: "week-cost", state: "on", about: "What this week cost, across sessions", facts: facts("An entry beside the model and the effort", "What sessions cost", null) },
  { name: "pr-checks", state: "on", place: "above_field", about: "The checks of this branch’s pull request", facts: facts("A line above the message field", "The pull request", null) },
  { name: "last-turn", state: "on", about: "What the last turn changed", facts: facts("A page", "This project and the files that a turn changed", null) },
  { name: "staging", state: "on", place: "above_field", about: "Which version staging runs", facts: facts("A line above the message field", "This project", "status.northwind.dev") },
  { name: "disk-space", state: "off", place: "bottom", about: "Free space on this computer", facts: facts("A line at the very bottom", "Nothing", null) },
  { name: "pomodoro", state: "changed", about: "Time left until the next break", facts: facts("An entry beside the model and the effort", "When a turn starts and ends", null) },
  { name: "weather", state: "new", about: "What it is like outside", facts: facts("A line below the title line", "Nothing", "api.weather.example") },
  { name: "old-one", state: "broken", problem: "widget.json has no `run`" },
];
