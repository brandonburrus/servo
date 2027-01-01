import type * as Servo from "servo-protocol";
import { Problem } from "../model/server";
import { LIMIT, ROUTER, TESTS } from "./scene-changes";

/** The pull requests of the design, and the sign-in to GitHub. `?github=` says how that stands: `out`, `servo`, `gh`, or `old` for a GitHub that stopped answering. */

const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();
const text = (it: string): Servo.PullText => ({ text: it });
const check = (name: string, state: Servo.CheckState, began: number, took: number): Servo.PullCheck => ({
  name, state, job: name.length, started_at: ago(began), url: `https://github.com/acme/api/actions/runs/${name.length}`, ...(state === "running" ? {} : { ended_at: ago(began - took / 60) }),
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
  asked: [], checks: all, artifacts: [], closes: [], comments: [], commits: [], conflicts: false, files: [], head: "c51e9a0", labels: [],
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
    artifacts: [
      { number: 3, name: "Load test", author: "github-actions", at: ago(2), commit: "c51e9a0", text: text(`## Load test\n\n200 clients for 60 seconds, each with its own key, and one that sends as fast as it can.\n\n| | Before | After |\n| --- | --- | --- |\n| Requests a second | 8,410 | 8,390 |\n| Slowest 1% | 1,240 ms | 61 ms |\n| Answered with \`429\` | 0 | 11,902 |\n\nThe fast client no longer slows down the others. The limiter adds **0.02 ms** to a request.\n\n- The run used 4 workers\n- All \`429\` answers had a \`Retry-After\``) },
      { number: 2, name: "How a request passes the limiter", author: "servo", at: ago(2), commit: "c51e9a0", text: text(`## How a request passes the limiter\n\n\`\`\`mermaid\nflowchart LR\n  A[Request] --> B{Tokens left?}\n  B -- yes --> C[Worker]\n  B -- no --> D[429 with Retry-After]\n\`\`\`\n\nEach key has its own bucket. Look at \`src/limit.rs\` first, then at the change in \`src/router.rs\`.`) },
      { number: 1, name: "Test coverage", author: "github-actions", at: ago(13), commit: "8be04d7", page: true, text: text("") },
    ],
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
      { author: "lin", at: ago(8), text: text("Nice. The docs say 60 requests a minute, so they need a change too. I can do that one.") },
      {
        author: "lin", at: ago(12), review: "r0", text: text("Can this be a constant?"),
        place: { thread: "t0", path: "src/limit.rs", start: 6, end: 6, resolved: true, code: "+const RATE: u32 = 100;" },
      },
      { author: "octocat", at: ago(11), review: "r0b", text: text("Done."), place: { thread: "t0", path: "src/limit.rs", start: 6, end: 6, resolved: true, code: "+const RATE: u32 = 100;" } },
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

/** The one that "Create PR" makes. */
const MADE = pull({
  n: 413, title: "Wait for the login page before the test clicks", author: "octocat", branch: "flaky-login", at: 0,
  said: "The login test clicked before the page was ready, so it failed about once in twenty runs. It now waits for the form.",
  all: [check("Integration tests", "running", 0.2, 0), check("Unit tests", "running", 0.2, 0), check("Lint", "passed", 0.4, 14)],
  commits: [commit("5ad01c7", "octocat", "Wait for the login form in the test", 0, "running")],
  files: [{ path: "tests/login.rs", state: "modified", added: 1, removed: 1, patch: text("@@ -8,3 +8,3 @@\n     let page = open(\"/login\");\n-    page.click(\"Sign in\");\n+    page.wait_for(\"form\").click(\"Sign in\");\n     assert!(page.is_signed_in());") }],
});

/** Sam has no picture, and neither have the apps. */
const COLORS: Record<string, [back: string, front: string]> = { kai: ["#274c77", "#a3cef1"], lin: ["#386641", "#f2e8cf"], mara: ["#9d4e15", "#ffe0b5"], noor: ["#5a189a", "#e0aaff"], octocat: ["#22577a", "#c7f9cc"] };
const faceOf = (login: string): Servo.Face => {
  const [back, front] = COLORS[login] ?? [];
  const drawn = `<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><path fill="${back}" d="M0 0h64v64H0z"/><g fill="${front}"><circle cx="32" cy="25" r="12"/><path d="M8 64a24 22 0 0 1 48 0z"/></g></svg>`;
  return back ? { data_b64: btoa(drawn), media_type: "image/svg+xml" } : {};
};

const PEOPLE = ["kai", "lin", "mara", "noor", "octocat", "sam"];
const LABELS: Servo.PullLabel[] = ([
  ["api", "2f81f7", "What callers see"], ["breaking", "f85149", "Callers have to change something"], ["bug", "db6d28", "Something is wrong"], ["docs", "8b949e", "Only words"],
  ["performance", "a371f7", "Makes it faster"], ["security", "d29922", "Needs a careful look"], ["webhooks", "3fb950", "Deliveries and retries"],
] as const).map(([name, color, about]) => ({ name, color, about }));
const LOG = `$ cargo test --test limits
   Compiling api v1.4.0 (/home/runner/work/api/api)
    Finished test profile in 1m 52s
     Running tests/limits.rs

running 14 tests
test limits::refills_steadily ... ok
test limits::says_when_to_try_again ... ok
test limits::two_workers_share_a_bucket ... FAILED

failures:

---- limits::two_workers_share_a_bucket stdout ----
thread 'limits::two_workers_share_a_bucket' panicked at tests/limits.rs:41:5:
assertion \`left == right\` failed: requests that got through
  left: 101
 right: 100

test result: FAILED. 13 passed; 1 failed; finished in 2.31s
error: test failed, to rerun pass \`--test limits\`
Error: Process completed with exit code 101.`;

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
  // What is changed here stays as long as the page.
  const all: Servo.Pull[] = structuredClone([...PULLS, MERGED]);
  const merged = all.at(-1);
  const find = (n: number | null | undefined) => all.find((it) => it.summary.number === n);
  const usual: Servo.AutoMergeSettings = { ci: true, comments: true, conflicts: true, reply: true, resolve: true, merge: "ask" };
  const merges = new Map<number, Servo.AutoMergeSettings>(at.has("merging") ? [[412, usual]] : []);
  let isOpening = false;
  const status = (): Servo.AutoMergeStatus => ({
    ...(isOpening ? { opening: true } : {}),
    pulls: at.has("github") ? [412, 413].flatMap((n) => find(n) ?? []).map(({ summary, head }) => {
      const { number, title, branch, base, checks, state, url } = summary;
      const settings = merges.get(number);
      return {
        number, title, branch, base, checks, state, url, head, comments: number === 412 ? 2 : 0, ready: false, says: checks.failed && settings?.ci ? "Fixes the failed check, and asks before it merges" : "Waits for the checks",
        ...(settings ? { on: { cost_micros: 0, cost_micros_most: 5_000_000, pushes: 1, pushes_most: 10, settings, ...(at.get("merging") === "paused" ? { paused: "It pushed 10 times" } : {}) } } : {}),
      };
    }) : [],
  });
  const change = ({ number, text: to, label = [], unlabel = [], ask = [], unask = [], ready }: Servo.ChangePull) => {
    const it = find(number)!;
    if (at.get("refuses") === "pulls.change") throw new Problem("The description was changed on GitHub meanwhile", "Copy your text, and start from the new one");
    if (to) it.text = text(to.text);
    it.labels = [...it.labels.filter((one) => !unlabel.includes(one.name)), ...LABELS.filter((one) => label.includes(one.name))];
    it.asked = [...it.asked.filter((one) => !unask.includes(one)), ...ask];
    if (ready) it.summary.state = "open";
    return {};
  };
  const changed = () => tell("session.auto_merge.changed", { handle: "h", params: status() });
  // Whoever draws a scene enters the code on GitHub.
  Object.assign(window, { signIn: (failed?: string) => {
    if (!failed) via = "servo";
    tell("github.signed_in", failed ? { failed } : { login: "octocat" });
  } });
  const none = (): Servo.NoPulls | null => (!at.has("github") ? "no_repository" : via === "none" ? "signed_out" : null);
  return (method: string, params: { root?: string; number?: number; refresh?: boolean }): object | null => {
    const inSession = (params as { params?: object }).params ?? {};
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
        return { pulls: why ? [] : name === "api" ? all.filter((it) => it !== merged).map((it) => it.summary) : [], ...(why ? { why } : {}) } satisfies Servo.OpenPulls;
      }
      case "pulls.read": {
        const pull = find(params.number);
        return pull ? { pull: structuredClone(pull) } : { pull: null, why: "not_visible" };
      }
      case "pulls.choices": return { people: PEOPLE, labels: LABELS } satisfies Servo.PullChoices;
      case "pulls.change": return change(params as unknown as Servo.ChangePull);
      case "pulls.log": return { step: "Run the tests", text: LOG, failed_line: LOG.split("\n").length - 1 } satisfies Servo.CheckLog;
      case "pulls.face": return faceOf((params as unknown as Servo.ReadFace).login);
      case "pulls.rerun": return {};
      case "session.auto_merge.status": return status();
      case "session.auto_merge.open": {
        const { draft = false, settings } = inSession as Servo.OpenOwnPull;
        isOpening = true;
        setTimeout(() => {
          isOpening = false;
          const made = structuredClone(MADE);
          made.summary.state = draft ? "draft" : "open";
          all.unshift(made);
          if (settings) merges.set(made.summary.number, settings);
          changed();
        }, Number(at.get("makes") ?? 2600));
        return {};
      }
      case "session.auto_merge.start": {
        const { number, settings, agreed = [] } = inSession as Servo.StartAutoMerge;
        const asks = at.has("asks") ? ["Anybody can write comments here, and the model reads them"] : [];
        if (asks.some((it) => !agreed.includes(it))) return { asks } satisfies Servo.AutoMergeStarted;
        merges.set(number!, settings ?? usual);
        return {};
      }
      case "session.auto_merge.set": merges.set((inSession as Servo.SetAutoMerge).number, (inSession as Servo.SetAutoMerge).settings); return {};
      case "session.auto_merge.stop": merges.delete((inSession as Servo.StopAutoMerge).number!); return {};
      default: return null;
    }
  };
}
