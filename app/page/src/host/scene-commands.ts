import type * as Servo from "servo-protocol";

/** The pages of commands as the design draws them, and one for each kind of page there is. */
const dim = (text: string): Servo.BrowserCell => ({ text, tone: "dim" });
const letter = (id: string, key: string, label: string): Servo.PageAction => ({ id, key: { letter: key }, label });
const label = (text: string): Servo.BrowserRow => ({ kind: "label", text, mark: { tone: "faint" }, views: [0], sheets: [] });
const item = (text: string, more: Partial<Servo.BrowserRow> = {}): Servo.BrowserRow =>
  ({ id: text, text, mark: { tone: "faint" }, views: [0], sheets: ["details"], ...more });
const said = (about: string, why: string, ...fields: [string, string][]): Servo.PagePart[] => [
  { type: "text", text: why || about }, ...fields.map(([name, value]): Servo.PagePart => ({ type: "field", name, value })),
];

const kept = (scope: string, isImportant = false) => [
  letter("edit", "e", "Edit"), letter("remove", "d", "Remove"), letter("mark", "i", isImportant ? "Not important" : "Important"), letter("move", "m", scope),
];
const MEMORIES: [Servo.BrowserRow, Servo.PagePart[]][] = [
  [label("To approve"), []],
  [
    item("Limits are counted per API key, never per address", {
      under: 0, cells: [dim("new")],
      actions: [{ id: "approve", key: "enter", label: "Approve", read_first: true }, letter("decline", "d", "Decline"), letter("edit", "e", "Edit")],
    }),
    said("", "Customers behind one office share an address, so a limit per address would stop all of them.", ["Asked by", "Servo"], ["From", "Rate limiter"]),
  ],
  [label("This project"), []],
  [
    item("Run the integration tests with a real server", { under: 2, cells: [dim("important")], actions: kept("To every project", true) }),
    said("", "The stand-in server once hid a bug in how connections close. cargo test --test limits starts a real one.", ["Listed", "important"], ["Saved", "by you on Dec 19"]),
  ],
  [item("Times in the database are in UTC", { under: 2, cells: [dim("")], actions: kept("To every project") }), said("", "The page turns them into local time.", ["Saved", "by Servo on Dec 11"])],
  [item("mara reviews everything in src/webhook", { under: 2, cells: [dim("")], actions: kept("To every project") }), said("", "mara wrote most of it.", ["Saved", "by you on Dec 4"])],
  [label("In every project"), []],
  [item("Write commit messages in the present tense", { under: 6, cells: [dim("")], actions: kept("To this project") }), said("", "Add, not added.", ["Saved", "by you on Nov 28"])],
];

const browser = (rows: Servo.BrowserRow[], more: Partial<Servo.Browser> = {}): Servo.ShownContent =>
  ({ type: "browser", browser: { rows, views: [{ name: "", columns: [0] }], start: 0, view: 0, ...more } });

const SPENT = [["anthropic/claude-opus-5-6", 702, 28.9, 421, 0.93, 30.16], ["anthropic/claude-sonnet-5-6", 391, 10.1, 158, 0.88, 7.34], ["anthropic/claude-haiku-5-5", 191, 2.2, 33, 0.71, 0.92]] as const;
const DAYS = [6.8, 1.12, 0, 0, 0, 9.4, 4.25, 3.1, 13.75];
const usage = (): Servo.UsageReport => {
  const all = DAYS.reduce((a, b) => a + b, 0);
  return {
    deleted: 0, sessions: 41, unplaced: 0,
    rows: DAYS.flatMap((part, ago) => part === 0 ? [] : SPENT.map(([model, requests, input, output, cached, cost]) => ({
      model, day: new Date(Date.now() - ago * 86_400_000).toISOString().slice(0, 10), turns: 1, estimated: { requests: 0 },
      requests: Math.round((requests * part) / all), cost: Math.round((cost * part * 1e12) / all),
      usage: { input_tokens: Math.round((input * 1e6 * part) / all), output_tokens: Math.round((output * 1e3 * part) / all), cached_tokens: Math.round((input * cached * 1e6 * part) / all) },
    }))),
  };
};

/** Answers for the calls of a command and its page. `tell` and `ask` reach the app as `servo rpc` does. */
export function commands(tell: (method: string, params: object) => void, ask: (method: string, params: object) => void) {
  return (method: string, params: { name?: string; args?: string; row?: number }): unknown => {
    switch (method) {
      case "usage": return usage();
      case "slash.run":
        switch (params.name) {
          case "memory":
            ask("ui.page", { page_id: 9, title: "Memory · 5 memories · api", open: true, content: browser(MEMORIES.map(([row]) => row)) });
            return undefined;
          case "goal":
            ask("ui.page", { page_id: 9, title: "Goal", open: true, content: browser([]) });
            ask("ui.page.ask", {
              page_id: 9,
              question: {
                path: ["Goal"], verb: "Start", form: {
                  field: 0, fields: [
                    { name: "Goal", needed: true, text: "Every endpoint has a limit per API key, and the README says how it works" },
                    { name: "Check", hint: "Optional", example: "cargo test", text: "cargo test --test limits" },
                    { name: "Spend at most", hint: "With its agents", text: "$10.00" }, { name: "Turns at most", hint: "Every turn that Servo starts counts", text: "25" },
                  ],
                },
              },
            });
            return undefined;
          case "reload":
            tell("ui.print", { text: "Reloaded config, plugins, and the system prompt", notice: "feedback" });
            return { outcome: "done", done: true };
          case "btw":
            tell("ui.aside", { aside_id: 1, title: `/btw ${params.args}` });
            setTimeout(() => tell("ui.aside", { aside_id: 1, title: "", text: "A bucket that refills **steadily** lets a burst through once. A window lets one through at each edge, so twice as many requests can come at once." }), 900);
            return { outcome: "done", done: true };
          default: return undefined;
        }
      case "page.detail": return { parts: MEMORIES[params.row!]?.[1] ?? [] };
      case "page.find": return { rows: [] };
      default: return {};
    }
  };
}
