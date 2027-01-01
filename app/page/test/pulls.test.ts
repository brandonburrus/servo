import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type * as Servo from "servo-protocol";
import { describe, expect, test } from "vitest";
import { Attachments, FROM_GITHUB } from "../src/model/attach";
import { Desk } from "../src/model/desk";
import { Diff } from "../src/model/diff";
import { GitHub } from "../src/model/github";
import type { Host } from "../src/model/host";
import { Pulls, PullsView, activityOf, checksSay, codeOf, gatesOf, hunksOf, lineOf, lookOf, peopleOf, threadsOf } from "../src/model/pulls";
import { Problem, type Server } from "../src/model/server";
import { VIEW, listsOf } from "../src/model/sidebar";
import { fromBranch, fromPull } from "../src/model/starts";
import { Place } from "../src/model/place";
import { NodeHost, SERVO, World, until } from "./world";

const text = (it: string): Servo.PullText => ({ text: it });
const summary = (more: Partial<Servo.OpenPull> = {}): Servo.OpenPull => ({
  number: 7, title: "Limit each key", branch: "limit", base: "main", state: "open", checks: { failed: 0, passed: 2, running: 0 }, comments: 0, url: "https://github.com/acme/api/pull/7", author: "sam", ...more,
});
const pull = (more: Partial<Servo.Pull> = {}, head: Partial<Servo.OpenPull> = {}): Servo.Pull => ({
  added: 1, removed: 0, asked: [], checks: [], closes: [], comments: [], commits: [], conflicts: false, files: [], head: "abc", labels: [],
  left_out: { checks: 0, comments: 0, commits: 0, files: 0, reviews: 0 }, reviews: [], text: text(""), created_at: "2026-12-01T00:00:00Z", summary: summary(head), ...more,
});
const place = (more: Partial<Servo.CommentPlace> = {}): Servo.CommentPlace => ({ path: "a.rs", thread: "t", code: " one\n+two\n+three", start: 11, end: 12, ...more });
const comment = (more: Partial<Servo.PullComment> = {}): Servo.PullComment => ({ author: "mara", at: "2026-12-02T00:00:00Z", text: text("Why?"), ...more });

/** A server whose answers wait until the test gives them. */
function asked() {
  const calls: { method: string; params: object; answer: (it: unknown) => void }[] = [];
  const server = {
    call: (method: string, params: object, answer: (it: unknown) => void) => void calls.push({ method, params, answer }),
    ask: (method: string, params: object) => new Promise((done, fails) => calls.push({ method, params, answer: (it) => (it instanceof Problem ? fails(it) : done(it)) })),
  } as unknown as Server;
  return { calls, server };
}

