/** What the rate limiter's session changed, as the design draws it, and `/undo` over it. */
import type * as Servo from "servo-protocol";
import { LIMIT } from "./scene-files";
import { CHANGED_ROWS } from "../mock/data";

export const TESTS = `use api::limit::Limits;

#[tokio::test]
async fn a_full_bucket_says_when_to_try_again() {
    let limits = Limits::new(100);
    for _ in 0..100 {
        assert!(limits.take(&KEY, NOW).is_ok());
    }
    let wait = limits.take(&KEY, NOW).unwrap_err();
    assert_eq!(wait.as_millis(), 600);
}
`;
const all = (text: string, side: Servo.LineSide): Servo.Hunk =>
  ({ before: 1, after: 1, lines: text.replace(/\n$/, "").split("\n").map((it) => ({ side, text: it })) });
export const ROUTER: Servo.Hunk[] = [
  {
    before: 1, after: 1, under: "",
    lines: [
      { side: "both", text: "use crate::auth::ApiKey;" },
      { side: "after", text: "use crate::limit::Limits;" },
      { side: "both", text: "use crate::reject::Reject;" },
      { side: "both", text: "" },
    ],
  },
  {
    before: 18, after: 19, under: "impl Service for Guard",
    lines: [
      { side: "both", text: "    async fn call(&self, req: Request) -> Reply {" },
      { side: "both", text: "        let key = ApiKey::of(&req)?;" },
      { side: "before", text: "        let res = self.inner.call(req);" },
      { side: "before", text: "        res.await" },
      { side: "after", text: "        match self.limits.take(&key, now()) {" },
      { side: "after", text: "            Ok(()) => self.inner.call(req).await," },
      { side: "after", text: "            Err(wait) => Err(Reject::too_many(wait))," },
      { side: "after", text: "        }" },
      { side: "both", text: "    }" },
      { side: "both", text: "}" },
    ],
  },
];
const both = (text: string): Servo.DiffLine[] => text.split("\n").map((it) => ({ side: "both", text: it }));
/** The same change with every line of the file. */
const WHOLE: Servo.Hunk = {
  before: 1, after: 1, under: "",
  lines: [
    ...ROUTER[0]!.lines,
    ...both(`use std::future::Future;
use std::sync::Arc;

/// Lets a request pass when its key may.
#[derive(Clone)]
pub struct Guard {
    inner: Arc<Inner>,
    limits: Arc<Limits>,
}

impl Service for Guard {
    type Reply = Reply;

    /// Read the key, and hand the request on.`),
    ...ROUTER[1]!.lines,
    ...both(`
/// What a path leads to.
pub fn routes() -> Router {
    Router::new()
${["keys", "usage", "invoices", "webhooks", "teams", "members", "events", "exports", "imports", "tokens", "audits", "health"].map((it) => `        .route("/v1/${it}", get(${it}::list).post(${it}::create))
        .route("/v1/${it}/:id", get(${it}::read).delete(${it}::remove))`).join("\n")}
}`),
  ],
};
const minutes = (n: number) => Date.now() - n * 60_000;
const line = (cells: (string | [string, string])[], at: 0 | 1) => cells.map((it) => (typeof it === "string" ? it : it[at])).join(",");
const MEDIA = new URLSearchParams(location.search).has("media") ? ([
  { path: "assets/dashboard.png", status: "modified", content: ["a", "b"], sizes: [52_240, 56_814], causes: [{ at_ms: Date.now() - 120_000, label: "Draw the dashboard again", call: "m1" }], hunks: [] },
  { path: "assets/ready.mp3", status: "modified", content: ["c", "d"], sizes: [29_511, 87_189], causes: [{ at_ms: Date.now() - 180_000, label: "Make a longer sound", call: "m2" }], hunks: [] },
  {
    path: "data/usage.csv", status: "modified", content: ["e", "f"], sizes: [14_000, 14_100], counts: { added: 4, removed: 3 }, causes: [{ at_ms: Date.now() - 240_000, label: "Count this week's requests", call: "m3" }],
    hunks: [{ before: 2, after: 2, lines: CHANGED_ROWS.flatMap((it): Servo.DiffLine[] => it.is === "gap" ? [] : it.is === "same" ? [{ side: "both", text: line(it.cells, 1) }] : [...(it.is === "new" ? [] : [{ side: "before" as const, text: line(it.cells, 0) }]), ...(it.is === "gone" ? [] : [{ side: "after" as const, text: line(it.cells, 1) }])]) }],
  },
] satisfies (Servo.ChangedFile & { hunks: Servo.Hunk[] })[]) : [];
const FILES: (Servo.ChangedFile & { hunks: Servo.Hunk[] })[] = [
  ...MEDIA,
  {
    path: "src/limit.rs", status: "added", content: [null, "1"], sizes: [null, 900], counts: { added: 28, removed: 0 },
    causes: [{ at_ms: minutes(8), label: "Write src/limit.rs", call: "1" }], hunks: [all(LIMIT, "after")],
  },
  {
    path: "src/router.rs", status: "modified", content: ["2", "3"], sizes: [900, 990], counts: { added: 5, removed: 2 },
    causes: [{ at_ms: minutes(6), label: "Edit src/router.rs again", call: "2" }], hunks: ROUTER,
  },
  {
    path: "tests/limits.rs", status: "added", content: [null, "4"], sizes: [null, 400], counts: { added: 12, removed: 0 },
    causes: [{ at_ms: minutes(4), label: "Write tests/limits.rs", call: "3" }], hunks: [all(TESTS, "after")],
  },
  ...(new URLSearchParams(location.search).has("mine") ? [{
    path: "notes.md", status: "added" as const, content: [null, "5"] as [null, string], sizes: [null, 40] as [null, number], counts: { added: 1, removed: 0 },
    causes: [{ at_ms: minutes(0), label: "" }], hunks: [all("Ask Mara about bursts", "after")],
  }] : []),
];
const VIEWS: Servo.ChangeView[] = [{ kind: "turn" }, { kind: "uncommitted" }, { kind: "session" }, { kind: "branch" }];
const POINTS = [["3", "Write tests/limits.rs", "4m", 2], ["2", "Edit src/router.rs again", "6m", 1], ["1", "Write src/limit.rs", "8m", 0]] as const;

