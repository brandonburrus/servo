import type * as Servo from "servo-protocol";
import { LIMIT, ROUTER, TESTS } from "./scene-changes";

/** The pull requests of the design, and the sign-in to GitHub. `?github=` says how that stands: `out`, `servo`, `gh`, or `old` for a GitHub that stopped answering. */

const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();
const text = (it: string): Servo.PullText => ({ text: it });
const check = (name: string, state: Servo.CheckState, began: number, took: number): Servo.PullCheck => ({
  name, state, started_at: ago(began), url: `https://github.com/acme/api/actions/runs/${name.length}`, ...(state === "running" ? {} : { ended_at: ago(began - took / 60) }),
});
const checksOf = (all: Servo.PullCheck[]): Servo.PullChecks => ({
  failed: all.filter((it) => it.state === "failed").length, running: all.filter((it) => it.state === "running").length,
  passed: all.filter((it) => it.state === "passed").length, open: all.filter((it) => it.state !== "passed"),
});
const lined = (all: string, sign: string) => all.replace(/\n$/, "").split("\n").map((it) => sign + it).join("\n");
const added = (path: string, all: string): Servo.PullFile => {
  const n = all.replace(/\n$/, "").split("\n").length;
  return { path, state: "added", added: n, removed: 0, patch: text(`@@ -0,0 +1,${n} @@\n${lined(all, "+")}`) };
};
const signs = { both: " ", after: "+", before: "-" } as Record<string, string>;
const router = ROUTER.map((it) => {
  const lines = it.lines.map((line) => signs[line.side]! + line.text);
  const count = (sign: string) => lines.filter((line) => line[0] !== sign).length;
  return `@@ -${it.before},${count("+")} +${it.after},${count("-")} @@ ${it.under}\n${lines.join("\n")}`;
}).join("\n");

const url = (n: number, space = "api") => `https://github.com/acme/${space}/pull/${n}`;
interface Given extends Partial<Servo.Pull> {
  n: number; title: string; author: string; branch: string; at: number; state?: Servo.PullState; said: string; all: Servo.PullCheck[]; asks?: boolean; space?: string;
}
const pull = ({ n, title, author, branch, at, state = "open", said, all, asks = false, space = "api", ...more }: Given): Servo.Pull => ({
  added: more.files?.reduce((sum, it) => sum + it.added, 0) ?? 0, removed: more.files?.reduce((sum, it) => sum + it.removed, 0) ?? 0,
  asked: [], checks: all, closes: [], comments: [], commits: [], conflicts: false, files: [], head: "c51e9a0", labels: [],
  left_out: { checks: 0, comments: 0, commits: 0, files: 0, reviews: 0 }, reviews: [], text: text(said), created_at: ago(at + 2), ...more,
  summary: { number: n, title, author, base: "main", branch, state, comments: more.comments?.length ?? 0, checks: checksOf(all), updated_at: ago(Math.min(at, 12)), url: url(n, space), asks_me: asks },
});
const commit = (id: string, by: string, said: string, at: number, checks: Servo.CheckState): Servo.PullCommit => ({ id: id.padEnd(40, "0"), author: by, message: text(said), at: ago(at), checks });