describe("the pull requests of a project", () => {
  test("show once Servo can see them, and stay when GitHub stops answering", () => {
    const { calls, server } = asked();
    const all = new Pulls(() => server, "/api", () => {});
    expect(all.isShown).toBe(false);
    all.readOpen();
    calls.pop()!.answer({ pulls: [summary()] });
    expect([all.isShown, all.open.length, all.of("limit")?.number]).toEqual([true, 1, 7]);
    all.readOpen(true);
    expect(calls.at(-1)!.params).toEqual({ root: "/api", refresh: true });
    calls.pop()!.answer({ pulls: [], why: "failed", reason: "It timed out." });
    expect([all.isShown, all.open.length, all.problem]).toEqual([true, 1, "It timed out."]);
    all.readOpen();
    calls.pop()!.answer({ pulls: [], why: "signed_out" });
    expect([all.isShown, all.open.length, all.of("limit")]).toEqual([false, 0, null]);
  });

  test("are read before somebody looks, once a minute and only where Servo can see them", () => {
    const { calls, server } = asked();
    const all = new Pulls(() => server, "/api", () => {});
    all.ahead(7);
    expect(calls).toEqual([]);
    all.readBranches();
    calls.pop()!.answer({ pulls: [] });
    all.ahead(7);
    all.ahead(7);
    expect(calls.map((it) => it.method)).toEqual(["pulls.list", "pulls.read"]);
    calls[0]!.answer({ pulls: [summary()] });
    calls[1]!.answer({ pull: pull() });
    all.ahead(7);
    expect(calls.length).toBe(2);
    expect(all.page(7).pull?.summary.number).toBe(7);
  });

  test("are left alone for a while where GitHub did not answer, until somebody asks", () => {
    const { calls, server } = asked();
    const all = new Pulls(() => server, "/api", () => {});
    all.readBranches();
    calls.pop()!.answer({ pulls: [] });
    all.ahead(7);
    calls[0]!.answer({ pulls: [], why: "failed" });
    calls[1]!.answer({ why: "failed" });
    all.ahead(7);
    expect(calls.length).toBe(2);
    all.read(7);
    expect(calls.length).toBe(3);
  });

  test("are read again after a turn, also when the list was the first to see that it is over", async () => {
    const desk = new Desk(new NodeHost("/bin/sh", {}, "/tmp"));
    const at = "2026-12-01T00:00:00Z";
    const running = (state: Servo.RunState) => ({ id: "s", cwd: "/api", root: "/api", worked: ["limit"], running: { state, since: at } });
    let row = running("working");
    const read: object[] = [];
    const answers: Record<string, unknown> = { "workspaces.list": { workspaces: [] }, "sessions.watch": { sessions: [] } };
    Object.assign(desk.server, {
      ask: async (method: string) => {
        if (method === "sessions.list") return { sessions: [{ ...row, created_at: at, updated_at: at }], more: false };
        if (method in answers) return answers[method];
        throw new Problem("not_found", method);
      },
      call: (method: string, params: object) => void (method === "workspaces.pulls" && read.push(params)),
    });
    await desk.list();
    expect([desk.isListed, read]).toEqual([true, []]);
    row = running("idle");
    await desk.list();
    expect(read).toEqual([{ root: "/api", refresh: true }]);
    // It is told of the same end after that, and lists once more.
    desk.told("sessions.changed", { changed: [row], removed: [] });
    await desk.list();
    expect(read.length).toBe(1);
  });

  test("an answer for the login before is not taken", () => {
    const { calls, server } = asked();
    const all = new Pulls(() => server, "/api", () => {});
    all.readOpen();
    all.read(7);
    all.forget();
    calls.forEach((it) => it.answer({ pulls: [summary()], pull: pull() }));
    expect([all.isShown, all.open, all.page(7).pull]).toEqual([false, [], null]);
  });

  test("what the owner changes goes to GitHub, and the page shows what it has then", async () => {
    const { calls, server } = asked();
    const all = new Pulls(() => server, "/api", () => {});
    all.read(7);
    const before = calls.pop()!;
    const done = all.change(7, { label: ["bug"] });
    expect(calls.at(-1)).toMatchObject({ method: "pulls.change", params: { root: "/api", number: 7, label: ["bug"] } });
    calls.pop()!.answer({});
    await Promise.resolve();
    await Promise.resolve();
    expect(calls.at(-1)).toMatchObject({ method: "pulls.read", params: { number: 7, refresh: true } });
    calls.pop()!.answer({ pull: pull({ labels: [{ name: "bug" }] }) });
    await done;
    // The answer from before the change comes too late.
    before.answer({ pull: pull() });
    expect(all.page(7).pull?.labels).toEqual([{ name: "bug" }]);
    const refused = all.change(7, { state: "open" });
    calls.pop()!.answer(new Problem("GitHub refused it"));
    await expect(refused).rejects.toThrow("GitHub refused it");
    const choices = all.choices();
    calls.pop()!.answer({ people: [], labels: [], why: "signed_out" });
    await expect(choices).rejects.toThrow("This needs a sign-in to GitHub");
  });

  test("a branch has its newest one, and one from a fork is not of the branch", () => {
    const { calls, server } = asked();
    const all = new Pulls(() => server, "/api", () => {});
    all.readBranches();
    calls.pop()!.answer({ pulls: [{ branch: "limit", number: 9, state: "merged", title: "Again", url: "u" }] });
    all.readOpen();
    calls.pop()!.answer({ pulls: [summary(), summary({ number: 12, fork: "eve" })] });
    expect(all.of("limit")?.number).toBe(9);
    expect(all.of(null)).toBeNull();
  });

  test("the panel begins with the session's own, and stays where the owner went", () => {
    const view = new PullsView();
    expect([view.at(summary()), view.at(null)]).toEqual([7, null]);
    view.show(null);
    expect(view.at(summary())).toBeNull();
    view.show(3, "files");
    expect([view.at(summary()), view.part]).toEqual([3, "files"]);
  });
});

