import type * as Servo from "servo-protocol";
import { PLANS } from "./scene-plan";
import { ROWS, block, command, row } from "./scene-data";

/** The sessions that call the owner, one of each kind, and what their logs say. `?calls=` names them. */

const now = (event: Servo.LastEventKind, line: string): Partial<Servo.Now> => ({
  ...(event === "needs_you" && !line.includes("paused") ? { state: "needs_you" } : {}),
  event: { at: new Date().toISOString(), kind: event, line },
});
const asks = (id: string, does: string, line: string) => [
  command(does, line, { call_id: id, ran: "waiting" }),
  block("permission", {
    permission_id: id, call_id: id, line,
    items: [{ kind: "command", verdict: "ask", suggested: `${line.split(" ").slice(0, 2).join(" ")} *`, cause: { type: "reviewer", reason: "It changes main for everyone.", flagged: 1 } }],
  } as unknown as Servo.PermissionBlock, { state: "live" }),
];
const failure = (text: string, hint: string) => block("failure", { cause: "overloaded", hint, retryable: true }, { text });

const CALLS: Record<string, { row: Servo.SessionRow; page: Servo.BlockPage }> = {
  question: {
    row: row("refunds", "billing", "Add a refunds page", 9, "refunds", now("needs_you", "Needs you: question")),
    page: { blocks: [block("question", { question_id: "q", call_id: "c", title: "Show refunds older than a year?", question: "Show refunds older than a year?", choices: ["Show them", "Leave out"], only_choices: true } as unknown as Servo.QuestionBlock, { state: "live" })] },
  },
  plan: {
    row: row("store", "api", "Listing sessions is slow", 7, "sqlite", now("needs_you", "Needs you: a plan to approve")),
    page: { blocks: PLANS.plan!.blocks, plan: PLANS.plan!.plan! },
  },
  warning: {
    row: row("once", "api", "Read settings once a minute", 12, "cache-settings", now("needs_you", "Needs you: Auto-Merge is paused")),
    page: { blocks: [block("note", { about: "other" }, { text: "Auto-Merge is paused for #407: it pushed 10 times" })] },
  },
  error: {
    row: row("translate", "web", "Translate the help pages", 14, "help-de", now("error", "Stopped: error")),
    page: { blocks: [failure("Anthropic is overloaded", "Nothing was lost. Try again in a moment.")] },
  },
};
const LOGS: Record<string, Servo.BlockPage> = {
  ...Object.fromEntries(Object.values(CALLS).map((it) => [it.row.id, it.page])),
  bill: { blocks: asks("p", "Push the export to main", "git push origin csv-export:main") },
  night: { blocks: [failure("Anthropic can’t be reached", "Check your connection, then try again.")] },
};

export function call(names: string) {
  for (const name of names.split(",")) if (CALLS[name] && !ROWS.includes(CALLS[name].row)) ROWS.push(CALLS[name].row);
}
/** The end of the log of a session that calls the owner. */
export const calling = (id: string): Servo.BlockPage | null => LOGS[id] ?? null;