export const PULLS: Servo.Pull[] = [
  pull({
    n: 412, title: "Limit requests per API key", author: "octocat", branch: "rate-limit", at: 12, state: "draft",
    said: "Each key gets a bucket of 100 requests that refills over a minute. A caller over the limit gets a `429` with `Retry-After`.",
    all: [check("Integration tests", "failed", 9, 180), check("Build for Linux", "running", 1.2, 0), check("Unit tests", "passed", 9, 48), check("Lint", "passed", 9, 21), check("Format", "passed", 9, 6), check("Licenses", "passed", 9, 9)],
    asked: ["sam"], labels: [{ name: "api", color: "2f81f7" }, { name: "security", color: "d29922" }],
    closes: [{ number: 398, title: "One client can take all the workers", url: "https://github.com/acme/api/issues/398" }],
    review: "changes_requested",
    reviews: [{ id: "r1", author: "mara", state: "changes_requested", at: ago(3), text: text("Good approach. Two things before this can go in.") }],
    comments: [
      {
        author: "mara", at: ago(4), review: "r1", text: text("A new key starts with a full bucket, so 1,000 new keys get 1,000 bursts. Is that what we want?"),
        place: { thread: "t1", path: "src/limit.rs", start: 24, end: 24, code: "+        let mut b = self.buckets\n+            .entry(key.clone())\n+            .or_insert_with(|| self.rate.full(now));" },
      },
      {
        author: "mara", at: ago(3), review: "r1", text: text("Can we log this, at most once a minute for each key?"),
        place: { thread: "t2", path: "src/router.rs", start: 23, end: 23, code: "+        match self.limits.take(&key, now()) {\n+            Ok(()) => self.inner.call(req).await,\n+            Err(wait) => Err(Reject::too_many(wait))," },
      },
    ],
    commits: [
      commit("3f9a1c2", "octocat", "Add a limiter for each API key", 14, "passed"), commit("d20b6fe", "octocat", "Refill each bucket steadily", 14, "passed"),
      commit("8be04d7", "octocat", "Answer 429 with Retry-After", 13, "passed"), commit("c51e9a0", "octocat", "Test the limit per key", 2, "failed"),
    ],
    files: [added("src/limit.rs", LIMIT), { path: "src/router.rs", state: "modified", added: 5, removed: 2, patch: text(router) }, added("tests/limits.rs", TESTS)],
  }),
  pull({
    n: 409, title: "Retry webhooks with a longer wait each time", author: "sam", branch: "webhook-retries", at: 120, asks: true,
    said: "Waits 1, 2, 4 and then 8 seconds, and gives up after five tries.\n\n| Try | Wait |\n| --- | --- |\n| 2 | 1 s |\n| 3 | 2 s |",
    all: [check("Integration tests", "passed", 110, 100), check("Unit tests", "passed", 110, 52), check("Lint", "passed", 110, 20)],
    asked: ["octocat"], labels: [{ name: "webhooks", color: "3fb950" }],
    closes: [{ number: 377, title: "Webhooks give up too early", url: "https://github.com/acme/api/issues/377" }],
    comments: [{ author: "lin", at: ago(60), text: text("Can we show the number of tries on the webhook page? It can be a later change.") }],
    commits: [commit("71d0fe3", "sam", "Wait longer after each failed webhook", 180, "passed"), commit("a94c2b8", "sam", "Give up after five tries", 125, "passed")],
    files: [
      added("src/webhook/retry.rs", "use std::time::Duration;\n\nconst TRIES: u32 = 5;\n\n/// 1, 2, 4 and then 8 seconds.\npub fn wait(tries: u32) -> Option<Duration> {\n    (tries < TRIES).then(|| Duration::from_secs(1 << (tries - 1)))\n}"),
      { path: "src/webhook/mod.rs", state: "modified", added: 1, removed: 0, patch: text("@@ -1,1 +1,2 @@\n mod send;\n+mod retry;") },
      { path: "docs/webhooks.png", state: "added", added: 0, removed: 0 },
    ],
  }),
  pull({
    n: 407, title: "Read the settings once a minute", author: "octocat", branch: "cache-settings", at: 180, said: "Every request read them from the database. Now they are kept for a minute.",
    all: [check("Integration tests", "running", 0.7, 0), check("Unit tests", "passed", 3, 49), check("Lint", "passed", 3, 20)],
    reviews: [{ id: "r2", author: "lin", state: "approved", at: ago(60), text: text("") }], review: "approved",
    commits: [commit("90c4e1d", "octocat", "Keep the settings for a minute", 180, "running")],
    files: [added("src/config.rs", "const KEEP: Duration = Duration::from_secs(60);")],
  }),
  pull({
    n: 405, title: "Log slow queries", author: "lin", branch: "slow-log", at: 1440, said: "Writes every query that takes longer than 200 ms to the log, without its values.",
    all: [check("Integration tests", "running", 1.3, 0), check("Build for macOS", "running", 0.8, 0), check("Unit tests", "passed", 4, 50), check("Lint", "passed", 4, 19), check("Format", "passed", 4, 5)],
    reviews: [{ id: "r3", author: "mara", state: "approved", at: ago(1200), text: text("Nice and small.") }], review: "approved",
    commits: [commit("e08b7f1", "lin", "Log queries over 200 ms", 1440, "running")], files: [added("src/slow.rs", "pub const SLOW: Duration = Duration::from_millis(200);")],
  }),
];