test("a patch becomes hunks, with every line on its side", () => {
  const [one, two] = hunksOf("@@ -1,2 +1,3 @@ fn a\n x\n+y\n-z\n\\ No newline at end of file\n@@ -9 +10 @@\n q");
  expect(one).toEqual({ before: 1, after: 1, under: "fn a", lines: [{ side: "both", text: "x" }, { side: "after", text: "y" }, { side: "before", text: "z" }] });
  expect([two!.before, two!.after, two!.lines.length]).toEqual([9, 10, 1]);
});

describe("what one says", () => {
  test("a merge waits for people, checks and conflicts", () => {
    const at = (it: Servo.Pull) => gatesOf(it, "octocat").map(({ tone, title, text }) => [tone, title, text]);
    expect(at(pull({ asked: ["octocat"] }))).toEqual([
      ["wait", "Waiting for a review", "From you."], ["ok", "All checks passed", "2 passed"], ["ok", "No conflicts with main", "Its changes fit as they are."],
    ]);
    const bad = pull({ conflicts: true, reviews: [{ id: "r", author: "mara", state: "changes_requested", text: text("") }] }, { state: "draft", checks: { failed: 1, running: 1, passed: 0 } });
    expect(at(bad).map(([tone, title]) => [tone, title])).toEqual([["bad", "Changes requested"], ["bad", "1 check failed"], ["wait", "Still a draft"], ["bad", "Conflicts with main"]]);
    expect(at(pull({ conflicts: null }, { checks: { failed: 0, running: 0, passed: 0 } })).map(([tone]) => tone)).toEqual(["wait", "live"]);
    expect(at(pull({}, { state: "merged" }))).toEqual([]);
  });

  test("whoever was asked again counts as waiting", () => {
    const people = peopleOf(pull({ asked: ["mara"], reviews: [{ id: "r", author: "mara", state: "approved", text: text("") }, { id: "s", author: "sam", state: "commented", text: text("") }] }));
    expect(people).toEqual([{ who: "mara", says: "was asked for a review", tone: "wait" }]);
  });

  test("checks and states have words", () => {
    expect([checksSay({ failed: 0, running: 1, passed: 2 }), checksSay({ failed: 1, running: 0, passed: 2 }), checksSay({ failed: 0, running: 0, passed: 1 })])
      .toEqual(["2 of 3 checks done", "1 of 3 checks failed", "The check passed"]);
    expect([lookOf("open", true).icon, lookOf("merged", true).icon, lookOf("queued" as Servo.PullState).name]).toEqual(["auto-merge", "git-merge", "Pull request"]);
  });

  test("what happened is in order, with commits in a row in one line and each comment in its review", () => {
    const commit = (id: string, day: number) => ({ id, author: "sam", at: `2026-12-0${day}T00:00:00Z`, message: text(id) });
    const it = pull({
      commits: [commit("a", 2), commit("b", 3), commit("c", 7)],
      reviews: [{ id: "r", author: "mara", at: "2026-12-05T00:00:00Z", state: "changes_requested", text: text("") }],
      comments: [comment({ review: "r", place: place() }), comment({ author: "sam", place: place(), text: text("Done") }), comment({ at: "2026-12-06T00:00:00Z" }), comment({ review: "older", at: "2026-12-04T00:00:00Z", place: place({ thread: "u" }) })],
    });
    expect(activityOf(it).map((one) => [one.is, one.is === "commits" ? one.commits.length : one.is === "review" ? one.threads.map((t) => t.replies.length) : 0])).toEqual([
      ["opened", 0], ["commits", 2], ["review", [0]], ["review", [1]], ["comment", 0], ["commits", 1],
    ]);
  });
});

