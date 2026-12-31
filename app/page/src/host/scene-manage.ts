import type * as Servo from "servo-protocol";
import { ROWS } from "./scene-data";

const LAST: Record<string, [from: "user" | "assistant", text: string]> = {
  rate: ["user", "Limit each key to 100 requests a minute, and tell the caller when to try again."],
  deps: ["user", "Update what is safe to update, and tell me what isn’t."],
  night: ["assistant", "Reading the export of last night. It has 40,000 rows."],
  docs: ["assistant", "The three pages about webhooks now say the same thing, and the old limits are gone from them."],
  login: ["assistant", "The test waited for a mail that was sent before it began to listen. It listens first now, and passed 50 times in a row."],
  bucket: ["assistant", "A token bucket. It lets a short burst through and still holds the rate over a minute."],
  hooks: ["user", "Could one slow address hold up the others?"],
};
const CHANGES: Record<string, [number, number, number]> = { rate: [3, 46, 2], bill: [1, 12, 0], hooks: [2, 31, 4] };
const COSTS: Record<string, number> = { rate: 1.84, bill: 3.12, deps: 0.22, docs: 0.94, login: 0.71, bucket: 0.03, hooks: 0.46, flags: 0.02, night: 0 };
const FULL: Record<string, number> = { rate: 38, bill: 52, deps: 9, docs: 21, login: 74, bucket: 3, hooks: 12 };

/** What a stand-in for Servo says of the sessions beside their rows. */
export function manage(method: string, params: Record<string, unknown>): object | null {
  const id = String(params.id ?? "");
  const row = ROWS.find((it) => it.id === id);
  switch (method) {
    case "sessions.card": {
      const said = LAST[id];
      const changes = CHANGES[id];
      return {
        model: "anthropic/claude-opus-5-6", effort: "high", jobs: id === "rate" ? 2 : 0, cost: (COSTS[id] ?? 0) * 1e12, context: FULL[id] ?? 0,
        text: said ? { from: said[0], text: said[1] } : null,
        changes: changes ? { files: changes[0], added: changes[1], removed: changes[2] } : null,
      } satisfies Servo.SessionCard;
    }
    case "sessions.read":
      if (id !== "bill") return null;
      return {
        blocks: [
          { id: "1.0", order: 4096, state: "done", text: "", kind: "command", call_id: "c", command: "git push origin csv-export:main", description: "Push the export to main", ran: "waiting" },
          {
            id: "2.0", order: 8192, state: "live", text: "", kind: "permission", permission_id: "p", call_id: "c", line: "git push origin csv-export:main",
            items: [{ kind: "command", verdict: "ask", suggested: "git push *", cause: { type: "reviewer", reason: "It changes main for everyone.", flagged: 1 } }],
          },
        ] as unknown as Servo.Block[],
      } satisfies Servo.BlockPage;
    case "sessions.deletion":
      return {
        id, agents: id === "docs" ? 0 : 2, bytes: 12_400_000, kept: false, last_used: row?.updated_at ?? "", messages: 36, only_copy: false, title: row?.title ?? null,
        stays: row?.branch && row.branch !== "main" ? [{ what: `The branch ${row.branch}` }] : [],
      } satisfies Servo.Deletion;
    case "sessions.delete": return { kept: [], left: [] } satisfies Servo.Deleted;
    case "sessions.export": return { path: String(params.out), bytes: 40_000 } satisfies Servo.SessionExported;
    case "sessions.rename": return { title: String(params.name) } satisfies Servo.SessionRenamed;
    case "sessions.make_project":
      if (row) Object.assign(row, { chat: false, cwd: params.path, root: params.path });
      return {};
    case "sessions.pin":
    case "sessions.archive":
    case "sessions.seen":
    case "sessions.stop":
    case "workspaces.set": return {};
    case "folders.list": return { folders: [] } satisfies Servo.FolderList;
    case "workspaces.create": return { root: String(params.path) } satisfies Servo.FolderRoot;
    case "sessions.search": {
      const text = String(params.text).toLowerCase();
      const found = ROWS.flatMap((session): Servo.FoundRow[] => {
        const said = LAST[session.id]?.[1] ?? "";
        const at = said.toLowerCase().indexOf(text);
        if (at < 0) return [];
        const from = Math.max(0, said.lastIndexOf(" ", at - 18));
        return [{
          session, more: 0,
          matches: [{ at: session.updated_at, kind: "reply", seq: 7, session: session.id, text: `${from ? "…" : ""}${said.slice(from, from + 100)}` }],
        }];
      });
      return { sessions: found } satisfies Servo.FoundSessions;
    }
    default: return null;
  }
}