/** The one of the session about webhooks, which is over. */
const MERGED = pull({
  n: 401, title: "Say when a webhook delivery is given up", author: "octocat", branch: "given-up", at: 1500, state: "merged", merged_by: "mara", closed_at: ago(300),
  said: "The owner of a webhook gets a mail once the fifth try failed.", all: [check("Unit tests", "passed", 400, 50)], review: "approved",
  reviews: [{ id: "r4", author: "mara", state: "approved", at: ago(320), text: text("") }], commits: [commit("b7d2f10", "octocat", "Mail the owner of a webhook that is given up", 1500, "passed")],
  files: [added("src/webhook/mail.rs", "pub const SUBJECT: &str = \"A webhook was given up\";")],
});

const branchOf = ({ summary: { branch, number, state, title, url } }: Servo.Pull): Servo.BranchPull => ({ branch, number, state, title, url });
const BRANCHES: Record<string, Servo.BranchPull[]> = {
  api: [...PULLS, MERGED].map(branchOf),
  web: [{ branch: "deps", number: 88, state: "open", title: "Update 5 packages", url: url(88, "web") }],
  billing: [],
};

/** Answers for the calls about pull requests. Without `?github=` they are what an app without them sees. */
export function pulls(at: URLSearchParams, tell: (method: string, params: unknown) => void) {
  let via = ({ out: "none", servo: "servo", old: "servo", gh: "gh" } as Record<string, Servo.GitHubVia>)[at.get("github") ?? "gh"] ?? "gh";
  const isOld = at.get("github") === "old";
  let reads = 0;
  // Whoever draws a scene enters the code on GitHub.
  Object.assign(window, { signIn: (failed?: string) => {
    if (!failed) via = "servo";
    tell("github.signed_in", failed ? { failed } : { login: "octocat" });
  } });
  const none = (): Servo.NoPulls | null => (!at.has("github") ? "no_repository" : via === "none" ? "signed_out" : null);
  return (method: string, params: { root?: string; number?: number; refresh?: boolean }): object | null => {
    const name = params.root?.split("/").at(-1) ?? "";
    switch (method) {
      case "github.status": return { via, choose_url: "https://github.com/apps/servo-agent/installations/new", ...(via === "none" ? {} : { login: "octocat" }) } satisfies Servo.GitHubStanding;
      case "github.sign_in": return { code: "WDJB-MJHT", expires_in: 900, url: "https://github.com/login/device" } satisfies Servo.GitHubCode;
      case "github.cancel": return {};
      case "github.sign_out": via = "none"; return {};
      case "workspaces.pulls": {
        const why = none() ?? (name === "billing" ? "not_visible" : BRANCHES[name] ? null : "no_repository");
        return { pulls: why ? [] : BRANCHES[name]!, ...(why ? { why } : {}), ...(why && why !== "not_visible" ? {} : { repository: `acme/${name === "web" ? "website" : name}` }) } satisfies Servo.BranchPulls;
      }
      case "pulls.list": {
        const why = none();
        if (isOld && (reads += 1) > 1) return { pulls: [], why: "failed", reason: "the GitHub sign-in couldn't be renewed: GitHub answered with an error (HTTP 502)" } satisfies Servo.OpenPulls;
        return { pulls: why ? [] : name === "api" ? PULLS.map((it) => it.summary) : [], ...(why ? { why } : {}) } satisfies Servo.OpenPulls;
      }
      case "pulls.read": {
        const pull = [...PULLS, MERGED].find((it) => it.summary.number === params.number);
        return pull ? { pull } : { pull: null, why: "not_visible" };
      }
      case "session.auto_merge.status": {
        const it = PULLS[0]!;
        const { number, title, branch, base, checks, state } = it.summary;
        return { pulls: at.has("github") ? [{
          number, title, branch, base, checks, state, comments: 2, head: it.head, ready: false, says: "Fixes the failed check, and asks before it merges", url: it.summary.url,
          ...(at.has("merging") ? { on: { cost_micros: 0, cost_micros_most: 5_000_000, pushes: 1, pushes_most: 10, settings: { ci: true, comments: true, conflicts: true, reply: true, resolve: true, merge: "ask" as never }, ...(at.get("merging") === "paused" ? { paused: "It pushed 10 times" } : {}) } } : {}),
        }] : [] } satisfies Servo.AutoMergeStatus;
      }
      default: return null;
    }
  };
}