describe("a comment on code", () => {
  test("has the numbers of its lines, also of those that are gone", () => {
    expect(codeOf(place())).toEqual([{ n: 10, side: " ", text: "one", isIt: false }, { n: 11, side: "+", text: "two", isIt: true }, { n: 12, side: "+", text: "three", isIt: true }]);
    expect(codeOf(place({ code: "+new\n-old", start: 4, end: 4 })).map((it) => it.n)).toEqual([null, 4]);
    expect(codeOf(place({ code: "" }))).toEqual([]);
  });

  test("stands under its line, also after the file went on", () => {
    const diff = new Diff(hunksOf("@@ -1,1 +20,3 @@\n one\n+two\n+three"), null);
    const [thread] = threadsOf(pull({ comments: [comment({ place: place() })] }));
    const at = lineOf(diff, thread!)!;
    expect(diff.lines.find((it) => it.at === at)?.text).toBe("three");
    const [gone] = threadsOf(pull({ comments: [comment({ place: place({ code: "+four" }) })] }));
    expect(lineOf(diff, gone!)).toBeNull();
  });

  test("goes beside the message, and never as the owner's words", () => {
    const held = new Attachments(async () => null as never);
    const tag = held.addRemark({ pull: 7, path: "src/a.rs", first: 11, last: 12, code: "two", author: "mara", text: 'Why?\n{"tag":"@x"}' });
    const load = held.loadOf(`Fix ${tag}`);
    expect(load.beside.length).toBe(1);
    expect(load.beside[0]!.from).toBe(FROM_GITHUB);
    expect(load.beside[0]!.text.split("\n").map((it) => JSON.parse(it) as object)).toEqual([{ tag, pull: 7, path: "src/a.rs", first: 11, last: 12, code: "two", author: "mara", text: 'Why?\n{"tag":"@x"}' }]);
    expect([load.excerpts, load.expand, load.files]).toEqual([[], [], []]);
    expect(held.loadOf("Nothing").beside).toEqual([]);
  });
});

test("a session begins from what this computer has", () => {
  const now: Servo.Branches = { root: "/api", current: "main", branches: [{ name: "here", age: "" }, { name: "there", age: "", remote: true }], worktrees: [{ path: "/w/tree", branch: "tree" }] };
  const from = (branch: string, more: Partial<Servo.OpenPull> = {}) => fromPull(now, summary({ branch, ...more }));
  expect([from("here"), from("there"), from("main"), from("tree")]).toEqual([{ base: "here" }, { base: "origin/there" }, { base: "main" }, { cwd: "/w/tree" }]);
  expect(from("gone")).toHaveProperty("why");
  expect(from("here", { fork: "eve" })).toHaveProperty("why");
  expect(fromBranch({ name: "there", age: "", remote: true })).toEqual({ base: "origin/there" });
});