const back = (hunks: Servo.Hunk[]): Servo.Hunk[] =>
  hunks.map((it) => ({ ...it, before: it.after, after: it.before, lines: it.lines.map((line) => ({ ...line, side: line.side === "after" ? "before" : line.side === "before" ? "after" : "both" })) }));
const undone = (point: number) => FILES.slice(POINTS[point]![3]);
const row = (it: object) => ({ kind: "row", mark: { tone: "plain" }, sheets: [], ...it }) as unknown as Servo.BrowserRow;

/** Answers for the calls of the side panel and of the Undo dialog. `ask` asks the app, as `servo rpc` does. */
export function changes(ask: (method: string, params: object) => void) {
  let point = 0;
  return (method: string, params: { calls?: string[]; view?: Servo.ChangeView; set?: Servo.ChangeSet; page_id?: number; row?: number; action?: string; around?: number; file?: Servo.ChangedFile }): unknown => {
    switch (method) {
      case "changes.views": return { views: VIEWS };
      case "changes":
        return {
          about: "What this session changed.", root: "/Users/sam/api", view: params.view!,
          files: new URLSearchParams(location.search).has("unchanged") ? [] : FILES.map(({ hunks: _, ...it }) => it),
        } satisfies Servo.ChangeSet;
      case "workspaces.changes":
        return {
          about: "Since the last commit, “Read the key once”.", root: "/Users/sam/api", view: { kind: "uncommitted" },
          files: new URLSearchParams(location.search).has("unchanged") ? [] : FILES.slice(1, 2).map(({ hunks: _, causes: __, ...it }) => it),
        } satisfies Servo.ChangeSet;
      case "workspaces.file_changes":
        return { kind: "hunks", hunks: params.around ? [WHOLE] : FILES.find((it) => it.path === params.file!.path)!.hunks };
      case "changes.commands":
        return {
          sets: params.calls!.flatMap((call) => {
            const files = FILES.filter((it) => call === "many" || it.causes?.some((one) => one.call === call)).map(({ hunks: _, causes: __, ...it }) => it);
            return files.length ? [{ about: "What this command changed.", root: "/Users/sam/api", view: { kind: "command" as const, call }, files }] : [];
          }),
        } satisfies Servo.CommandChanges;
      case "changes.file":
        if (params.around && params.set!.files[0]!.path === "src/router.rs") return { kind: "hunks", hunks: params.set!.files[0]!.status === "modified" && params.set!.about === "" ? back([WHOLE]) : [WHOLE] };
        return { kind: "hunks", hunks: FILES.find((it) => it.path === params.set!.files[0]!.path)!.hunks };
      case "slash.run":
        ask("ui.page", {
          page_id: 1, title: "Undo",
          content: {
            type: "browser",
            browser: {
              views: [], rows: [
                row({ kind: "label", text: "“Limit each key to 100 requests a minute, and tell the caller when to try again.”" }),
                ...POINTS.map(([id, title, age]) => row({ id, text: title, cells: [{ text: age, tone: "dim" }] })),
              ],
            },
          },
        });
        return undefined;
      case "page.detail":
        if (params.page_id === 1) {
          point = params.row! - 1;
          return {
            parts: [
              { type: "heading", text: "What changes" },
              ...undone(point).map((it) => ({
                type: "file", path: it.path, status: it.status === "added" ? "deleted" : "modified", note: it.status === "added" ? "Removed" : "Changed back",
                counts: { added: it.counts!.removed, removed: it.counts!.added },
              })),
            ],
          };
        }
        return { parts: [{ type: "diff", path: undone(point)[params.row!]!.path, ...(({ hunks: _, ...file }) => ({ file }))(undone(point)[params.row!]!), diff: { kind: "hunks", hunks: back(undone(point)[params.row!]!.hunks) } }] };
      case "page.act":
        if (params.action === "see")
          ask("ui.page", { page_id: 2, title: "Undo", content: { type: "browser", browser: { views: [], rows: undone(point).map((it) => row({ text: it.path })) } } });
        return undefined;
      default: return {};
    }
  };
}
