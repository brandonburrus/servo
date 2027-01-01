import type * as Servo from "servo-protocol";

/** The pages of commands as the design draws them, and one for each kind of page there is. */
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
      case "page.find": return { rows: [] };
      default: return {};
    }
  };
}