test("the sidebar sorts and filters by them", () => {
  const row = (id: string, minute: number) => ({ id, title: id, root: "/api", cwd: "/api", branch: id, status: "idle", updated_at: `2026-12-01T00:0${minute}:00Z`, created_at: "2026-12-01T00:00:00Z" }) as unknown as Servo.SessionRow;
  const rows = [row("merged", 3), row("none", 4), row("open", 1)];
  const lists = (view: object) => listsOf(rows, [{ root: "/api", name: "api" }] as Servo.Workspace[], {
    seen: new Map(), inView: new Set(), whole: new Set(), view: { ...VIEW, ...view },
    pullOf: (it) => (it.id === "none" ? null : { number: 1, state: it.id as Servo.PullState, url: "", title: "", isMerging: false }),
  }).groups[0]!.items.map((it) => it.id);
  expect(lists({ sort: "pull" })).toEqual(["open", "merged", "none"]);
  expect(lists({ pulls: ["none"] })).toEqual(["none"]);
});

describe("signing in to GitHub", () => {
  const setUp = () => {
    const { calls, server } = asked();
    const opened: string[] = [];
    let changes = 0;
    const github = new GitHub(server, { openLink: (url: string) => opened.push(url) } as unknown as Host, () => (changes += 1));
    const next = async (it: unknown) => {
      calls.shift()!.answer(it);
      await new Promise((done) => setTimeout(done));
    };
    return { github, calls, opened, next, changes: () => changes };
  };
  const out = { via: "none", choose_url: "c" };

  test("shows a code until GitHub has said yes", async () => {
    const { github, calls, opened, next, changes } = setUp();
    void github.read(["/api"]);
    await next(out);
    expect([github.isSignedIn, github.repositories]).toEqual([false, []]);
    void github.signIn();
    await next({ code: "AB-CD", expires_in: 900, url: "https://github.com/login/device" });
    expect([github.code?.code, github.isWaiting]).toEqual(["AB-CD", false]);
    github.open();
    expect([opened, github.isWaiting]).toEqual([["https://github.com/login/device"], true]);
    github.told({ login: "octocat" });
    expect([github.code, changes()]).toEqual([null, 1]);
    await next({ via: "servo", login: "octocat", choose_url: "c" });
    await next({ root: "/api" });
    expect(calls[0]!.method).toBe("workspaces.pulls");
    await next({ pulls: [], repository: "acme/api", why: "not_visible" });
    expect([github.isSignedIn, github.repositories]).toEqual([true, [{ root: "/api", name: "acme/api", state: "hidden" }]]);
  });

  test("says why it did not work, and can be taken back", async () => {
    const { github, calls, next } = setUp();
    github.told({ failed: "expired" });
    expect(github.problem?.message).toBe("The code ran out");
    void github.signIn();
    expect(github.problem).toBeNull();
    await next({ code: "AB-CD", expires_in: 900, url: "u" });
    github.cancel();
    expect([github.code, calls.at(-1)!.method]).toEqual([null, "github.cancel"]);
    github.cancel();
    expect(calls.length).toBe(1);
  });

  test("can be taken back before there is a code, which is not shown then", async () => {
    const { github, calls, next } = setUp();
    void github.signIn();
    github.cancel();
    expect(calls.map((it) => it.method)).toEqual(["github.sign_in", "github.cancel"]);
    await next({ code: "AB-CD", expires_in: 900, url: "u" });
    expect([github.code, github.problem, github.isBusy]).toEqual([null, null, false]);
  });
});

/** The app's state against a real `servo rpc`, and a `gh` that knows two pull requests. */
describe.skipIf(!SERVO)("the pull request of a session", { timeout: 60_000 }, () => {
  const found = (number: number, ref: string, merged_at: string | null) => ({
    number, title: `The pull request of ${ref}`, state: merged_at ? "closed" : "open", draft: false, merged_at,
    head: { ref, repo: { id: 1 } }, base: { ref: "main", repo: { id: 1 } },
  });
  const commit = "git -c user.name=t -c user.email=t@example.com -c commit.gpgsign=false commit -q --allow-empty";

  test("is one that it worked on, whatever branch the folder that it shares with others is on", () =>
    World.with(
      [
        { to: "Look around", run: ["git log --oneline"] }, { to: "Look around", text: "Looked." },
        { to: "Limit each key", run: [`${commit} -m Limit`] }, { to: "Limit each key", text: "Limited." },
        { to: "Go on", text: "Went on." },
      ],
      "all",
      async (world) => {
        const git = (...args: string[]) => execFileSync("git", args, { cwd: world.project, stdio: "ignore", env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null" } });
        git("init", "-b", "main");
        execFileSync("sh", ["-c", `${commit} -m Begin`], { cwd: world.project });
        git("remote", "add", "origin", "https://github.com/acme/api.git");
        // Somebody's work that was merged, on the branch that the folder is still on.
        git("switch", "-c", "limit");
        execFileSync("sh", ["-c", `${commit} -m Before`], { cwd: world.project });
        const bin = join(world.home, "bin");
        mkdirSync(bin);
        const gh = join(bin, "gh");
        writeFileSync(join(world.home, "pulls.json"), JSON.stringify([found(7, "limit", "2026-12-01T00:00:00Z"), found(8, "sheds", null)]));
        writeFileSync(gh, `#!/bin/sh\necho "$*" >> '${world.home}/asked'\ncase "$*" in *'pulls?state=all'*) cat '${world.home}/pulls.json';; *'/assignees?'*) echo '[{"login":"mara"}]';; *'/labels?'*) echo '[{"name":"bug","color":"db6d28","description":"Wrong"}]';; *) echo '{}';; esac\n`);
        chmodSync(gh, 0o755);
        world.env.PATH = `${bin}:${world.env.PATH}`;
        await new Promise((done) => setTimeout(done, 1100));

        const desk = await world.desk();
        const place = new Place(desk);
        const root = await desk.add(world.project);
        const begins = async (text: string, last: string, pull: string | null = null) => {
          if (pull) place.newFrom(root, { cwd: world.project }, pull);
          else place.new(root);
          const it = place.conversation!;
          place.view!.write(text);
          place.view!.send();
          await until("it is open or asks", () => it.stage.is !== "new" && it.stage.is !== "opening");
          if (it.stage.is === "needs" && it.stage.need.kind === "trust") it.again({ trust: { accept: true, digest: it.stage.need.digest } });
          await until(`${last} is said`, () => it.transcript.rows.some((row) => row.kind !== "fold" && row.block.kind === "reply" && row.block.markdown === last));
          await until("it is listed", () => !!it.session && !!desk.item(it.session));
          return it;
        };
        const reads = await begins("Look around", "Looked.");
        const works = await begins("Limit each key", "Limited.");
        const shown = () => [reads, works].map((it) => [it.pull?.number, desk.item(it.session!)?.pull?.number]);
        await until("the pull request is there", () => works.pull !== null);
        expect(shown()).toEqual([[undefined, undefined], [7, 7]]);
        // The menu of branches is about the branch.
        expect(reads.pullHere?.number).toBe(7);

        // What the owner changes goes to GitHub through Servo.
        const { people, labels } = await works.repository.choices();
        expect([people, labels]).toEqual([["mara"], [{ name: "bug", color: "db6d28", about: "Wrong" }]]);
        await works.repository.change(7, { label: ["bug"], ask: ["mara"] });
        const asked = readFileSync(join(world.home, "asked"), "utf8").split("\n").filter((it) => it.includes("POST"));
        expect(asked).toEqual([expect.stringMatching(/issues\/7\/labels/), expect.stringMatching(/pulls\/7\/requested_reviewers/)]);

        // It stays when the folder goes back.
        git("switch", "main");
        await desk.list();
        expect(shown()).toEqual([[undefined, undefined], [7, 7]]);

        const from = await begins("Go on", "Went on.", "sheds");
        await desk.list();
        expect([from.pull?.number, desk.item(from.session!)?.pull?.number]).toEqual([8, 8]);
        await until("Servo has written it down", () => desk.row(from.session!)?.worked?.[0] === "sheds");
      },
    ));
});
